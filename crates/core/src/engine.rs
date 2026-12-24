//! The PDF engine: one worker thread that owns PDFium and every open document.
//!
//! PDFium is not thread-safe, so all access is funnelled through a single thread and
//! callers talk to it with messages. Each message carries a priority so that drawing
//! what is on screen always goes ahead of background work such as search.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use pdfium_render::prelude::{Pdfium, PdfiumLibraryBindingsAccessor};

use crate::annotations;
use crate::convert;
use crate::fonts;
use crate::ocr;
use crate::textedit;
use crate::error::{Error, Result};
use crate::geometry::PageGeometry;
use crate::pdfium::{self, Document, Lib, OpenError, Page, Target};
use crate::search;
use crate::types::*;

/// Largest tile edge the engine will rasterise, in device pixels.
pub const MAX_TILE_EDGE: u32 = 4096;
/// Width of the extra strip rendered to the left of each tile, in points.
const LEFT_PAD_POINTS: f32 = 32.0;
/// How many parsed pages to keep per document.
const PAGE_CACHE: usize = 12;

// Permission bits from the PDF specification (table 22).
const PERMISSION_PRINT: u32 = 1 << 2;
const PERMISSION_COPY: u32 = 1 << 4;
const PERMISSION_PRINT_HIGH_QUALITY: u32 = 1 << 11;

/// A flag a caller can set to abandon a queued request that is no longer needed.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Lower runs first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Interactive = 0,
    Visible = 1,
    Background = 2,
}

type Reply<T> = Sender<Result<T>>;

enum Request {
    Open {
        path: PathBuf,
        password: Option<String>,
        reply: Reply<DocInfo>,
    },
    Close {
        doc: DocId,
        reply: Reply<()>,
    },
    Tile {
        req: TileRequest,
        cancel: CancelToken,
        reply: Reply<Tile>,
    },
    Text {
        doc: DocId,
        page: u32,
        reply: Reply<Arc<PageText>>,
    },
    Links {
        doc: DocId,
        page: u32,
        reply: Reply<Vec<LinkInfo>>,
    },
    Outline {
        doc: DocId,
        reply: Reply<Vec<OutlineItem>>,
    },
    Search {
        doc: DocId,
        page: u32,
        query: String,
        options: SearchOptions,
        cancel: CancelToken,
        reply: Reply<Vec<SearchHit>>,
    },
    ViewY {
        doc: DocId,
        page: u32,
        user_y: f32,
        reply: Reply<f32>,
    },
    PageLabel {
        doc: DocId,
        page: u32,
        reply: Reply<Option<String>>,
    },
    Annotations {
        doc: DocId,
        page: u32,
        reply: Reply<Vec<Annotation>>,
    },
    AddAnnotation {
        doc: DocId,
        page: u32,
        draft: AnnotationDraft,
        id: Option<String>,
        reply: Reply<Annotation>,
    },
    RemoveAnnotation {
        doc: DocId,
        page: u32,
        id: String,
        reply: Reply<()>,
    },
    SetAnnotationContents {
        doc: DocId,
        page: u32,
        id: String,
        contents: String,
        reply: Reply<Annotation>,
    },
    Save {
        doc: DocId,
        path: Option<PathBuf>,
        reply: Reply<DocInfo>,
    },
    EditPages {
        doc: DocId,
        edit: PageEdit,
        reply: Reply<DocInfo>,
    },
    FormFields {
        doc: DocId,
        page: u32,
        reply: Reply<Vec<FormField>>,
    },
    SetFormField {
        doc: DocId,
        page: u32,
        index: u32,
        change: FieldChange,
        reply: Reply<Vec<FormField>>,
    },
    TextLines { doc: DocId, page: u32, reply: Reply<Vec<TextLine>> },
    ScanPicture { doc: DocId, page: u32, reply: Reply<Option<(ocr::GrayImage, f32)>> },
    LooksScanned { doc: DocId, reply: Reply<bool> },
    UndoText { doc: DocId, redo: bool, reply: Reply<Option<TextUndone>> },
    AddHiddenText { doc: DocId, page: u32, lines: Vec<ocr::HiddenLine>, reply: Reply<u32> },
    EditText { doc: DocId, page: u32, edit: TextEdit, reply: Reply<TextEditResult> },
    AddText { doc: DocId, page: u32, text: NewText, reply: Reply<TextEditResult> },
    PageContent {
        doc: DocId,
        page: u32,
        reply: Reply<convert::PageInput>,
    },
    ExtractPages {
        doc: DocId,
        pages: Vec<u32>,
        path: PathBuf,
        reply: Reply<()>,
    },
}

struct Job {
    priority: Priority,
    request: Request,
}

/// A handle to the engine thread. Cheap to clone; every method blocks until the
/// engine replies, so call it from a worker thread rather than a UI thread.
#[derive(Clone)]
pub struct Engine {
    tx: Sender<Job>,
}

