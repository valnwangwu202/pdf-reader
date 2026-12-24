//! The PDF engine: one worker thread that owns PDFium and every open document.
//!
//! PDFium is not thread-safe, so all access is funnelled through a single thread and
//! callers talk to it with messages. Each message carries a priority so that drawing
//! what is on screen always goes ahead of background work such as search.

use std::collections::{HashMap, HashSet, VecDeque};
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
use crate::spacing;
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

/// Which waiting job to do next. Changes to a document and background work keep the
/// order they were asked in. Work for what is on screen (drawing, reading a page's
/// words, links and notes) only looks things up, so the newest request goes first:
/// after a fast scroll through a long document, the page the reader stopped on is
/// drawn before the hundreds of pages that flew past.
fn next_job(queue: &[Job]) -> Option<usize> {
    let first = queue.iter().map(|j| j.priority).min()?;
    let mut same = queue.iter().enumerate().filter(|(_, j)| j.priority == first).map(|(i, _)| i);
    if first == Priority::Visible {
        same.last()
    } else {
        same.next()
    }
}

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
        security: Option<Security>,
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
    Redact { doc: DocId, page: u32, areas: Vec<Rect>, reply: Reply<Redacted> },
    AddHiddenText { doc: DocId, page: u32, lines: Vec<ocr::HiddenLine>, reply: Reply<u32> },
    EditText { doc: DocId, page: u32, edit: TextEdit, reply: Reply<TextEditResult> },
    AddText { doc: DocId, page: u32, text: NewText, reply: Reply<TextEditResult> },
    PageContent {
        doc: DocId,
        page: u32,
        reply: Reply<convert::PageInput>,
    },
    Scratch { doc: DocId, reply: Reply<(DocId, PathBuf)> },
    Backdrop { doc: DocId, page: u32, scale: f32, keep: Vec<String>, reply: Reply<(u32, u32, Vec<u8>, Vec<Annotation>)> },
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
            security: None,
            reply,
        })
    }

    /// As `save`, and changes the document's password on the way: the saved file is
    /// protected with a new password, or has its protection taken off.
    pub fn save_secured(&self, doc: DocId, path: Option<PathBuf>, security: Security) -> Result<DocInfo> {
        if let Security::Set(password) = &security {
            if password.is_empty() {
                return Err(Error::BadRequest("type a password first".into()));
            }
            if password.len() > crate::lock::LONGEST {
                return Err(Error::BadRequest("that password is too long; use at most 127 letters".into()));
            }
        }
        self.call(Priority::Interactive, |reply| Request::Save {
            doc,
            path,
            security: Some(security),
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

    /// Blacks out areas of a page for good: the text under them is taken out of the
    /// page, pictures are painted black in their own pixels, and a black box is drawn
    /// on top. This cannot be taken back, and it clears the history of text edits.
    /// The areas are in view space. Nothing is written to disk until `save`.
    pub fn redact(&self, doc: DocId, page: u32, areas: Vec<Rect>) -> Result<Redacted> {
        self.call(Priority::Interactive, |reply| Request::Redact { doc, page, areas, reply })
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

    /// Opens a throwaway copy of a document as it stands now, unsaved changes included.
    /// The caller closes it and deletes the file. Used where pages must be changed in
    /// order to be looked at, without touching the document a person has open.
    pub fn scratch_copy(&self, doc: DocId) -> Result<(DocId, PathBuf)> {
        self.call(Priority::Background, |reply| Request::Scratch { doc, reply })
    }

    /// A picture of everything on a page that is not upright text: width, height and
    /// RGBA pixels at `scale` pixels to the point, with highlights, drawings and form
    /// answers drawn in. Text in the fonts named in `keep` stays in the picture. Text
    /// typed onto the page as an annotation is left out of the picture; it comes back
    /// in the list of the page's annotations, to be set as text. Changes the page, so
    /// only for a document from `scratch_copy`.
    pub fn page_backdrop(&self, doc: DocId, page: u32, scale: f32, keep: Vec<String>) -> Result<(u32, u32, Vec<u8>, Vec<Annotation>)> {
        self.call(Priority::Background, |reply| Request::Backdrop { doc, page, scale, keep, reply })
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
    /// Set while one edit is being carried out in several steps.
    joining: bool,
    text_undo: Vec<TextChange>,
    text_redo: Vec<TextChange>,
    /// For each page as it stands now, which page of the file on disk it is; None for
    /// a page added since the file was read.
    origin: Vec<Option<u32>>,
    /// The file as `spacing` reads it; opened the first time a page's text is changed.
    source: Option<Option<spacing::Source>>,
    /// Pages of the file whose letter spacing has been looked up (or could not be).
    captured: HashSet<u32>,
    /// Pages of the file already tried by `survives_rewrite`, and how it went.
    rewrites: HashMap<u32, bool>,
    /// Per page as it stands now: the room the file adds after letters and spaces,
    /// for each text run or form that has any. PDFium drops these when it writes a
    /// changed page, so they are written back on saving. The pages stay loaded,
    /// because the entries name their objects.
    spaced: HashMap<u32, HashMap<usize, (f32, f32)>>,
    /// Per page as it stands now: for each run of text, the numbers its font knows
    /// its letters by, read from the file. With these a line can be set again in
    /// exactly the shapes it had. These pages stay loaded too.
    codes: HashMap<u32, HashMap<usize, Vec<u32>>>,
    document: Document<'a>,
    /// A working copy the document was read from instead of `path`; see `settle`.
    backing: Option<Backing>,
}

/// A working file that is deleted when the document lets go of it.
struct Backing(PathBuf);

impl Drop for Backing {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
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
    /// True when this change is a later step of the same edit as the change before it
    /// (a long line carried over to the next); the steps are taken back together.
    joined: bool,
}

/// What every text run and form on a page should carry in the way of letter and
/// word spacing, in drawing order, given the spacing kept for some of its objects.
fn wanted_slots(page: &Page, found: &HashMap<usize, (f32, f32)>) -> Vec<spacing::Slot> {
    page.object_kinds()
        .into_iter()
        .filter_map(|(object, kind)| {
            let kind = match kind {
                pdfium::OBJECT_TEXT => spacing::Kind::Text,
                pdfium::OBJECT_FORM => spacing::Kind::Form,
                _ => return None,
            };
            let (letter, word) = found.get(&object).copied().unwrap_or((0.0, 0.0));
            Some(spacing::Slot { kind, letter, word })
        })
        .collect()
}

/// A page before a change and a copy of it after the change was tried, saved and
/// read back: the letters of each, and each drawn at the same size.
struct Trial {
    /// Dots per point, and the size of the drawings in dots.
    scale: f32,
    w: usize,
    h: usize,
    letters_before: Vec<pdfium::TextChar>,
    letters_after: Vec<pdfium::TextChar>,
    drawn_before: Vec<u8>,
    drawn_after: Vec<u8>,
}

impl Trial {
    /// Whether one dot is drawn clearly differently in the two.
    fn differs(&self, at: usize, by: u8) -> bool {
        self.drawn_before[at * 4..at * 4 + 3].iter().zip(&self.drawn_after[at * 4..at * 4 + 3]).any(|(a, b)| a.abs_diff(*b) > by)
    }
}

/// Whether a letter lies under one of the areas being blacked out: if its middle is
/// under one, or a good part of it is. Better a letter too many than half a letter
/// left to read.
fn is_covered(c: &pdfium::TextChar, areas: &[pdfium::UserRect]) -> bool {
    let (mx, my) = ((c.rect.left + c.rect.right) / 2.0, (c.rect.bottom + c.rect.top) / 2.0);
    let size = (c.rect.right - c.rect.left) * (c.rect.top - c.rect.bottom);
    areas.iter().any(|a| {
        let w = (c.rect.right.min(a.right) - c.rect.left.max(a.left)).max(0.0);
        let h = (c.rect.top.min(a.top) - c.rect.bottom.max(a.bottom)).max(0.0);
        (mx >= a.left && mx <= a.right && my >= a.bottom && my <= a.top) || (size > 0.0 && w * h >= size * 0.3)
    })
}

/// Blacks out areas of a page piece by piece: the letters under them are taken out
/// of the text, pictures are redone with the part painted black, lines and shapes
/// wholly under an area go, and a black box is drawn on top. If it cannot be done
/// faithfully the page is put back as it was and an error returned.
fn redact_objects<'a>(document: &Document<'a>, page: &Page<'a>, areas: &[pdfium::UserRect], codes: &HashMap<usize, Vec<u32>>) -> Result<Redacted> {
    let overlap = |a: &pdfium::UserRect, b: &pdfium::UserRect| (a.right.min(b.right) - a.left.max(b.left) > 0.0) && (a.top.min(b.top) - a.bottom.max(b.bottom) > 0.0);
    let inside = |inner: &pdfium::UserRect, outer: &pdfium::UserRect| inner.left >= outer.left - 0.5 && inner.right <= outer.right + 0.5 && inner.bottom >= outer.bottom - 0.5 && inner.top <= outer.top + 0.5;
    let covered = |c: &pdfium::TextChar| is_covered(c, areas);
    let stuck = |why: &str| {
        if std::env::var_os("PDF_READER_REWRITE_LOG").is_some() {
            eprintln!("redact: not piece by piece: {why}");
        }
        Error::BadRequest(FRAGILE_PAGE.into())
    };

    // First work out everything that has to happen.
    let mut remove: Vec<usize> = Vec::new();
    let mut repaint: Vec<(usize, Vec<pdfium::UserRect>)> = Vec::new();
    for (object, kind, bounds) in page.objects() {
        let touching: Vec<pdfium::UserRect> = areas.iter().filter(|a| overlap(&bounds, a)).copied().collect();
        if touching.is_empty() {
            continue;
        }
        let within = touching.iter().any(|a| inside(&bounds, a));
        match kind {
            pdfium::OBJECT_TEXT => {}
            pdfium::OBJECT_IMAGE if !within => repaint.push((object, touching)),
            // A form is one block that cannot be partly removed.
            pdfium::OBJECT_FORM if !within => return Err(stuck("a form is partly covered")),
            // A line or shape that only passes through stays; one wholly under an area goes.
            _ if within => remove.push(object),
            _ => {}
        }
    }
    let chars = page.text_chars();
    let pieces = page.text_pieces();
    let mut hit: Vec<usize> = Vec::new();
    for c in chars.iter().filter(|c| covered(c)) {
        if !hit.contains(&c.object) {
            hit.push(c.object);
        }
    }
    if hit.iter().any(|object| !pieces.iter().any(|p| p.object == *object && p.top_level)) {
        return Err(stuck("text inside a form is covered"));
    }

        // Text: each object that loses characters is set again from the letters it
        // keeps, every one where it stood, and the original is destroyed. A letter (or
        // a joined pair such as "fi") is a `Unit`; the kept units between gaps are a word.
        struct Unit {
            text: String,
            origin: (f32, f32),
            width: f32,
            /// The number the font knows this letter by, when the file told us.
            code: Option<u32>,
        }
        struct Made {
            object: usize,
            from: usize,
            units: Vec<Unit>,
        }
        // Whether a new object draws its letters as the old one did: same letters, each
        // starting at the same spot and about as wide.
        let faithful = |made: &Made, all: &[pdfium::TextChar], slack: f32| {
            let drawn: Vec<&pdfium::TextChar> = all.iter().filter(|c| c.object == made.object && !c.ch.is_whitespace()).collect();
            let wanted: String = made.units.iter().map(|u| u.text.as_str()).collect();
            if drawn.iter().map(|c| c.ch).collect::<String>() != wanted {
                return false;
            }
            let mut at = 0;
            made.units.iter().all(|unit| {
                let first = drawn[at];
                at += unit.text.chars().count();
                let width = first.rect.right - first.rect.left;
                (first.origin.0 - unit.origin.0).abs() <= slack && (first.origin.1 - unit.origin.1).abs() <= slack && (width - unit.width).abs() <= unit.width * 0.25 + slack
            })
        };
        let mut result = Redacted::default();
        let mut made_all: Vec<usize> = Vec::new();
        let mut words: Vec<Made> = Vec::new();
        for object in &hit {
            let own: Vec<&pdfium::TextChar> = chars.iter().filter(|c| c.object == *object).collect();
            // Which letter of the object each character belongs to: a new one starts
            // wherever the starting point moves on. (One letter can read as two
            // characters, as a joined "fi" does.)
            let mut letter_of = Vec::with_capacity(own.len());
            let mut letter = 0usize;
            for (i, c) in own.iter().enumerate() {
                if i > 0 && ((own[i - 1].origin.0 - c.origin.0).abs() >= 0.01 || (own[i - 1].origin.1 - c.origin.1).abs() >= 0.01) {
                    letter += 1;
                }
                letter_of.push(letter);
            }
            // The font's own numbers for the letters are only trusted if there is
            // exactly one for each letter found on the page.
            let numbered = codes.get(object).filter(|codes| !own.is_empty() && codes.len() == letter + 1);
            let mut open = false;
            for (i, c) in own.iter().enumerate() {
                if covered(c) {
                    result.characters += u32::from(!c.ch.is_whitespace());
                    open = false;
                } else if c.ch.is_whitespace() {
                    open = false;
                } else {
                    if open && i > 0 && letter_of[i] == letter_of[i - 1] {
                        words.last_mut().unwrap().units.last_mut().unwrap().text.push(c.ch);
                        continue;
                    }
                    if !open {
                        words.push(Made { object: 0, from: *object, units: Vec::new() });
                        open = true;
                    }
                    words.last_mut().unwrap().units.push(Unit { text: c.ch.to_string(), origin: c.origin, width: c.rect.right - c.rect.left, code: numbered.map(|codes| codes[letter_of[i]]) });
                }
            }
        }
        let piece_of = |object: usize| pieces.iter().find(|p| p.object == object).unwrap();
        let own = |from: usize, units: &[Unit], before: usize| {
            let piece = piece_of(from);
            let mut matrix = piece.matrix;
            matrix[4] = units[0].origin.0;
            matrix[5] = units[0].origin.1;
            let nominal = if piece.nominal > 0.0 { piece.nominal } else { 1.0 };
            let font = pdfium::FontSource::SameAs(from);
            let numbers: Option<Vec<u32>> = units.iter().map(|u| u.code).collect();
            let made = match numbers {
                Some(numbers) => page.make_text_of_codes(document, &font, nominal, matrix, piece.color, piece.stroke, &numbers, Some(before)),
                None => {
                    let text: String = units.iter().map(|u| u.text.as_str()).collect();
                    page.make_text(document, &font, nominal, matrix, piece.color, piece.stroke, &text, Some(before))
                }
            };
            if let (Some(made), true) = (made, piece.invisible) {
                page.set_invisible(made);
            }
            made
        };
        // First whole words in the file's own font, which keeps the page closest to
        // how it was made.
        let mut places: Vec<(usize, usize)> = hit.iter().filter_map(|object| page.object_index(*object).map(|index| (*object, index))).collect();
        places.sort_by_key(|(_, index)| *index);
        for word in &mut words {
            word.object = own(word.from, &word.units, word.from).unwrap_or(0);
            made_all.push(word.object);
        }
        // The originals come off the page (but are kept) before the new objects are
        // read back: with both in place, one letter drawn exactly over another is
        // read only once, and the check could not tell which.
        page.detach_objects(&hit);
        let now = page.text_chars();
        let mut singles: Vec<Made> = Vec::new();
        for word in words {
            let slack = (piece_of(word.from).size * 0.03).max(0.3);
            if word.object != 0 && faithful(&word, &now, slack) {
                continue;
            }
            // The word did not come out as it was (the font spaces its letters in a
            // way a new object does not): its letters are set one by one instead.
            for unit in word.units {
                let object = own(word.from, std::slice::from_ref(&unit), word.object).unwrap_or(0);
                made_all.push(object);
                singles.push(Made { object, from: word.from, units: vec![unit] });
            }
            page.remove_objects(&[word.object]);
            made_all.retain(|made| *made != word.object);
        }
    let now = if singles.is_empty() { now } else { page.text_chars() };
    for single in &singles {
        let slack = (piece_of(single.from).size * 0.03).max(0.3);
        if single.object == 0 || !faithful(single, &now, slack) {
            // The file's own font cannot write the letter again, so the page is put
            // back as it was: the new objects go and the originals return to their places.
            let why = format!("a letter cannot be written again in the file's font ({:?} in {})", single.units[0].text, piece_of(single.from).font);
            page.remove_objects(&made_all);
            for (object, index) in &places {
                page.attach_object(*object, *index);
            }
            return Err(stuck(&why));
        }
    }
    document.destroy_objects(&hit);

    // Pictures are redone with the part under each area painted black.
    for (object, touching) in repaint {
        let mut current = object;
        for area in &touching {
            let Some(index) = page.object_index(current) else { return Err(stuck("a picture went missing")) };
            if !page.repaint_picture(document, current, area) {
                return Err(stuck("a picture cannot be redone"));
            }
            current = page.object_kinds().get(index).map(|(object, _)| *object).ok_or_else(|| stuck("a picture went missing"))?;
        }
        result.pictures += 1;
    }
    page.remove_objects(&remove);
    for area in areas {
        result.annotations += page.remove_annotations_touching(area);
        page.add_black_box(area);
    }
    page.generate_content();
    Ok(result)
}

/// Blacks out areas of a page by turning the whole page into one picture with the
/// areas painted black. Nothing of what was under them is left, and the page looks
/// the same, but its words are no longer text. Returns how many annotations went.
fn redact_as_picture<'a>(document: &Document<'a>, page: &Page<'a>, areas: &[pdfium::UserRect]) -> Result<u32> {
    let failed = || Error::Engine("the page could not be blacked out".into());
    // Drawn as the page lies in the file, without any turn it is shown with.
    let turns = page.turns();
    page.set_turns(0);
    let g = PageGeometry::of(page);
    // 200 dots to the inch keeps small print sharp; very large pages are held to a sensible size.
    let scale = (200.0f32 / 72.0).min(4000.0 / g.view_w.max(g.view_h));
    let (w, h) = ((g.view_w * scale).round() as i32, (g.view_h * scale).round() as i32);
    let drawn = if w >= 2 && h >= 2 { page.render_content(w, h, scale) } else { None };
    page.set_turns(turns);
    let mut pixels = drawn.ok_or_else(failed)?;
    for area in areas {
        let view = g.rect_to_view(area);
        let x0 = ((view.x * scale).floor() - 1.0).clamp(0.0, w as f32) as usize;
        let x1 = (((view.x + view.w) * scale).ceil() + 1.0).clamp(0.0, w as f32) as usize;
        let y0 = ((view.y * scale).floor() - 1.0).clamp(0.0, h as f32) as usize;
        let y1 = (((view.y + view.h) * scale).ceil() + 1.0).clamp(0.0, h as f32) as usize;
        for row in y0..y1 {
            for px in pixels[(row * w as usize + x0) * 4..(row * w as usize + x1) * 4].chunks_exact_mut(4) {
                px.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
    let (left, top) = g.to_user(0.0, 0.0);
    let (right, bottom) = g.to_user(g.view_w, g.view_h);
    if !page.replace_with_picture(document, pixels, w, h, &pdfium::UserRect { left, bottom, right, top }) {
        return Err(failed());
    }
    let removed = areas.iter().map(|area| page.remove_annotations_touching(area)).sum();
    page.generate_content();
    Ok(removed)
}

/// Said when a page cannot be changed without risk to the rest of it.
const FRAGILE_PAGE: &str = "this page is put together in an unusual way, and changing it could disturb other parts of it, so it has been left as it is";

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
                let held = self.text_undo.iter().chain(&self.text_redo).any(|c| c.page == self.pages[at].index) || self.spaced.contains_key(&self.pages[at].index) || self.codes.contains_key(&self.pages[at].index);
                if !held {
                    self.pages.remove(at);
                }
            }
        }
        Ok(self.pages.front().unwrap())
    }

    /// Looks up the letter and word spacing of a page's text in the file, before the
    /// page is changed for the first time. Call it ahead of anything that makes
    /// PDFium write the page out again.
    fn keep_spacing(&mut self, page: u32) {
        let Some(Some(in_file)) = self.origin.get(page as usize).copied() else { return };
        if !self.captured.insert(in_file) || self.page(page).is_err() {
            return;
        }
        let carries = |kind: i32| match kind {
            pdfium::OBJECT_TEXT => Some(spacing::Kind::Text),
            pdfium::OBJECT_FORM => Some(spacing::Kind::Form),
            _ => None,
        };
        let objects: Vec<(usize, spacing::Kind)> = self.pages.front().unwrap().page.object_kinds().into_iter().filter_map(|(object, kind)| carries(kind).map(|k| (object, k))).collect();
        if objects.is_empty() {
            return;
        }
        if self.source.is_none() {
            let file = self.backing.as_ref().map_or(self.path.as_path(), |b| b.0.as_path());
            self.source = Some(spacing::Source::open(file, self.password.as_deref()));
        }
        let Some(Some((slots, codes))) = self.source.as_ref().map(|s| s.as_ref().and_then(|s| s.slots(in_file))) else { return };
        // The file and PDFium must agree on what the page draws, in order; if they do
        // not, the page is changed without this care rather than with wrong spacing.
        if slots.len() != objects.len() || slots.iter().zip(&objects).any(|(slot, (_, kind))| slot.kind != *kind) {
            return;
        }
        let found: HashMap<usize, (f32, f32)> = slots.iter().zip(&objects).filter(|(slot, _)| slot.letter != 0.0 || slot.word != 0.0).map(|(slot, (object, _))| (*object, (slot.letter, slot.word))).collect();
        if !found.is_empty() {
            self.spaced.insert(page, found);
        }
        let codes: HashMap<usize, Vec<u32>> = codes.into_iter().zip(&objects).filter_map(|(codes, (object, _))| codes.map(|codes| (*object, codes))).collect();
        if !codes.is_empty() {
            self.codes.insert(page, codes);
        }
    }

    /// The spacing to write back when saving: for each page that needs it, what
    /// every text run and form on it should carry, in drawing order.
    fn wanted_spacing(&self) -> Vec<(u32, Vec<spacing::Slot>)> {
        self.spaced.iter().filter_map(|(page, found)| self.pages.iter().find(|p| p.index == *page).map(|loaded| (*page, wanted_slots(&loaded.page, found)))).collect()
    }

    /// Whether a page comes through being written out again looking and reading the
    /// same. PDFium rewrites a whole page when any part of it is changed, and on
    /// pages built in unusual ways the rewrite loses things (colours, spacing, whole
    /// words). This tries it on a copy first: the page is copied alone into a new
    /// document, rewritten, saved, and compared with the original letter by letter
    /// and dot by dot. The answer is remembered per page.
    fn survives_rewrite(&mut self, lib: Lib<'a>, page: u32) -> bool {
        let in_file = self.origin.get(page as usize).copied().flatten();
        if let Some(known) = in_file.and_then(|p| self.rewrites.get(&p)) {
            return *known;
        }
        let verdict = self.try_rewrite(lib, page).unwrap_or(false);
        if let Some(in_file) = in_file {
            self.rewrites.insert(in_file, verdict);
        }
        verdict
    }

    /// Copies a page alone into a new document, lets `change` work on the copy,
    /// writes the copy out as saving would, and reads it back. Returns the page as
    /// it is now and as the copy came out, to be compared; None if `change` gave up
    /// or the copy could not be made.
    fn trial(&mut self, lib: Lib<'a>, page: u32, change: impl FnOnce(&Document<'a>, &Page<'a>, &HashMap<usize, Vec<u32>>) -> bool) -> Option<Trial> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        self.page(page).ok()?;
        let loaded = self.pages.front()?;
        // About 100 dots to the inch: enough to see a lost hairline or a moved letter.
        let (vw, vh) = (loaded.geometry.view_w, loaded.geometry.view_h);
        let scale = (100.0f32 / 72.0).min(1600.0 / vw.max(vh));
        let (w, h) = ((vw * scale).round() as usize, (vh * scale).round() as usize);
        if w < 2 || h < 2 {
            return None;
        }
        let before = (loaded.page.text_chars(), loaded.page.render_content(w as i32, h as i32, scale)?);

        let copy = Document::new_empty(lib)?;
        if !copy.import_pages(&self.document, &[page], 0) {
            return None;
        }
        let alone = copy.load_page(0)?;
        // The copy's objects stand in the same order as the page's, which is how the
        // letter spacing kept for the page finds its objects on the copy.
        let found: HashMap<usize, (f32, f32)> = match self.spaced.get(&page) {
            Some(kept) => {
                let (real, copied) = (loaded.page.object_kinds(), alone.object_kinds());
                if real.len() != copied.len() {
                    return None;
                }
                real.iter().zip(&copied).filter_map(|((object, _), (twin, _))| kept.get(object).map(|spacing| (*twin, *spacing))).collect()
            }
            None => HashMap::new(),
        };
        let codes: HashMap<usize, Vec<u32>> = match self.codes.get(&page) {
            Some(kept) => loaded.page.object_kinds().iter().zip(&alone.object_kinds()).filter_map(|((object, _), (twin, _))| kept.get(object).map(|codes| (*twin, codes.clone()))).collect(),
            None => HashMap::new(),
        };
        if !change(&copy, &alone, &codes) {
            return None;
        }
        let wanted = wanted_slots(&alone, &found);
        drop(alone);
        let dir = std::env::temp_dir().join("pdf-reader-working");
        std::fs::create_dir_all(&dir).ok()?;
        let file = Backing(dir.join(format!("{}-try-{}.pdf", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
        copy.save(std::fs::File::create(&file.0).ok()?).ok()?;
        drop(copy);
        if !found.is_empty() {
            if let Ok(Some(spaced)) = spacing::restore(&file.0, None, &[(0, wanted)]) {
                std::fs::write(&file.0, spaced).ok()?;
            }
        }
        let again = Document::open(lib, &file.0, None).ok()?;
        let alone = again.load_page(0)?;
        let after = (alone.text_chars(), alone.render_content(w as i32, h as i32, scale)?);
        Some(Trial { scale, w, h, letters_before: before.0, letters_after: after.0, drawn_before: before.1, drawn_after: after.1 })
    }

    fn try_rewrite(&mut self, lib: Lib<'a>, page: u32) -> Option<bool> {
        let trial = self.trial(lib, page, |_, alone, _| {
            alone.touch_all();
            alone.generate_content();
            true
        })?;
        let letters = |all: &[pdfium::TextChar]| -> Vec<(char, f32, f32)> { all.iter().filter(|c| !c.ch.is_whitespace()).map(|c| (c.ch, c.origin.0, c.origin.1)).collect() };
        let (before, after) = (letters(&trial.letters_before), letters(&trial.letters_after));
        let slack = 0.6;
        let same_words = before.len() == after.len() && before.iter().zip(&after).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() <= slack && (a.2 - b.2).abs() <= slack);
        let off = (0..trial.w * trial.h).filter(|at| trial.differs(*at, 60)).count();
        Some(same_words && off <= 12)
    }

    /// Tries blacking out on a copy of the page, and says whether the copy came out
    /// right: nothing readable left under the areas, every other letter where it
    /// was, and the page looking the same everywhere else.
    fn try_redact(&mut self, lib: Lib<'a>, page: u32, areas: &[Rect], user: &[pdfium::UserRect]) -> Option<bool> {
        let log = std::env::var_os("PDF_READER_REWRITE_LOG").is_some();
        let Some(trial) = self.trial(lib, page, |copy, alone, codes| redact_objects(copy, alone, user, codes).is_ok()) else {
            if log {
                eprintln!("redact check: page {} could not be done piece by piece", page + 1);
            }
            return None;
        };
        let geometry = &self.pages.front()?.geometry;

        // Letters: none left under an area, and the rest all still there.
        let middle_under = |c: &pdfium::TextChar| {
            let (mx, my) = ((c.rect.left + c.rect.right) / 2.0, (c.rect.bottom + c.rect.top) / 2.0);
            user.iter().any(|a| mx > a.left + 0.5 && mx < a.right - 0.5 && my > a.bottom + 0.5 && my < a.top - 0.5)
        };
        let mut after: HashMap<char, Vec<(f32, f32, bool)>> = HashMap::new();
        for c in trial.letters_after.iter().filter(|c| !c.ch.is_whitespace()) {
            if middle_under(c) {
                if log {
                    eprintln!("redact check: page {} letter {:?} left under an area", page + 1, c.ch);
                }
                return Some(false);
            }
            after.entry(c.ch).or_default().push((c.origin.0, c.origin.1, false));
        }
        let hit: HashSet<usize> = trial.letters_before.iter().filter(|c| is_covered(c, user)).map(|c| c.object).collect();
        let mut kept = 0;
        for c in trial.letters_before.iter().filter(|c| !c.ch.is_whitespace() && !is_covered(c, user)) {
            kept += 1;
            // A letter of a line that was set again may sit a little differently
            // (a joined pair such as "fi" comes back as two letters).
            let slack = if hit.contains(&c.object) { (c.rect.right - c.rect.left).max(1.0) } else { 0.6 };
            let twin = after.get_mut(&c.ch).and_then(|all| all.iter_mut().find(|(x, y, used)| !used && (x - c.origin.0).abs() <= slack && (y - c.origin.1).abs() <= slack));
            match twin {
                Some(twin) => twin.2 = true,
                None => {
                    if log {
                        eprintln!("redact check: page {} letter {:?} at {:?} moved or lost (set again: {})", page + 1, c.ch, c.origin, hit.contains(&c.object));
                    }
                    return Some(false);
                }
            }
        }
        if after.values().map(Vec::len).sum::<usize>() != kept {
            if log {
                eprintln!("redact check: page {} has {} letters where {kept} were kept", page + 1, after.values().map(Vec::len).sum::<usize>());
            }
            return Some(false);
        }

        // Looks: outside the areas the page must be drawn the same. Lines that were
        // set again are allowed the faint differences of a letter sitting a
        // fraction of a dot differently, but not a changed letter.
        let dots = |r: &Rect, grow: f32| {
            let x0 = ((r.x - grow) * trial.scale).floor().clamp(0.0, trial.w as f32) as usize;
            let x1 = ((r.x + r.w + grow) * trial.scale).ceil().clamp(0.0, trial.w as f32) as usize;
            let y0 = ((r.y - grow) * trial.scale).floor().clamp(0.0, trial.h as f32) as usize;
            let y1 = ((r.y + r.h + grow) * trial.scale).ceil().clamp(0.0, trial.h as f32) as usize;
            (x0, x1, y0, y1)
        };
        let within = |boxes: &[(usize, usize, usize, usize)], x: usize, y: usize| boxes.iter().any(|(x0, x1, y0, y1)| x >= *x0 && x < *x1 && y >= *y0 && y < *y1);
        // A letter only partly under an area is taken out whole, so the rest of its
        // shape is expected to go too.
        let mut blacked: Vec<_> = areas.iter().map(|a| dots(a, 1.5)).collect();
        blacked.extend(trial.letters_before.iter().filter(|c| is_covered(c, user)).map(|c| dots(&geometry.rect_to_view(&c.rect), 1.5)));
        let mut reset: Vec<_> = Vec::new();
        for object in &hit {
            let mut all = trial.letters_before.iter().filter(|c| c.object == *object);
            let first = all.next()?.rect;
            let around = all.fold(first, |a, c| pdfium::UserRect { left: a.left.min(c.rect.left), bottom: a.bottom.min(c.rect.bottom), right: a.right.max(c.rect.right), top: a.top.max(c.rect.top) });
            reset.push(dots(&geometry.rect_to_view(&around), 2.0));
        }
        let (mut far, mut near, mut near_room) = (0usize, 0usize, 0usize);
        for y in 0..trial.h {
            for x in 0..trial.w {
                if within(&blacked, x, y) {
                    continue;
                }
                if within(&reset, x, y) {
                    near_room += 1;
                    near += usize::from(trial.differs(y * trial.w + x, 150));
                } else {
                    far += usize::from(trial.differs(y * trial.w + x, 60));
                }
            }
        }
        if log {
            eprintln!("redact check: page {} far {far} near {near} of {near_room}", page + 1);
        }
        Some(far <= 12 && near * 100 <= near_room)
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
            // Drawing that is no longer wanted (scrolled past, zoomed away) is answered
            // at once, so it never stands in line in front of what is on screen now.
            let mut at = 0;
            while at < queue.len() {
                let abandoned = matches!(&queue[at].request, Request::Tile { cancel, .. } if cancel.is_cancelled());
                if abandoned {
                    if let Request::Tile { reply, .. } = queue.remove(at).request {
                        let _ = reply.send(Err(Error::Cancelled));
                    }
                } else {
                    at += 1;
                }
            }
            let Some(next) = next_job(&queue) else { continue };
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
            Request::Save { doc, path, security, reply } => {
                let _ = reply.send(self.save(doc, path, security));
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
            Request::Redact { doc, page, areas, reply } => {
                let _ = reply.send(self.redact(doc, page, areas));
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
            Request::Scratch { doc, reply } => {
                let _ = reply.send(self.scratch_copy(doc));
            }
            Request::Backdrop { doc, page, scale, keep, reply } => {
                let _ = reply.send(self.page_backdrop(doc, page, scale, &keep));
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
            joining: false,
            text_undo: Vec::new(),
            text_redo: Vec::new(),
            origin: (0..info.page_count).map(Some).collect(),
            source: None,
            captured: HashSet::new(),
            rewrites: HashMap::new(),
            spaced: HashMap::new(),
            codes: HashMap::new(),
            document,
            backing: None,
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

    fn save(&mut self, id: DocId, target: Option<PathBuf>, security: Option<Security>) -> Result<DocInfo> {
        let doc = self.docs.get(&id).ok_or(Error::UnknownDocument)?;
        let target = target.unwrap_or_else(|| doc.path.clone());
        // The password the saved file will open with.
        let password = match &security {
            None => doc.password.clone(),
            Some(Security::Remove) => None,
            Some(Security::Set(password)) => Some(password.clone()),
        };
        let name = target
            .file_name()
            .ok_or_else(|| Error::BadRequest("the save location is not a file".into()))?;
        // Write a complete new file beside the destination first, so a failure part-way
        // (disk full, power cut) never damages the existing file.
        let temp = target.with_file_name(format!(".{}.{}.saving", name.to_string_lossy(), std::process::id()));
        let mut temp = temp;
        let mut checked = self.write_copy(id, doc, &temp, &target, security.as_ref());
        if matches!(checked, Err(Error::Io(_))) {
            // The folder may not allow new files although the file itself can be
            // written (some synced and protected folders): build the copy elsewhere.
            let _ = std::fs::remove_file(&temp);
            let dir = std::env::temp_dir().join("pdf-reader-working");
            let _ = std::fs::create_dir_all(&dir);
            temp = dir.join(format!("{}.{}.saving", name.to_string_lossy(), std::process::id()));
            checked = self.write_copy(id, doc, &temp, &target, security.as_ref());
        }
        let placed = checked.map_err(|e| match e {
            Error::Io(_) => Error::CannotSave(why_not_saved(&target, None)),
            other => other,
        })
        .and_then(|()| {
            // Swapped in whole where the system allows; otherwise written over the old
            // file, which works when another program is only looking at it.
            std::fs::rename(&temp, &target).or_else(|_| std::fs::copy(&temp, &target).map(|_| ())).map_err(|e| Error::CannotSave(why_not_saved(&target, Some(&e))))
        });
        let _ = std::fs::remove_file(&temp);
        let _ = std::fs::remove_file(temp.with_extension("second"));
        placed?;

        // Carry on from the file just written, so memory and disk agree and the old
        // file is let go of. The document in memory is only replaced once that worked.
        let (fresh, info) = self.load(id, &target, password.as_deref())?;
        self.docs.insert(id, fresh);
        Ok(info)
    }

    /// Writes the document as it stands to `temp`, puts back the letter spacing PDFium
    /// drops from changed pages, and reads the result back to be sure it opens with
    /// the same pages. `target` is only used to word errors.
    fn write_copy(&self, id: DocId, doc: &OpenDoc<'a>, temp: &Path, target: &Path, security: Option<&Security>) -> Result<()> {
        let io = |e: std::io::Error| Error::Io(format!("{}: {e}", target.display()));
        // A change of password starts from a copy without any protection.
        let password = if security.is_some() { None } else { doc.password.as_deref() };
        let reads_back = |file: &Path, password: Option<&str>| self.load(id, file, password).map(|(_, info)| info.page_count) == Ok(doc.page_count);
        std::fs::File::create(temp).map_err(io).and_then(|file| {
            let file = doc
                .document
                .save_with(file, security.is_some())
                .map_err(|()| Error::Io(format!("{}: could not write the file", target.display())))?;
            file.sync_all().map_err(io)
        })?;
        // Read the new file back before it replaces anything: if it does not open with the
        // same pages, the original is left exactly as it was.
        if !reads_back(temp, password) {
            return Err(Error::Engine("the saved file did not read back correctly, so the original was kept".into()));
        }
        let second = temp.with_extension("second");
        let wanted = doc.wanted_spacing();
        if !wanted.is_empty() {
            // The spacing goes into a second copy, which only takes the first one's
            // place if it too reads back; otherwise the file is kept as PDFium wrote it.
            if let Ok(Some(spaced)) = spacing::restore(temp, password, &wanted) {
                let good = std::fs::write(&second, spaced).is_ok() && reads_back(&second, password) && std::fs::rename(&second, temp).is_ok();
                if !good {
                    let _ = std::fs::remove_file(&second);
                }
            }
        }
        if let Some(Security::Set(new)) = security {
            // Unlike the spacing, this step must not be skipped quietly: a file the
            // user believes is protected has to be protected, or not be written at all.
            let good = crate::lock::lock(temp, new).is_ok_and(|locked| {
                std::fs::write(&second, locked).is_ok()
                    && reads_back(&second, Some(new))
                    && !reads_back(&second, None)
                    && std::fs::rename(&second, temp).is_ok()
            });
            if !good {
                let _ = std::fs::remove_file(&second);
                return Err(Error::Engine("the password could not be put on this file, so it was left as it was".into()));
            }
        }
        Ok(())
    }

    /// Makes the file the document is read from agree with the document in memory,
    /// when pages hold letter spacing that only saving can put back: the document is
    /// written to a working copy and read again from there. The user's own file is
    /// not touched. Needed before pages are rearranged, which lets go of every page.
    fn settle(&mut self, id: DocId) -> Result<()> {
        let doc = self.docs.get(&id).ok_or(Error::UnknownDocument)?;
        if doc.spaced.is_empty() {
            return Ok(());
        }
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join("pdf-reader-working");
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        let copy = dir.join(format!("{}-{}-{}.pdf", std::process::id(), id, NEXT.fetch_add(1, Ordering::Relaxed)));
        let written = self.write_copy(id, doc, &copy, &doc.path, None).and_then(|()| self.load(id, &copy, doc.password.as_deref()));
        match written {
            Ok((mut fresh, _)) => {
                fresh.path = doc.path.clone();
                fresh.backing = Some(Backing(copy));
                self.docs.insert(id, fresh);
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&copy);
                Err(e)
            }
        }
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
        let lib = self.lib;
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        doc.keep_spacing(page);
        if !doc.survives_rewrite(lib, page) {
            return Err(Error::BadRequest(FRAGILE_PAGE.into()));
        }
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

    /// Changes a line's words. When the new words run past the right-hand edge of the
    /// line's paragraph, the overflow is carried to the start of the next line, and so
    /// on down the paragraph, the way a word processor wraps.
    fn edit_text(&mut self, id: DocId, page: u32, edit: TextEdit) -> Result<TextEditResult> {
        let plan = self.wrap_plan(id, page, &edit);
        let mut result = self.edit_line(id, page, edit.clone())?;
        let Some(plan) = plan else { return Ok(result) };
        if let Some(doc) = self.docs.get_mut(&id) {
            doc.joining = true;
        }
        let wrapped = self.wrap_from(id, page, &plan, &edit, &mut result);
        if let Some(doc) = self.docs.get_mut(&id) {
            doc.joining = false;
        }
        // A wrap that could not be finished leaves the line long, as typed.
        let _ = wrapped;
        Ok(result)
    }

    /// Works out, before a line is changed, where its paragraph ends on the right and
    /// which lines follow it. None when the line is not plain left-set running text.
    fn wrap_plan(&mut self, id: DocId, page: u32, edit: &TextEdit) -> Option<WrapPlan> {
        let doc = self.docs.get_mut(&id)?;
        doc.page(page).ok()?;
        let loaded = doc.pages.front()?;
        if loaded.geometry.turns() != 0 {
            return None;
        }
        let pieces = loaded.page.text_pieces();
        let lines = textedit::lines(&pieces, &loaded.geometry);
        let close = |a: &Rect, b: &Rect| (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0 && (a.w - b.w).abs() < 1.5 && (a.h - b.h).abs() < 1.5;
        let at = lines.iter().position(|l| close(&l.line.rect, &edit.rect))?;
        let target = &lines[at];
        if !target.line.editable || !target.followers.is_empty() || textedit::setting(&lines, at, loaded.geometry.view_w) != textedit::Setting::Left {
            return None;
        }
        let t = &target.line;
        let alone = |l: &textedit::Line| lines.iter().filter(|o| (o.line.baseline - l.line.baseline).abs() < l.line.size * 0.5).count() == 1;
        if !alone(target) {
            return None;
        }
        let same_look = |l: &TextLine| l.font == t.font && (l.size - t.size).abs() < 0.3 && l.bold == t.bold && l.italic == t.italic;
        // The lines of one paragraph stand one below the other at an even distance.
        let mut below: Vec<&textedit::Line> = lines.iter().filter(|l| l.line.baseline > t.baseline + 1.0 && same_look(&l.line) && l.line.editable && alone(l)).collect();
        below.sort_by(|a, b| a.line.baseline.total_cmp(&b.line.baseline));
        let mut next = Vec::new();
        let mut leading = t.size * 1.2;
        let mut last = t.baseline;
        let mut left = None;
        for l in below {
            let gap = l.line.baseline - last;
            let even = next.is_empty() && gap < t.size * 1.7 || !next.is_empty() && (gap - leading).abs() < leading * 0.12;
            // Later lines share a left edge; the first may be set in from it.
            let lined_up = left.is_none_or(|x: f32| (l.line.rect.x - x).abs() < 1.5) && (left.is_some() || l.line.rect.x <= t.rect.x + 1.5);
            if !even || !lined_up {
                break;
            }
            if next.is_empty() {
                leading = gap;
            }
            left = Some(l.line.rect.x);
            last = l.line.baseline;
            next.push((l.line.rect, l.line.text.clone(), l.line.baseline));
        }
        let left = left.unwrap_or(t.rect.x);
        // The right-hand edge: as far as this paragraph's lines reach, or failing that
        // the lines above it, or the page's own margin mirrored.
        let column: Vec<&TextLine> = lines.iter().map(|l| &l.line).filter(|l| same_look(l) && (l.rect.x - left).abs() < 1.5 || close(&l.rect, &t.rect)).collect();
        let reach = column.iter().map(|l| l.rect.x + l.rect.w).fold(0.0, f32::max);
        let margin = lines.iter().map(|l| l.line.rect.x).fold(f32::MAX, f32::min).clamp(18.0, 144.0);
        let limit = if column.len() >= 3 { reach } else { reach.max(loaded.geometry.view_w - margin) };
        // Free room below the last line decides whether one more line can be added.
        let bottom = last + leading;
        let room = bottom < loaded.geometry.view_h - 18.0
            && !lines.iter().any(|l| l.line.baseline > last + 1.0 && l.line.rect.y < bottom + 1.0 && l.line.rect.x < limit && l.line.rect.x + l.line.rect.w > left);
        Some(WrapPlan { x: t.rect.x, baseline: t.baseline, limit, left, leading, next, room, font: t.font.clone(), size: edit.size.unwrap_or(t.size), color: edit.color.clone().unwrap_or_else(|| t.color.clone()), bold: edit.bold.unwrap_or(t.bold), italic: edit.italic.unwrap_or(t.italic) })
    }

    /// Carries what does not fit on the changed line down the paragraph.
    fn wrap_from(&mut self, id: DocId, page: u32, plan: &WrapPlan, edit: &TextEdit, result: &mut TextEditResult) -> Result<()> {
        let _ = edit;
        let mut text;
        let mut carried = String::new();
        let mut step = 0;
        // The line being worked on is known by where it stands, since words can repeat.
        let mut place = (plan.x, plan.baseline);
        let here = |lines: &[TextLine], place: (f32, f32)| lines.iter().find(|l| (l.rect.x - place.0).abs() < 1.5 && (l.baseline - place.1).abs() < 0.5).cloned();
        loop {
            // Shorten the line a word at a time until it ends inside the paragraph.
            loop {
                let Some(line) = here(&result.lines, place) else { return Ok(()) };
                text = line.text.trim().to_owned();
                let over = line.rect.x + line.rect.w - plan.limit;
                if over <= 0.5 {
                    break;
                }
                let words: Vec<&str> = text.split(' ').collect();
                if words.len() < 2 {
                    break;
                }
                // A first guess from the line's width, then one word at a time.
                let keep = (((line.rect.w - over) / line.rect.w) * text.chars().count() as f32) as usize;
                let mut count = 0;
                let mut length = 0;
                for word in &words {
                    if length + word.chars().count() > keep && count > 0 {
                        break;
                    }
                    length += word.chars().count() + 1;
                    count += 1;
                }
                let count = count.clamp(1, words.len() - 1);
                let moved = words[count..].join(" ");
                carried = if carried.is_empty() { moved } else { format!("{moved} {carried}") };
                let shorter = words[..count].join(" ");
                let rect = line.rect;
                *result = merge(self.edit_line(id, page, TextEdit { rect, text: shorter, font: None, size: None, color: None, bold: None, italic: None })?, result);
            }
            if carried.is_empty() {
                return Ok(());
            }
            // What was taken off goes to the front of the next line, or onto a new one.
            if let Some((rect, words, baseline)) = plan.next.get(step) {
                place = (rect.x, *baseline);
                text = format!("{carried} {}", words.trim());
                carried = String::new();
                *result = merge(self.edit_line(id, page, TextEdit { rect: *rect, text: text.clone(), font: None, size: None, color: None, bold: None, italic: None })?, result);
                step += 1;
            } else if plan.room && step == plan.next.len() {
                let baseline = plan.next.last().map_or(plan.baseline, |(_, _, b)| *b) + plan.leading;
                let new = NewText { x: plan.left, y: baseline, text: carried.clone(), font: plan.font.clone(), size: plan.size, color: plan.color.clone(), bold: plan.bold, italic: plan.italic };
                *result = merge(self.add_text(id, page, new)?, result);
                return Ok(());
            } else {
                // No room below: the words go back on the end of the line, which stays long.
                if let Some(line) = here(&result.lines, place) {
                    let rect = line.rect;
                    *result = merge(self.edit_line(id, page, TextEdit { rect, text: format!("{text} {carried}"), font: None, size: None, color: None, bold: None, italic: None })?, result);
                }
                return Ok(());
            }
        }
    }

    fn edit_line(&mut self, id: DocId, page: u32, edit: TextEdit) -> Result<TextEditResult> {
        let lib = self.lib;
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        doc.keep_spacing(page);
        if !doc.survives_rewrite(lib, page) {
            return Err(Error::BadRequest(FRAGILE_PAGE.into()));
        }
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
        let by = new_reach - old_reach;
        // A centred line stays centred, and a line set to the right keeps its right
        // edge, when it stands alone and level on an upright page.
        if let (Some(object), true) = (new_object, followers.is_empty() && by.abs() > 0.01 && dx > 0.999 && loaded.geometry.turns() == 0) {
            let index = lines.iter().position(|l| std::ptr::eq(l, target)).unwrap_or(0);
            let slide = match textedit::setting(&lines, index, loaded.geometry.view_w) {
                textedit::Setting::Left => 0.0,
                textedit::Setting::Middle => -by / 2.0,
                textedit::Setting::Right => -by,
            };
            if slide != 0.0 {
                loaded.page.shift_objects(&[object], slide * dx, slide * dy);
            }
        }
        // The rest of the line moves up or along to meet the new words.
        let shift = if !followers.is_empty() && by.abs() > 0.01 { (by * dx, by * dy) } else { (0.0, 0.0) };
        if shift != (0.0, 0.0) {
            loaded.page.shift_objects(&followers, shift.0, shift.1);
        }
        loaded.page.generate_content();
        let change = TextChange { page, old, new: new_object.and_then(|object| loaded.page.object_index(object).map(|index| (object, index))), followers, shift, joined: doc.joining };
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        doc.remember_text_change(change);
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(TextEditResult { lines, substituted })
    }

    fn redact(&mut self, id: DocId, page: u32, areas: Vec<Rect>) -> Result<Redacted> {
        let lib = self.lib;
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        // Earlier versions of edited text are kept for Undo; they go first, or the
        // words being blacked out could live on in them.
        doc.forget_text_history();
        doc.keep_spacing(page);
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let areas: Vec<Rect> = areas.into_iter().filter(|a| a.w > 0.5 && a.h > 0.5).collect();
        let user: Vec<pdfium::UserRect> = areas.iter().map(|a| loaded.geometry.rect_to_user(a)).collect();
        if user.is_empty() {
            return Err(Error::BadRequest("there is nothing marked to black out".into()));
        }
        if user.iter().any(|a| loaded.page.has_form_control_touching(a)) {
            return Err(Error::BadRequest("a box of the form lies under this area, and what is typed in it would stay in the file; empty the box or leave it out of the area".into()));
        }
        // The careful way keeps the page as it is and takes out only what lies under
        // the areas. It is tried on a copy first; if the copy does not come out
        // right, the page is instead turned into a picture and painted over, which
        // always works and leaves nothing behind.
        let careful = doc.survives_rewrite(lib, page) && doc.try_redact(lib, page, &areas, &user).unwrap_or(false);
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let none = HashMap::new();
        let done = if careful { redact_objects(&doc.document, &loaded.page, &user, doc.codes.get(&page).unwrap_or(&none)).ok() } else { None };
        let done = match done {
            Some(done) => done,
            None => {
                let annotations = redact_as_picture(&doc.document, &loaded.page, &user)?;
                // The picture has no letter spacing to keep.
                doc.spaced.remove(&page);
                doc.codes.remove(&page);
                Redacted { annotations, as_picture: true, ..Redacted::default() }
            }
        };
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(done)
    }

    fn undo_text(&mut self, id: DocId, redo: bool) -> Result<Option<TextUndone>> {
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        let mut done = None;
        // An edit made in several steps goes back, or comes again, as one.
        loop {
            let Some(change) = (if redo { doc.text_redo.pop() } else { doc.text_undo.pop() }) else {
                break;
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
            let joined = change.joined;
            if redo { doc.text_undo.push(change) } else { doc.text_redo.push(change) }
            doc.text.retain(|(p, _)| *p != page);
            doc.search_text.remove(&page);
            done = Some(page);
            let more = if redo { doc.text_redo.last().is_some_and(|next| next.joined) } else { joined };
            if !more {
                break;
            }
        }
        let Some(page) = done else { return Ok(None) };
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        Ok(Some(TextUndone { page, lines }))
    }

    fn add_text(&mut self, id: DocId, page: u32, new: NewText) -> Result<TextEditResult> {
        let lib = self.lib;
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        doc.keep_spacing(page);
        if !doc.survives_rewrite(lib, page) {
            return Err(Error::BadRequest(FRAGILE_PAGE.into()));
        }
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
        let change = TextChange { page, old: Vec::new(), new: loaded.page.object_index(made.object).map(|index| (made.object, index)), followers: Vec::new(), shift: (0.0, 0.0), joined: doc.joining };
        let lines = textedit::lines(&loaded.page.text_pieces(), &loaded.geometry).into_iter().map(|l| l.line).collect();
        doc.remember_text_change(change);
        doc.text.retain(|(p, _)| *p != page);
        doc.search_text.remove(&page);
        Ok(TextEditResult { lines, substituted })
    }

    fn scratch_copy(&mut self, id: DocId) -> Result<(DocId, PathBuf)> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let doc = self.docs.get(&id).ok_or(Error::UnknownDocument)?;
        let dir = std::env::temp_dir().join("pdf-reader-working");
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        let file = dir.join(format!("{}-copy-{}.pdf", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let password = doc.password.clone();
        let written = std::fs::File::create(&file)
            .map_err(|e| Error::Io(e.to_string()))
            .and_then(|out| doc.document.save_with(out, false).map(drop).map_err(|()| Error::Io("could not write a working copy".into())));
        let opened = written.and_then(|()| self.open(&file, password.as_deref()));
        match opened {
            Ok(info) => Ok((info.id, file)),
            Err(e) => {
                let _ = std::fs::remove_file(&file);
                Err(e)
            }
        }
    }

    fn page_backdrop(&mut self, id: DocId, page: u32, scale: f32, keep: &[String]) -> Result<(u32, u32, Vec<u8>, Vec<Annotation>)> {
        if !(scale.is_finite() && scale > 0.0 && scale <= 8.0) {
            return Err(Error::BadRequest(format!("scale {scale}")));
        }
        let doc = self.docs.get_mut(&id).ok_or(Error::UnknownDocument)?;
        doc.page(page)?;
        let loaded = doc.pages.front().unwrap();
        let (w, h) = ((loaded.geometry.view_w * scale).round().max(1.0) as i32, (loaded.geometry.view_h * scale).round().max(1.0) as i32);
        loaded.page.hide_upright_text(keep);
        let notes = annotations::list(&loaded.page, &loaded.geometry);
        for typed in notes.iter().filter(|a| a.draft.kind == AnnotationKind::Text) {
            let _ = annotations::remove(&loaded.page, &typed.id);
        }
        let rgba = loaded.page.render(w, h, scale, 0.0, 0.0).ok_or_else(|| Error::Engine("could not draw the page".into()))?;
        Ok((w as u32, h as u32, rgba, notes))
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
                        // PDFium's mark for the hyphen of a word split at the end of a line.
                        '\u{2}' => '-',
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
            scan: read_scan,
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
        self.settle(id)?;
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
        doc.codes.clear();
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
        // Which page of the file each page now is.
        if ok {
            match &edit {
                PageEdit::Rotate { .. } => {}
                PageEdit::Delete { pages } => {
                    let mut at = 0;
                    doc.origin.retain(|_| {
                        at += 1;
                        !pages.contains(&(at - 1))
                    });
                }
                PageEdit::Move { pages, to } => {
                    let moved: Vec<Option<u32>> = pages.iter().map(|p| doc.origin[*p as usize]).collect();
                    let mut at = 0;
                    doc.origin.retain(|_| {
                        at += 1;
                        !pages.contains(&(at - 1))
                    });
                    let to = (*to as usize).min(doc.origin.len());
                    doc.origin.splice(to..to, moved);
                }
                PageEdit::Insert { at, .. } => {
                    let added = insert.as_ref().map_or(0, |other| other.page_count()) as usize;
                    let at = (*at as usize).min(doc.origin.len());
                    doc.origin.splice(at..at, std::iter::repeat_n(None, added));
                }
            }
        }
        drop(insert);

        let info = describe(id, &doc.path, &doc.document)?;
        doc.page_count = info.page_count;
        doc.origin.resize(info.page_count as usize, None);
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

/// What a changed line needs to know to wrap: see `wrap_plan`.
struct WrapPlan {
    /// Where the changed line begins, and the line it stands on.
    x: f32,
    baseline: f32,
    /// The right-hand edge lines may reach, in view space.
    limit: f32,
    /// Where the paragraph's lines begin.
    left: f32,
    /// The distance from one baseline to the next.
    leading: f32,
    /// The lines that follow in the paragraph: box, words and baseline.
    next: Vec<(Rect, String, f32)>,
    /// Whether there is room for one more line under the paragraph.
    room: bool,
    font: String,
    size: f32,
    color: String,
    bold: bool,
    italic: bool,
}

/// The newest state of the page, keeping word of a font that had to stand in earlier.
fn merge(mut new: TextEditResult, old: &TextEditResult) -> TextEditResult {
    new.substituted = new.substituted.or_else(|| old.substituted.clone());
    new
}

/// Says in plain words why a document could not be written to `target`.
fn why_not_saved(target: &Path, error: Option<&std::io::Error>) -> String {
    let folder_gone = target.parent().is_some_and(|dir| !dir.as_os_str().is_empty() && !dir.is_dir());
    let reason = if folder_gone {
        "the folder this file was opened from is no longer there"
    } else if error.is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33)) && cfg!(windows)) {
        "the file is open in another program"
    } else if target.metadata().is_ok_and(|m| m.permissions().readonly()) {
        "the file is marked read-only"
    } else {
        "the file is open in another program, or its folder does not allow changes"
    };
    format!("This file could not be saved here: {reason}. Use Save as to keep your changes in a new file.")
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
        locked: document.is_locked(),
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