impl Engine {
    /// Starts the engine, loading the PDFium library from `library_dir`
    /// (the folder containing `pdfium.dll`, `libpdfium.so` or `libpdfium.dylib`).
    pub fn start(library_dir: impl AsRef<Path>) -> Result<Engine> {
        let lib = Pdfium::pdfium_platform_library_name_at_path(library_dir.as_ref());
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

        thread::Builder::new()
            .name("pdf-engine".into())
            .spawn(move || {
                let bindings = match Pdfium::bind_to_library(&lib) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = ready_tx.send(Err(Error::EngineUnavailable(format!(
                            "{} ({e:?})",
                            lib.display()
                        ))));
                        return;
                    }
                };
                let pdfium = Pdfium::new(bindings);
                let _ = ready_tx.send(Ok(()));
                Worker::new(pdfium.bindings()).run(rx);
            })
            .map_err(|e| Error::EngineUnavailable(e.to_string()))?;

        ready_rx
            .recv()
            .map_err(|_| Error::EngineUnavailable("engine thread exited".into()))??;
        Ok(Engine { tx })
    }

    fn call<T>(&self, priority: Priority, make: impl FnOnce(Reply<T>) -> Request) -> Result<T> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Job {
                priority,
                request: make(reply),
            })
            .map_err(|_| Error::EngineUnavailable("engine thread has stopped".into()))?;
        rx.recv()
            .map_err(|_| Error::EngineUnavailable("engine thread has stopped".into()))?
    }

    pub fn open(&self, path: impl Into<PathBuf>, password: Option<String>) -> Result<DocInfo> {
        let path = path.into();
        self.call(Priority::Interactive, |reply| Request::Open {
            path,
            password,
            reply,
        })
    }

    pub fn close(&self, doc: DocId) -> Result<()> {
        self.call(Priority::Interactive, |reply| Request::Close { doc, reply })
    }

    pub fn render_tile(
        &self,
        req: TileRequest,
        priority: Priority,
        cancel: CancelToken,
    ) -> Result<Tile> {
        self.call(priority, |reply| Request::Tile { req, cancel, reply })
    }

    pub fn page_text(&self, doc: DocId, page: u32) -> Result<Arc<PageText>> {
        self.call(Priority::Visible, |reply| Request::Text {
            doc,
            page,
            reply,
        })
    }

    pub fn page_links(&self, doc: DocId, page: u32) -> Result<Vec<LinkInfo>> {
        self.call(Priority::Visible, |reply| Request::Links {
            doc,
            page,
            reply,
        })
    }

    pub fn outline(&self, doc: DocId) -> Result<Vec<OutlineItem>> {
        self.call(Priority::Visible, |reply| Request::Outline { doc, reply })
    }

    /// Searches a single page. Callers walk the pages themselves so that a long search
    /// never blocks drawing and can be abandoned between pages.
    pub fn search_page(
        &self,
        doc: DocId,
        page: u32,
        query: &str,
        options: SearchOptions,
        cancel: CancelToken,
    ) -> Result<Vec<SearchHit>> {
        let query = query.to_owned();
        self.call(Priority::Background, |reply| Request::Search {
            doc,
            page,
            query,
            options,
            cancel,
            reply,
        })
    }

    /// Converts a vertical position in raw PDF coordinates (as stored in bookmarks) to view space.
    pub fn view_y(&self, doc: DocId, page: u32, user_y: f32) -> Result<f32> {
        self.call(Priority::Interactive, |reply| Request::ViewY {
            doc,
            page,
            user_y,
            reply,
        })
    }

    pub fn page_label(&self, doc: DocId, page: u32) -> Result<Option<String>> {
        self.call(Priority::Background, |reply| Request::PageLabel {
            doc,
            page,
            reply,
        })
    }

    /// The annotations on a page that the app can show in its comments list and edit.
    pub fn annotations(&self, doc: DocId, page: u32) -> Result<Vec<Annotation>> {
        self.call(Priority::Visible, |reply| Request::Annotations {
            doc,
            page,
            reply,
        })
    }

    /// Adds an annotation. Pass the id of a removed annotation to bring it back under
    /// the same id (for undo, or for changing its look); otherwise a new id is made.
    pub fn add_annotation(
        &self,
        doc: DocId,
        page: u32,
        draft: AnnotationDraft,
        id: Option<String>,
    ) -> Result<Annotation> {
        self.call(Priority::Interactive, |reply| Request::AddAnnotation {
            doc,
            page,
            draft,
            id,
            reply,
        })
    }

    pub fn remove_annotation(&self, doc: DocId, page: u32, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.call(Priority::Interactive, |reply| Request::RemoveAnnotation {
            doc,
            page,
            id,
            reply,
        })
    }

    pub fn set_annotation_contents(
        &self,
        doc: DocId,
        page: u32,
        id: &str,
        contents: &str,
    ) -> Result<Annotation> {
        let (id, contents) = (id.to_owned(), contents.to_owned());
        self.call(Priority::Interactive, |reply| {
            Request::SetAnnotationContents {
                doc,
                page,
                id,
                contents,
                reply,
            }
        })
    }

    /// Writes the document with all changes to `path`, or over the file it was opened
    /// from when `path` is `None`. The document stays open under the same id.
    pub fn save(&self, doc: DocId, path: Option<PathBuf>) -> Result<DocInfo> {
        self.call(Priority::Interactive, |reply| Request::Save {
            doc,
            path,
            reply,
        })
    }

    /// The fillable controls on a page; empty for a document without a form.
    pub fn form_fields(&self, doc: DocId, page: u32) -> Result<Vec<FormField>> {
        self.call(Priority::Interactive, |reply| Request::FormFields {
            doc,
            page,
            reply,
        })
    }

    /// Fills in one control and returns the page's controls as they are afterwards
    /// (choosing one option button clears its partners). Nothing is written until `save`.
    pub fn set_form_field(
        &self,
        doc: DocId,
        page: u32,
        index: u32,
        change: FieldChange,
    ) -> Result<Vec<FormField>> {
        self.call(Priority::Interactive, |reply| Request::SetFormField {
            doc,
            page,
            index,
            change,
            reply,
        })
    }

    /// If the page is a picture of text (a scan) with no text of its own, its picture in
    /// grey at a size fit for reading, with the number of pixels to a point.
    pub fn scan_picture(&self, doc: DocId, page: u32) -> Result<Option<(ocr::GrayImage, f32)>> {
        self.call(Priority::Background, |reply| Request::ScanPicture { doc, page, reply })
    }

    /// Whether the document seems to be a scan: one of its first pages is a picture
    /// with no text of its own.
    pub fn looks_scanned(&self, doc: DocId) -> Result<bool> {
        self.call(Priority::Background, |reply| Request::LooksScanned { doc, reply })
    }

    /// Sets words on a page invisibly, over the picture of them. Returns how many were set.
    pub fn add_hidden_text(&self, doc: DocId, page: u32, lines: Vec<ocr::HiddenLine>) -> Result<u32> {
        self.call(Priority::Background, |reply| Request::AddHiddenText { doc, page, lines, reply })
    }

    /// The page's own text, line by line, for editing.
    pub fn text_lines(&self, doc: DocId, page: u32) -> Result<Vec<TextLine>> {
        self.call(Priority::Interactive, |reply| Request::TextLines { doc, page, reply })
    }

    /// Changes or deletes one line of the page's text. Nothing is written until `save`.
    pub fn edit_text(&self, doc: DocId, page: u32, edit: TextEdit) -> Result<TextEditResult> {
        self.call(Priority::Interactive, |reply| Request::EditText { doc, page, edit, reply })
    }

    /// Sets new text on the page, as part of the page itself rather than as an annotation.
    pub fn add_text(&self, doc: DocId, page: u32, text: NewText) -> Result<TextEditResult> {
        self.call(Priority::Interactive, |reply| Request::AddText { doc, page, text, reply })
    }

    /// Takes back the latest text edit, exactly: the old words return as they were.
    /// None when there is nothing to take back. Edits can be taken back until the
    /// document is saved or its pages are rearranged.
    pub fn undo_text(&self, doc: DocId) -> Result<Option<TextUndone>> {
        self.call(Priority::Interactive, |reply| Request::UndoText { doc, redo: false, reply })
    }

    /// Makes the text edit that was last taken back once more.
    pub fn redo_text(&self, doc: DocId) -> Result<Option<TextUndone>> {
        self.call(Priority::Interactive, |reply| Request::UndoText { doc, redo: true, reply })
    }

    /// The font families installed on this computer that text can be set in.
    pub fn font_families() -> Vec<String> {
        fonts::families()
    }

    /// Everything on a page that goes into a Word document: each character with its
    /// font and position, and the pictures.
    pub fn page_content(&self, doc: DocId, page: u32) -> Result<convert::PageInput> {
        self.call(Priority::Background, |reply| Request::PageContent {
            doc,
            page,
            reply,
        })
    }

    /// Rotates, deletes, reorders or inserts pages, and returns the document's new shape.
    /// Nothing is written to disk until `save`.
    pub fn edit_pages(&self, doc: DocId, edit: PageEdit) -> Result<DocInfo> {
        self.call(Priority::Interactive, |reply| Request::EditPages {
            doc,
            edit,
            reply,
        })
    }

    /// Writes the chosen pages, in the order given, to a new PDF at `path`.
    pub fn extract_pages(
        &self,
        doc: DocId,
        pages: Vec<u32>,
        path: impl Into<PathBuf>,
    ) -> Result<()> {
        let path = path.into();
        self.call(Priority::Interactive, |reply| Request::ExtractPages {
            doc,
            pages,
            path,
            reply,
        })
    }
}

struct LoadedPage<'a> {
    index: u32,
    page: Page<'a>,
    geometry: PageGeometry,
}

struct OpenDoc<'a> {
    // Field order matters: pages must drop before the document that owns them.
    pages: VecDeque<LoadedPage<'a>>,
    text: VecDeque<(u32, Arc<PageText>)>,
    search_text: HashMap<u32, Arc<search::SearchText>>,
    page_count: u32,
    path: PathBuf,
    password: Option<String>,
    /// Which characters each font stored in the file can draw; filled in on the first text edit.
    font_chars: Option<textedit::FontChars>,
    /// Fonts from this computer already put into the document, so each goes in once.
    loaded_fonts: Vec<(fontdb::ID, usize)>,
    /// Text edits that can be taken back, oldest first, and those taken back that can
    /// be made again. Their pages stay loaded, because the entries hold on to objects.
    text_undo: Vec<TextChange>,
    text_redo: Vec<TextChange>,
    document: Document<'a>,
}

/// One edit to a page's text, kept so it can be taken back exactly. In the undo list
/// the old objects are off the page and the new one is on it; in the redo list it is
/// the other way round.
struct TextChange {
    page: u32,
    /// The objects the edit removed, each with its place in the drawing order.
    old: Vec<(usize, usize)>,
    /// The object the edit made, with its place.
    new: Option<(usize, usize)>,
    /// The rest of the line, and how far it was moved to meet the new words.
    followers: Vec<usize>,
    shift: (f32, f32),
}

/// How many text edits can be taken back.
const TEXT_UNDO: usize = 200;

/// Sets `wanted.text` on the page in the closest installed font, and returns the new
/// text as it reads back, with the family used. A font whose letters do not read back
/// as typed (some number them oddly) is passed over for the next closest.
#[allow(clippy::too_many_arguments)]
fn set_in_installed_font(
    document: &Document,
    loaded_fonts: &mut Vec<(fontdb::ID, usize)>,
    page: &pdfium::Page,
    wanted: &fonts::Wanted,
    nominal: f32,
    matrix: [f32; 6],
    color: [u8; 3],
    before: Option<usize>,
) -> Result<(pdfium::TextPiece, String)> {
    let squeezed = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut passed_over: Vec<fontdb::ID> = Vec::new();
    let mut attempt = |skip: &[fontdb::ID], must_read_back: bool| -> Result<std::result::Result<(pdfium::TextPiece, String), fontdb::ID>> {
        let found = fonts::closest(wanted, skip).ok_or_else(|| Error::BadRequest("no font on this computer can draw those characters".into()))?;
        let font = match loaded_fonts.iter().find(|(id, _)| *id == found.id) {
            Some((_, font)) => *font,
            None => {
                let font = document.load_font(&found.data).ok_or_else(|| Error::Engine("the font could not be used".into()))?;
                loaded_fonts.push((found.id, font));
                font
            }
        };
        // A font with no bold or slanted cut of its own gets the look made for it:
        // letters thickened by a fine outline, or leaned over.
        let mut thicken = wanted.bold && !found.bold;
        let mut slant = wanted.italic && !found.italic;
        loop {
            let stroke = if thicken { nominal * 0.03 } else { 0.0 };
            let leaned = textedit::with_lean(matrix, if slant { 0.2 } else { 0.0 });
            let object = page
                .make_text(document, &pdfium::FontSource::Loaded(font), nominal, leaned, color, stroke, wanted.text, before)
                .ok_or_else(|| Error::Engine("the text could not be set".into()))?;
            let piece = page.text_pieces().into_iter().find(|p| p.object == object);
            // Some fonts call themselves bold without saying so in a way the file records;
            // the look is then made the same way, so it reads as bold when opened again.
            let (lacks_bold, lacks_italic) = piece.as_ref().map_or((false, false), |p| (wanted.bold && !textedit::is_bold(p), wanted.italic && !textedit::is_italic(p)));
            if (lacks_bold && !thicken) || (lacks_italic && !slant) {
                page.remove_objects(&[object]);
                thicken |= lacks_bold;
                slant |= lacks_italic;
                continue;
            }
            return match piece {
                Some(piece) if !must_read_back || squeezed(&piece.text) == squeezed(wanted.text) => Ok(Ok((piece, found.family))),
                Some(_) | None if must_read_back => {
                    page.remove_objects(&[object]);
                    Ok(Err(found.id))
                }
                _ => Err(Error::Engine("the text could not be set".into())),
            };
        }
    };
    for _ in 0..4 {
        match attempt(&passed_over, true) {
            Ok(Ok(done)) => return Ok(done),
            Ok(Err(id)) => passed_over.push(id),
            // No further font can draw it: settle for the closest after all.
            Err(_) if !passed_over.is_empty() => break,
            Err(e) => return Err(e),
        }
    }
    attempt(&[], false)?.map_err(|_| Error::Engine("the text could not be set".into()))
}

/// A scan is one picture over most of the page, with next to no text of its own.
fn is_scan(loaded: &LoadedPage) -> bool {
    let g = &loaded.geometry;
    let letters = loaded.page.text_pieces().iter().map(|p| p.drawn.chars().filter(|c| !c.is_whitespace()).count()).sum::<usize>();
    letters <= 8 && loaded.page.largest_picture_share(g.view_w, g.view_h) >= 0.5
}

impl Drop for OpenDoc<'_> {
    fn drop(&mut self) {
        self.forget_text_history();
        // Pages go first: their text may still be using the fonts.
        self.pages.clear();
        for (_, font) in self.loaded_fonts.drain(..) {
            self.document.close_font(font);
        }
    }
}

impl<'a> OpenDoc<'a> {
    fn page(&mut self, index: u32) -> Result<&LoadedPage<'a>> {
        if index >= self.page_count {
            return Err(Error::PageOutOfRange(index));
        }
        if let Some(pos) = self.pages.iter().position(|p| p.index == index) {
            let hit = self.pages.remove(pos).unwrap();
            self.pages.push_front(hit);
        } else {
            let page = self
                .document
                .load_page(index)
                .ok_or_else(|| Error::Engine(format!("page {} could not be read", index + 1)))?;
            let geometry = PageGeometry::of(&page);
            self.pages.push_front(LoadedPage {
                index,
                page,
                geometry,
            });
            // The least recently used pages go, except those an undo entry holds on to.
            let mut at = self.pages.len();
            while self.pages.len() > PAGE_CACHE && at > 1 {
                at -= 1;
                let held = self.text_undo.iter().chain(&self.text_redo).any(|c| c.page == self.pages[at].index);
                if !held {
                    self.pages.remove(at);
                }
            }
        }
        Ok(self.pages.front().unwrap())
    }

    /// Lets go of everything kept for undoing text edits. Called when the pages are
    /// about to change under it (saving, rearranging) and when the document closes.
    fn forget_text_history(&mut self) {
        let detached: Vec<usize> = self
            .text_undo
            .drain(..)
            .flat_map(|c| c.old.into_iter().map(|(object, _)| object).collect::<Vec<_>>())
            .chain(self.text_redo.drain(..).filter_map(|c| c.new.map(|(object, _)| object)))
            .collect();
        self.document.destroy_objects(&detached);
    }

    /// Notes a text edit just made, so it can be taken back.
    fn remember_text_change(&mut self, change: TextChange) {
        // What was taken back before can no longer be made again.
        let stale: Vec<usize> = self.text_redo.drain(..).filter_map(|c| c.new.map(|(object, _)| object)).collect();
        self.document.destroy_objects(&stale);
        self.text_undo.push(change);
        if self.text_undo.len() > TEXT_UNDO {
            let oldest = self.text_undo.remove(0);
            self.document.destroy_objects(&oldest.old.iter().map(|(object, _)| *object).collect::<Vec<_>>());
        }
    }

    fn text(&mut self, index: u32) -> Result<Arc<PageText>> {
        if let Some((_, t)) = self.text.iter().find(|(i, _)| *i == index) {
            return Ok(t.clone());
        }
        let loaded = self.page(index)?;
        let text = Arc::new(extract_text(&loaded.page, &loaded.geometry)?);
        self.text.push_front((index, text.clone()));
        self.text.truncate(PAGE_CACHE);
        Ok(text)
    }
}

struct Worker<'a> {
    lib: Lib<'a>,
    docs: HashMap<DocId, OpenDoc<'a>>,
    next_id: DocId,
}

impl<'a> Worker<'a> {
    fn new(lib: Lib<'a>) -> Self {
        Worker {
            lib,
            docs: HashMap::new(),
            next_id: 1,
        }
    }

    fn run(mut self, rx: Receiver<Job>) {
        let mut queue: Vec<Job> = Vec::new();
        loop {
            if queue.is_empty() {
                match rx.recv() {
                    Ok(job) => queue.push(job),
                    Err(_) => break, // every Engine handle is gone
                }
            }
            queue.extend(rx.try_iter());
            // Stable: equal priorities keep arrival order.
            let next = queue
                .iter()
                .enumerate()
                .min_by_key(|(_, j)| j.priority)
                .map(|(i, _)| i)
                .unwrap();
            let job = queue.remove(next);
            self.handle(job.request);
        }
    }

    fn doc(&mut self, id: DocId) -> Result<&mut OpenDoc<'a>> {
        self.docs.get_mut(&id).ok_or(Error::UnknownDocument)
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Open {
                path,
                password,
                reply,
            } => {
                let _ = reply.send(self.open(&path, password.as_deref()));
            }
            Request::Close { doc, reply } => {
                self.docs.remove(&doc);
                let _ = reply.send(Ok(()));
            }
            Request::Tile { req, cancel, reply } => {
                let result = if cancel.is_cancelled() {
                    Err(Error::Cancelled)
                } else {
                    self.tile(req)
                };
                let _ = reply.send(result);
            }
            Request::Text { doc, page, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| d.text(page)));
            }
            Request::Links { doc, page, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| links(d, page)));
            }
            Request::Outline { doc, reply } => {
                let _ = reply.send(self.doc(doc).map(|d| outline(&d.document)));
            }
            Request::Search {
                doc,
                page,
                query,
                options,
                cancel,
                reply,
            } => {
                let result = if cancel.is_cancelled() {
                    Err(Error::Cancelled)
                } else {
                    self.doc(doc)
                        .and_then(|d| search_page(d, page, &query, options))
                };
                let _ = reply.send(result);
            }
            Request::ViewY {
                doc,
                page,
                user_y,
                reply,
            } => {
                let _ = reply.send(
                    self.doc(doc)
                        .and_then(|d| d.page(page).map(|p| p.geometry.to_view(0.0, user_y).1)),
                );
            }
            Request::Annotations { doc, page, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| {
                    d.page(page)
                        .map(|p| annotations::list(&p.page, &p.geometry))
                }));
            }
            Request::AddAnnotation {
                doc,
                page,
                draft,
                id,
                reply,
            } => {
                let id = id.unwrap_or_else(annotations::new_id);
                let _ = reply.send(self.doc(doc).and_then(|d| {
                    d.page(page)?;
                    let p = d.pages.front().unwrap();
                    annotations::add(&d.document, &p.page, &p.geometry, &draft, &id)
                }));
            }
            Request::RemoveAnnotation {
                doc,
                page,
                id,
                reply,
            } => {
                let _ = reply
                    .send(self.doc(doc).and_then(|d| {
                        d.page(page).and_then(|p| annotations::remove(&p.page, &id))
                    }));
            }
            Request::SetAnnotationContents {
                doc,
                page,
                id,
                contents,
                reply,
            } => {
                let _ = reply.send(self.doc(doc).and_then(|d| {
                    d.page(page).and_then(|p| {
                        annotations::set_contents(&p.page, &p.geometry, &id, &contents)
                    })
                }));
            }
            Request::Save { doc, path, reply } => {
                let _ = reply.send(self.save(doc, path));
            }
            Request::FormFields { doc, page, reply } => {
                let _ = reply.send(self.form_fields(doc, page));
            }
            Request::SetFormField {
                doc,
                page,
                index,
                change,
                reply,
            } => {
                let _ = reply.send(self.set_form_field(doc, page, index, change));
            }
            Request::ScanPicture { doc, page, reply } => {
                let _ = reply.send(self.scan_picture(doc, page));
            }
            Request::UndoText { doc, redo, reply } => {
                let _ = reply.send(self.undo_text(doc, redo));
            }
            Request::LooksScanned { doc, reply } => {
                let _ = reply.send(self.looks_scanned(doc));
            }
            Request::AddHiddenText { doc, page, lines, reply } => {
                let _ = reply.send(self.add_hidden_text(doc, page, lines));
            }
            Request::TextLines { doc, page, reply } => {
                let _ = reply.send(self.text_lines(doc, page));
            }
            Request::EditText { doc, page, edit, reply } => {
                let _ = reply.send(self.edit_text(doc, page, edit));
            }
            Request::AddText { doc, page, text, reply } => {
                let _ = reply.send(self.add_text(doc, page, text));
            }
            Request::PageContent { doc, page, reply } => {
                let _ = reply.send(self.page_content(doc, page));
            }
            Request::EditPages { doc, edit, reply } => {
                let _ = reply.send(self.edit_pages(doc, edit));
            }
            Request::ExtractPages {
                doc,
                pages,
                path,
                reply,
            } => {
                let _ = reply.send(self.extract_pages(doc, &pages, &path));
            }
            Request::PageLabel { doc, page, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| {
                    d.page(page)
                        .map(|_| ())
                        .map(|()| d.document.page_label(page))
                }));
            }
        }
    }

    /// Reads a file into a document that is ready to use under the given id.
    fn load(
        &self,
        id: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<(OpenDoc<'a>, DocInfo)> {
        if !path.is_file() {
            return Err(Error::Io(path.display().to_string()));
        }
        let document = Document::open(self.lib, path, password).map_err(|e| match e {
            OpenError::Password => Error::PasswordRequired,
            OpenError::Format => Error::InvalidPdf,
            OpenError::Security => Error::UnsupportedSecurity,
            OpenError::File => Error::Io(path.display().to_string()),
            OpenError::Other => Error::Engine("the document could not be opened".into()),
        })?;

        let info = describe(id, path, &document)?;
        let doc = OpenDoc {
            pages: VecDeque::new(),
            text: VecDeque::new(),
            search_text: HashMap::new(),
            page_count: info.page_count,
            path: path.to_owned(),
            password: password.map(str::to_owned),
            font_chars: None,
            loaded_fonts: Vec::new(),
            text_undo: Vec::new(),
            text_redo: Vec::new(),
            document,
        };
        Ok((doc, info))
    }

    fn open(&mut self, path: &Path, password: Option<&str>) -> Result<DocInfo> {
        let id = self.next_id;
        let (doc, info) = self.load(id, path, password)?;
        self.next_id += 1;
        self.docs.insert(id, doc);
        Ok(info)
    }

    fn save(&mut self, id: DocId, target: Option<PathBuf>) -> Result<DocInfo> {
        let doc = self.docs.get(&id).ok_or(Error::UnknownDocument)?;
        let target = target.unwrap_or_else(|| doc.path.clone());
        let password = doc.password.clone();
        let name = target
            .file_name()
            .ok_or_else(|| Error::BadRequest("the save location is not a file".into()))?;
        let io = |e: std::io::Error| Error::Io(format!("{}: {e}", target.display()));

        // Write a complete new file beside the destination first, so a failure part-way
        // (disk full, power cut) never damages the existing file.
        let temp = target.with_file_name(format!(
            ".{}.{}.saving",
            name.to_string_lossy(),
            std::process::id()
        ));
        let written = std::fs::File::create(&temp).map_err(io).and_then(|file| {
            let file = doc.document.save(file).map_err(|()| {
                Error::Io(format!("{}: could not write the file", target.display()))
            })?;
            file.sync_all().map_err(io)
        });
        // Read the new file back before it replaces anything: if it does not open with the
        // same pages, the original is left exactly as it was.
        let checked = written.and_then(|()| {
            let reread = self
                .load(id, &temp, password.as_deref())
                .map(|(_, info)| info.page_count);
            if reread == Ok(doc.page_count) {
                Ok(())
            } else {
                Err(Error::Engine(
                    "the saved file did not read back correctly, so the original was kept".into(),
                ))
            }
        });
        if let Err(e) = checked.and_then(|()| std::fs::rename(&temp, &target).map_err(io)) {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }

        // Carry on from the file just written, so memory and disk agree and the old
        // file is let go of. The document in memory is only replaced once that worked.
        let (fresh, info) = self.load(id, &target, password.as_deref())?;
        self.docs.insert(id, fresh);
        Ok(info)
    }

    fn scan_picture(&mut self, id: DocId, page: u32) -> Result<Option<(ocr::GrayImage, f32)>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let loaded = doc.page(page)?;
        let g = &loaded.geometry;
        if !is_scan(loaded) {
            return Ok(None);
        }
        // 300 dots to the inch reads well; very large pages are held to a sensible size.
        let scale = (300.0f32 / 72.0).min(4200.0 / g.view_w.max(g.view_h));
        let (w, h) = ((g.view_w * scale).round() as i32, (g.view_h * scale).round() as i32);
        if w < 8 || h < 8 {
            return Ok(None);
        }
        let bgra = loaded.page.render(w, h, scale, 0.0, 0.0).ok_or_else(|| Error::Engine("could not draw the page".into()))?;
        let pixels = bgra.chunks_exact(4).map(|p| ((u32::from(p[2]) * 77 + u32::from(p[1]) * 150 + u32::from(p[0]) * 29) >> 8) as u8).collect();
        Ok(Some((ocr::GrayImage { width: w as u32, height: h as u32, pixels }, scale)))
    }

    fn looks_scanned(&mut self, id: DocId) -> Result<bool> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        for page in 0..doc.page_count.min(5) {
            if is_scan(doc.page(page)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn add_hidden_text(&mut self, id: DocId, page: u32, lines: Vec<ocr::HiddenLine>) -> Result<u32> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let g = &loaded.geometry;
        let mut set = 0;
        for line in &lines {
            let last = line.words.len().saturating_sub(1);
            for (index, (text, x, width)) in line.words.iter().enumerate() {
                let text = textedit::clean(text);
                if text.is_empty() || *width <= 0.0 {
                    continue;
                }
                // The standard font covers Western letters; anything else needs a font that has them.
                let font = if text.chars().all(|c| (' '..='\u{00FF}').contains(&c)) {
                    None
                } else {
                    let wanted = fonts::Wanted { family: "Arial", bold: false, italic: false, class: fonts::Class::Sans, text: &text };
                    let Some(found) = fonts::closest(&wanted, &[]) else { continue };
                    Some(match doc.loaded_fonts.iter().find(|(id, _)| *id == found.id) {
                        Some((_, font)) => *font,
                        None => {
                            let Some(font) = doc.document.load_font(&found.data) else { continue };
                            doc.loaded_fonts.push((found.id, font));
                            font
                        }
                    })
                };
                let base = g.text_matrix(*x, line.baseline);
                let placed = loaded.page.add_hidden_text(&doc.document, font, line.size, &text, index != last, |left, right| {
                    // Stretched sideways so the word covers exactly the word in the picture.
                    let k = width / (right - left);
                    [base[0] * k, base[1] * k, base[2], base[3], base[4] - base[0] * k * left, base[5] - base[1] * k * left]
                });
                if placed {
                    set += 1;
                }
            }
        }
        if set > 0 {
            loaded.page.generate_content();
            doc.text.retain(|(p, _)| *p != page);
            doc.search_text.remove(&page);
        }
        Ok(set)
    }

    fn text_lines(&mut self, id: DocId, page: u32) -> Result<Vec<TextLine>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let loaded = doc.page(page)?;
        Ok(textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect())
    }

    fn edit_text(&mut self, id: DocId, page: u32, edit: TextEdit) -> Result<TextEditResult> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        if doc.font_chars.is_none() {
            doc.font_chars = Some(textedit::font_chars(&doc.document, doc.page_count));
        }
        let loaded = doc.pages.front().unwrap();
        let pieces = loaded.page.text_pieces();
        let lines = textedit::lines(&pieces, &loaded.geometry);
        let bad = |why: &str| Error::BadRequest(why.to_owned());
        let close = |a: &Rect, b: &Rect| (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0 && (a.w - b.w).abs() < 1.5 && (a.h - b.h).abs() < 1.5;
        let target = lines.iter().find(|l| close(&l.line.rect, &edit.rect)).ok_or_else(|| bad("that text has changed since it was shown; click it again"))?;
        if !target.line.editable {
            return Err(bad("this text cannot be edited"));
        }
        let first = &pieces[target.pieces[0]];
        let mut text = textedit::clean(&edit.text);
        if !text.is_empty() {
            // The spaces at the ends of the old text keep it apart from its neighbours.
            let lead = &target.raw[..target.raw.len() - target.raw.trim_start().len()];
            let trail = &target.raw[target.raw.trim_end().len()..];
            text = format!("{lead}{text}{trail}");
        }
        let bold = edit.bold.unwrap_or(target.line.bold);
        let italic = edit.italic.unwrap_or(target.line.italic);
        let restyled = edit.font.is_some() || bold != target.line.bold || italic != target.line.italic;
        let key = (first.font.clone(), first.font_bytes);
        let own_font_can = |c: char| {
            if first.embedded {
                doc.font_chars.as_ref().is_some_and(|all| all.get(&key).is_some_and(|set| set.contains(&c)))
            } else {
                // A font the file only names is drawn from a stand-in that has every Western letter.
                (' '..='\u{00FF}').contains(&c)
            }
        };
        // The new text starts where the old began and keeps its direction and size.
        let mut matrix = first.matrix;
        matrix[4] = first.origin.0;
        matrix[5] = first.origin.1;
        if let Some(size) = edit.size.filter(|s| (1.0..=400.0).contains(s) && first.size > 0.0) {
            let k = size / first.size;
            for v in &mut matrix[..4] {
                *v *= k;
            }
        }
        let color = edit.color.as_deref().and_then(annotations::parse_color).unwrap_or(first.color);
        let nominal = if first.nominal > 0.0 { first.nominal } else { 1.0 };
        let mut remove: Vec<usize> = target.pieces.iter().map(|i| pieces[*i].object).collect();
        if text.is_empty() && target.followers.is_empty() {
            // Nothing is left for the line's bullet to mark.
            remove.extend(target.bullet.iter().filter(|i| pieces[**i].top_level).map(|i| pieces[*i].object));
        }
        let followers: Vec<usize> = target.followers.iter().map(|i| pieces[*i].object).filter(|o| !remove.contains(o)).collect();
        let (dx, dy) = textedit::direction(first);
        let old_reach = target.pieces.iter().map(|i| textedit::reach(&pieces[*i])).fold(f32::MIN, f32::max);
        let squeezed = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        // Where each old object stands in the drawing order, lowest first, for putting back.
        let mut old: Vec<(usize, usize)> = remove.iter().filter_map(|object| loaded.page.object_index(*object).map(|index| (*object, index))).collect();
        old.sort_by_key(|(_, index)| *index);
        let mut new_object = None;

        let mut substituted = None;
        // Where the new text reaches to along the line; a deleted stretch reaches nowhere.
        let mut new_reach = first.origin.0 * dx + first.origin.1 * dy;
        if !text.is_empty() {
            let mut made = None;
            if !restyled && text.chars().all(own_font_can) {
                // The file's own font, kept only if the words read back as typed: some
                // fonts number their letters in ways that cannot be written to.
                if let Some(object) = loaded.page.make_text(&doc.document, &pdfium::FontSource::SameAs(first.object), nominal, matrix, color, first.stroke, &text, Some(first.object)) {
                    match loaded.page.text_pieces().into_iter().find(|p| p.object == object) {
                        Some(piece) if squeezed(&piece.text) == squeezed(&text) => made = Some(piece),
                        _ => loaded.page.remove_objects(&[object]),
                    }
                }
            }
            if made.is_none() {
                let family = edit.font.clone().unwrap_or_else(|| target.line.font.clone());
                let wanted = fonts::Wanted {
                    family: &family,
                    bold,
                    italic,
                    class: fonts::class_of(&first.font, first.flags & 1 != 0, first.flags & 2 != 0),
                    text: &text,
                };
                let (piece, used) = set_in_installed_font(&doc.document, &mut doc.loaded_fonts, &loaded.page, &wanted, nominal, matrix, color, Some(first.object))?;
                made = Some(piece);
                if edit.font.as_deref() != Some(used.as_str()) {
                    substituted = Some(used);
                }
            }
            if let Some(piece) = &made {
                new_reach = textedit::reach(piece);
                new_object = Some(piece.object);
            }
        }
        // The old objects come off the page but are kept, so the edit can be taken back.
        loaded.page.detach_objects(&remove);
        // The rest of the line moves up or along to meet the new words.
        let by = new_reach - old_reach;
        let shift = if !followers.is_empty() && by.abs() > 0.01 { (by * dx, by * dy) } else { (0.0, 0.0) };
        if shift != (0.0, 0.0) {
            loaded.page.shift_objects(&followers, shift.0, shift.1);
        }
        loaded.page.generate_content();
        let change = TextChange { page, old, new: new_object.and_then(|object| loaded.page.object_index(object).map(|index| (object, index))), followers, shift };
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        doc.remember_text_change(change);
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(TextEditResult { lines, substituted })
    }

    fn undo_text(&mut self, id: DocId, redo: bool) -> Result<Option<TextUndone>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let Some(change) = (if redo { doc.text_redo.pop() } else { doc.text_undo.pop() }) else {
            return Ok(None);
        };
        let page = change.page;
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let old: Vec<usize> = change.old.iter().map(|(object, _)| *object).collect();
        if redo {
            loaded.page.detach_objects(&old);
            if let Some((object, index)) = change.new {
                loaded.page.attach_object(object, index);
            }
            loaded.page.shift_objects(&change.followers, change.shift.0, change.shift.1);
        } else {
            if let Some((object, _)) = change.new {
                loaded.page.detach_objects(&[object]);
            }
            // Lowest place first, so each lands where it stood.
            for (object, index) in &change.old {
                loaded.page.attach_object(*object, *index);
            }
            loaded.page.shift_objects(&change.followers, -change.shift.0, -change.shift.1);
        }
        loaded.page.generate_content();
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        if redo { doc.text_undo.push(change) } else { doc.text_redo.push(change) }
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(Some(TextUndone { page, lines }))
    }

    fn add_text(&mut self, id: DocId, page: u32, new: NewText) -> Result<TextEditResult> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        let bad = |why: &str| Error::BadRequest(why.to_owned());
        let text = textedit::clean(&new.text);
        if text.trim().is_empty() {
            return Err(bad("there is nothing to add"));
        }
        if !(1.0..=400.0).contains(&new.size) {
            return Err(bad("that text size is not usable"));
        }
        let loaded = doc.pages.front().unwrap();
        let g = &loaded.geometry;
        if new.x < 0.0 || new.y < 0.0 || new.x > g.view_w || new.y > g.view_h {
            return Err(bad("that spot is not on the page"));
        }
        let wanted = fonts::Wanted { family: &new.font, bold: new.bold, italic: new.italic, class: fonts::class_of(&new.font, false, false), text: &text };
        let color = annotations::parse_color(&new.color).unwrap_or([0, 0, 0]);
        let matrix = g.text_matrix(new.x, new.y);
        let (made, used) = set_in_installed_font(&doc.document, &mut doc.loaded_fonts, &loaded.page, &wanted, new.size, matrix, color, None)?;
        let substituted = (!used.eq_ignore_ascii_case(&new.font)).then_some(used);
        loaded.page.generate_content();
        let change = TextChange { page, old: Vec::new(), new: loaded.page.object_index(made.object).map(|index| (made.object, index)), followers: Vec::new(), shift: (0.0, 0.0) };
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        doc.remember_text_change(change);
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(TextEditResult { lines, substituted })
    }

    fn page_content(&mut self, id: DocId, page: u32) -> Result<convert::PageInput> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let g = &loaded.geometry;
        let chars = loaded
            .page
            .styled_chars()
            .ok_or_else(|| Error::Engine("the page text could not be read".into()))?;
        let glyphs = chars
            .into_iter()
            // Text set at an angle (a watermark, a label up the side) cannot join the flow of lines.
            .filter(|c| {
                c.generated
                    || c.angle.abs() < 0.1
                    || (c.angle.abs() - std::f32::consts::TAU).abs() < 0.1
            })
            .map(|c| {
                let boxed = c.rect.right > c.rect.left || c.rect.top > c.rect.bottom;
                let r = if boxed {
                    g.rect_to_view(&c.rect)
                } else {
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    }
                };
                let (_, baseline) = g.to_view(c.origin.0, c.origin.1);
                let name = c.font.to_ascii_lowercase();
                convert::Glyph {
                    // Bullets taken from symbol fonts arrive as private codes that show as
                    // empty boxes anywhere else.
                    ch: match c.ch {
                        '\u{F0B7}' | '\u{F06C}' | '\u{F09F}' => '•',
                        '\u{F0A7}' | '\u{F06E}' => '▪',
                        '\u{F0FC}' => '✓',
                        '\u{F0D8}' => '➢',
                        '\u{F0E0}' => '→',
                        other => other,
                    },
                    x: r.x,
                    w: r.w,
                    top: r.y,
                    bottom: r.y + r.h,
                    baseline,
                    size: c.size,
                    // Some files report nonsense weights (2140 for a regular face), so only
                    // values on the usual 100 to 900 scale are believed.
                    bold: (600..=900).contains(&c.weight)
                        || c.flags & 0x40000 != 0
                        || name.contains("bold")
                        || name.contains("black")
                        || name.contains("heavy"),
                    italic: c.flags & 0x40 != 0
                        || name.contains("italic")
                        || name.contains("oblique"),
                    font: c.font,
                    color: c.color,
                    generated: c.generated || !boxed,
                }
            })
            .collect();
        // A scanned page that has been read is a picture of words with the words set
        // invisibly over it; the words go into the document, so the picture stays out.
        let read_scan = loaded.page.text_pieces().iter().any(|p| p.invisible);
        let mut images = Vec::new();
        for (rect, w, h, rgba) in loaded.page.images(&doc.document, 40_000_000) {
            let r = g.rect_to_view(&rect);
            // Specks and hairlines are decoration, not pictures worth carrying over.
            if r.w < 12.0 || r.h < 12.0 {
                continue;
            }
            if read_scan && r.w * r.h >= g.view_w * g.view_h * 0.5 {
                continue;
            }
            if let Some(png) = convert::encode_png(w, h, &rgba) {
                images.push(convert::Picture {
                    png,
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                });
            }
        }
        let rules = loaded.page.rules().iter().map(|r| g.rect_to_view(r)).collect();
        Ok(convert::PageInput {
            width: g.view_w,
            height: g.view_h,
            glyphs,
            images,
            rules,
        })
    }

    fn form_fields(&mut self, id: DocId, page: u32) -> Result<Vec<FormField>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        if !doc.document.has_form() {
            return Ok(Vec::new());
        }
        let loaded = doc.page(page)?;
        Ok(read_fields(&loaded.page, &loaded.geometry))
    }

    fn set_form_field(
        &mut self,
        id: DocId,
        page: u32,
        index: u32,
        change: FieldChange,
    ) -> Result<Vec<FormField>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let loaded = doc.page(page)?;
        let bad = |why: &str| Error::BadRequest(why.to_owned());
        let widget = loaded
            .page
            .widget(index)
            .ok_or_else(|| bad("that is not a form field"))?;
        if widget.flags & pdfium::FIELD_FLAG_READONLY != 0 {
            return Err(bad("this field cannot be changed"));
        }
        let page_ref = &loaded.page;
        let ok = match (widget.kind, change) {
            (pdfium::FIELD_TEXT, FieldChange::Text(text)) => page_ref.set_widget_text(index, &text),
            (pdfium::FIELD_COMBO, FieldChange::Text(text))
                if widget.flags & pdfium::FIELD_FLAG_COMBO_EDIT != 0 =>
            {
                page_ref.set_widget_text(index, &text)
            }
            (pdfium::FIELD_CHECKBOX, FieldChange::Checked(on)) => {
                on == widget.checked || page_ref.click_widget(index)
            }
            // An option button is switched off by choosing one of its partners.
            (pdfium::FIELD_RADIO, FieldChange::Checked(true)) => {
                widget.checked || page_ref.click_widget(index)
            }
            (pdfium::FIELD_COMBO | pdfium::FIELD_LIST, FieldChange::Select(picks)) => {
                let count = widget.options.len() as u32;
                let many = widget.kind == pdfium::FIELD_LIST
                    && widget.flags & pdfium::FIELD_FLAG_MULTI_SELECT != 0;
                if picks.iter().any(|p| *p >= count) || (!many && picks.len() != 1) {
                    return Err(bad("that choice is not on the list"));
                }
                let mut ok = true;
                if many {
                    for (i, (_, was)) in widget.options.iter().enumerate() {
                        let want = picks.contains(&(i as u32));
                        if want != *was {
                            ok &= page_ref.select_widget_option(index, i as u32, want);
                        }
                    }
                } else {
                    ok = page_ref.select_widget_option(index, picks[0], true);
                }
                ok
            }
            _ => return Err(bad("that answer does not fit this kind of field")),
        };
        if !ok {
            return Err(Error::Engine("the field could not be changed".into()));
        }
        let fields = read_fields(&loaded.page, &loaded.geometry);
        Ok(fields)
    }

    fn edit_pages(&mut self, id: DocId, edit: PageEdit) -> Result<DocInfo> {
        let lib = self.lib;
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let count = doc.page_count;
        // Check everything first, so a refused request changes nothing.
        let insert = match &edit {
            PageEdit::Rotate { pages, .. } => {
                check_pages(pages, count)?;
                None
            }
            PageEdit::Delete { pages } => {
                check_pages(pages, count)?;
                if pages.len() as u32 >= count {
                    return Err(Error::BadRequest(
                        "a document needs at least one page".into(),
                    ));
                }
                None
            }
            PageEdit::Move { pages, to } => {
                check_pages(pages, count)?;
                if *to > count - pages.len() as u32 {
                    return Err(Error::BadRequest("the pages cannot be moved there".into()));
                }
                None
            }
            PageEdit::Insert { path, password, at } => {
                if *at > count {
                    return Err(Error::PageOutOfRange(*at));
                }
                let path = Path::new(path);
                let other =
                    Document::open(lib, path, password.as_deref()).map_err(|e| match e {
                        OpenError::Password => Error::PasswordRequired,
                        OpenError::Format => Error::InvalidPdf,
                        OpenError::Security => Error::UnsupportedSecurity,
                        OpenError::File => Error::Io(path.display().to_string()),
                        OpenError::Other => {
                            Error::Engine("the file to insert could not be opened".into())
                        }
                    })?;
                Some(other)
            }
        };

        // Loaded pages and cached text belong to the old page order.
        doc.forget_text_history();
        doc.pages.clear();
        doc.text.clear();
        doc.search_text.clear();

        let ok = match &edit {
            PageEdit::Rotate { pages, turns } => {
                for &index in pages {
                    let page = doc.document.load_page(index).ok_or_else(|| {
                        Error::Engine(format!("page {} could not be read", index + 1))
                    })?;
                    page.set_turns((i32::from(page.turns()) + turns).rem_euclid(4) as u8);
                }
                true
            }
            PageEdit::Delete { pages } => {
                // From the back, so earlier page numbers stay valid.
                let mut order = pages.clone();
                order.sort_unstable_by(|a, b| b.cmp(a));
                for index in order {
                    doc.document.delete_page(index);
                }
                true
            }
            PageEdit::Move { pages, to } => doc.document.move_pages(pages, *to),
            PageEdit::Insert { at, .. } => {
                let other = insert.as_ref().unwrap();
                let all: Vec<u32> = (0..other.page_count()).collect();
                !all.is_empty() && doc.document.import_pages(other, &all, *at)
            }
        };
        drop(insert);

        let info = describe(id, &doc.path, &doc.document)?;
        doc.page_count = info.page_count;
        if !ok {
            return Err(Error::Engine("the pages could not be changed".into()));
        }
        Ok(info)
    }

    fn extract_pages(&mut self, id: DocId, pages: &[u32], target: &Path) -> Result<()> {
        let doc = self.docs.get(&id).ok_or(Error::UnknownDocument)?;
        check_pages(pages, doc.page_count)?;
        if target == doc.path {
            return Err(Error::BadRequest(
                "choose a different file name from the open document".into(),
            ));
        }
        let name = target
            .file_name()
            .ok_or_else(|| Error::BadRequest("the save location is not a file".into()))?;
        let io = |e: std::io::Error| Error::Io(format!("{}: {e}", target.display()));
        let copy = Document::new_empty(self.lib)
            .ok_or_else(|| Error::Engine("could not start a new document".into()))?;
        if !copy.import_pages(&doc.document, pages, 0) || copy.page_count() != pages.len() as u32 {
            return Err(Error::Engine("the pages could not be copied".into()));
        }
        let temp = target.with_file_name(format!(
            ".{}.{}.saving",
            name.to_string_lossy(),
            std::process::id()
        ));
        let written = std::fs::File::create(&temp).map_err(io).and_then(|file| {
            let file = copy.save(file).map_err(|()| {
                Error::Io(format!("{}: could not write the file", target.display()))
            })?;
            file.sync_all().map_err(io)
        });
        if let Err(e) = written.and_then(|()| std::fs::rename(&temp, target).map_err(io)) {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
        Ok(())
    }

    fn tile(&mut self, req: TileRequest) -> Result<Tile> {
        if req.w == 0 || req.h == 0 || req.w > MAX_TILE_EDGE || req.h > MAX_TILE_EDGE {
            return Err(Error::BadRequest(format!("tile size {}x{}", req.w, req.h)));
        }
        if !(req.scale.is_finite() && req.scale > 0.0 && req.scale <= 96.0) {
            return Err(Error::BadRequest(format!("scale {}", req.scale)));
        }
        let loaded = self.doc(req.doc)?.page(req.page)?;
        // PDFium draws a glyph that is cut by the LEFT edge of the bitmap about a pixel away
        // from where it draws the same glyph when it is fully inside (cuts on the other three
        // edges are exact). Left alone, that shows as a faint seam through text wherever two
        // tiles meet. So render extra columns on the left, wide enough to hold any glyph of
        // ordinary text, and crop them away. At the page's own left edge no padding is needed.
        let pad = ((LEFT_PAD_POINTS * req.scale).ceil() as i32)
            .clamp(8, 384)
            .min(req.x.max(0));
        // Two spare columns on the right keep anti-aliasing at that edge exact as well.
        let (bw, bh) = (req.w as i32 + pad + 2, req.h as i32);
        // The offsets are whole pixels, so every tile samples the page on the same pixel grid.
        let raw = loaded
            .page
            .render(bw, bh, req.scale, (pad - req.x) as f32, -req.y as f32)
            .ok_or_else(|| Error::Engine("could not allocate the tile".into()))?;
        let stride = bw as usize * 4;
        let row_len = req.w as usize * 4;
        let mut rgba = Vec::with_capacity(row_len * req.h as usize);
        for row in 0..req.h as usize {
            let start = row * stride + pad as usize * 4;
            rgba.extend_from_slice(&raw[start..start + row_len]);
        }
        Ok(Tile {
            w: req.w,
            h: req.h,
            rgba,
        })
    }
}

/// Reads a document's page sizes and properties.
fn describe(id: DocId, path: &Path, document: &Document) -> Result<DocInfo> {
    let page_count = document.page_count();
    let pages: Vec<PageSize> = (0..page_count)
        .map(|i| document.page_size(i).map(|(w, h)| PageSize { w, h }))
        .collect::<Option<_>>()
        .ok_or(Error::InvalidPdf)?;
    if pages.is_empty() {
        return Err(Error::InvalidPdf);
    }
    let meta = |tag: &str| document.meta(tag);
    let permissions = document.permissions();
    Ok(DocInfo {
        id,
        path: path.display().to_string(),
        page_count: pages.len() as u32,
        title: meta("Title"),
        author: meta("Author"),
        subject: meta("Subject"),
        creator: meta("Creator"),
        producer: meta("Producer"),
        can_copy: permissions & PERMISSION_COPY != 0,
        can_print: permissions & (PERMISSION_PRINT | PERMISSION_PRINT_HIGH_QUALITY) != 0,
        has_outline: document.first_bookmark().is_some(),
        has_form: document.has_form(),
        pages,
    })
}

/// The form controls on a page, in view space.
fn read_fields(page: &Page, geometry: &PageGeometry) -> Vec<FormField> {
    (0..page.annotation_count())
        .filter_map(|index| {
            let w = page.widget(index)?;
            let kind = match w.kind {
                pdfium::FIELD_TEXT => FieldKind::Text,
                pdfium::FIELD_CHECKBOX => FieldKind::Checkbox,
                pdfium::FIELD_RADIO => FieldKind::Radio,
                pdfium::FIELD_COMBO => FieldKind::Dropdown,
                pdfium::FIELD_LIST => FieldKind::List,
                pdfium::FIELD_PUSHBUTTON => FieldKind::Button,
                pdfium::FIELD_SIGNATURE => FieldKind::Signature,
                _ => return None,
            };
            Some(FormField {
                index,
                kind,
                name: w.name,
                label: w.label,
                rect: geometry.rect_to_view(&w.rect),
                value: w.value,
                checked: w.checked,
                options: w
                    .options
                    .into_iter()
                    .map(|(label, selected)| FieldOption { label, selected })
                    .collect(),
                read_only: w.flags & pdfium::FIELD_FLAG_READONLY != 0,
                multiline: w.flags & pdfium::FIELD_FLAG_MULTILINE != 0,
                password: w.flags & pdfium::FIELD_FLAG_PASSWORD != 0,
                editable: w.flags & pdfium::FIELD_FLAG_COMBO_EDIT != 0,
                multi_select: w.flags & pdfium::FIELD_FLAG_MULTI_SELECT != 0,
            })
        })
        .collect()
}

/// Checks a list of page numbers: in range, no repeats, not empty.
fn check_pages(pages: &[u32], page_count: u32) -> Result<()> {
    if pages.is_empty() {
        return Err(Error::BadRequest("no pages were chosen".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for &page in pages {
        if page >= page_count {
            return Err(Error::PageOutOfRange(page));
        }
        if !seen.insert(page) {
            return Err(Error::BadRequest(format!(
                "page {} was chosen twice",
                page + 1
            )));
        }
    }
    Ok(())
}

fn extract_text(page: &Page, geometry: &PageGeometry) -> Result<PageText> {
    let chars = page
        .chars()
        .ok_or_else(|| Error::Engine("the page text could not be read".into()))?;
    let mut text = String::with_capacity(chars.len());
    let mut boxes = Vec::with_capacity(chars.len() * 4);
    for (c, rect) in chars {
        text.push(c);
        // Generated characters (line breaks, inferred spaces) have no box of their own.
        let rect = if rect.right > rect.left || rect.top > rect.bottom {
            geometry.rect_to_view(&rect)
        } else {
            Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            }
        };
        boxes.extend_from_slice(&[rect.x, rect.y, rect.w, rect.h]);
    }
    Ok(PageText { text, boxes })
}

fn search_page(
    doc: &mut OpenDoc,
    page: u32,
    query: &str,
    options: SearchOptions,
) -> Result<Vec<SearchHit>> {
    let needle = search::Needle::new(query, options);
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let haystack = match doc.search_text.get(&page) {
        Some(h) => h.clone(),
        None => {
            let text = doc.text(page)?;
            let h = Arc::new(search::SearchText::new(&text.text));
            doc.search_text.insert(page, h.clone());
            h
        }
    };
    let ranges = haystack.find_all(&needle);
    if ranges.is_empty() {
        return Ok(Vec::new());
    }
    let text = doc.text(page)?;
    Ok(search::build_hits(page, &text, &ranges))
}

fn outline(document: &Document) -> Vec<OutlineItem> {
    // Damaged files can contain cyclic outlines, so bound both depth and total size.
    const MAX_DEPTH: usize = 24;
    const MAX_ITEMS: usize = 20_000;

    fn walk(
        document: &Document,
        first: Option<crate::pdfium::Bookmark>,
        depth: usize,
        budget: &mut usize,
    ) -> Vec<OutlineItem> {
        let mut items = Vec::new();
        let mut node = first;
        while let Some(bookmark) = node {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let Target { page, y, uri } = document.bookmark_target(bookmark);
            let children = if depth < MAX_DEPTH {
                walk(document, document.first_child(bookmark), depth + 1, budget)
            } else {
                Vec::new()
            };
            items.push(OutlineItem {
                title: document.bookmark_title(bookmark).trim().to_owned(),
                page,
                y,
                uri,
                children,
            });
            node = document.next_sibling(bookmark);
        }
        items
    }

    let mut budget = MAX_ITEMS;
    walk(document, document.first_bookmark(), 0, &mut budget)
}

fn links(doc: &mut OpenDoc, page: u32) -> Result<Vec<LinkInfo>> {
    doc.page(page)?;
    let loaded = doc.pages.front().unwrap();
    let mut out = Vec::new();
    for (rect, target) in loaded.page.links(&doc.document) {
        if target.page.is_none() && target.uri.is_none() {
            continue;
        }
        out.push(LinkInfo {
            rect: loaded.geometry.rect_to_view(&rect),
            page: target.page,
            y: target.y,
            uri: target.uri,
        });
    }
    Ok(out)
}
