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

use pdfium_render::prelude::*;

use crate::error::{Error, Result};
use crate::geometry::PageGeometry;
use crate::search;
use crate::types::*;

/// Largest tile edge the engine will rasterise, in device pixels.
pub const MAX_TILE_EDGE: u32 = 4096;
/// Width of the extra strip rendered to the left of each tile, in points.
const LEFT_PAD_POINTS: f32 = 32.0;
/// How many parsed pages to keep per document.
const PAGE_CACHE: usize = 12;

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
    Open { path: PathBuf, password: Option<String>, reply: Reply<DocInfo> },
    Close { doc: DocId, reply: Reply<()> },
    Tile { req: TileRequest, cancel: CancelToken, reply: Reply<Tile> },
    Text { doc: DocId, page: u32, reply: Reply<Arc<PageText>> },
    Links { doc: DocId, page: u32, reply: Reply<Vec<LinkInfo>> },
    Outline { doc: DocId, reply: Reply<Vec<OutlineItem>> },
    Search { doc: DocId, page: u32, query: String, options: SearchOptions, cancel: CancelToken, reply: Reply<Vec<SearchHit>> },
    ViewY { doc: DocId, page: u32, user_y: f32, reply: Reply<f32> },
    PageLabel { doc: DocId, page: u32, reply: Reply<Option<String>> },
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
                Worker::new(&pdfium).run(rx);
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
            .send(Job { priority, request: make(reply) })
            .map_err(|_| Error::EngineUnavailable("engine thread has stopped".into()))?;
        rx.recv()
            .map_err(|_| Error::EngineUnavailable("engine thread has stopped".into()))?
    }

    pub fn open(&self, path: impl Into<PathBuf>, password: Option<String>) -> Result<DocInfo> {
        let path = path.into();
        self.call(Priority::Interactive, |reply| Request::Open { path, password, reply })
    }

    pub fn close(&self, doc: DocId) -> Result<()> {
        self.call(Priority::Interactive, |reply| Request::Close { doc, reply })
    }

    pub fn render_tile(&self, req: TileRequest, priority: Priority, cancel: CancelToken) -> Result<Tile> {
        self.call(priority, |reply| Request::Tile { req, cancel, reply })
    }

    pub fn page_text(&self, doc: DocId, page: u32) -> Result<Arc<PageText>> {
        self.call(Priority::Visible, |reply| Request::Text { doc, page, reply })
    }

    pub fn page_links(&self, doc: DocId, page: u32) -> Result<Vec<LinkInfo>> {
        self.call(Priority::Visible, |reply| Request::Links { doc, page, reply })
    }

    pub fn outline(&self, doc: DocId) -> Result<Vec<OutlineItem>> {
        self.call(Priority::Visible, |reply| Request::Outline { doc, reply })
    }

    /// Searches a single page. Callers walk the pages themselves so that a long search
    /// never blocks drawing and can be abandoned between pages.
    pub fn search_page(&self, doc: DocId, page: u32, query: &str, options: SearchOptions, cancel: CancelToken) -> Result<Vec<SearchHit>> {
        let query = query.to_owned();
        self.call(Priority::Background, |reply| Request::Search { doc, page, query, options, cancel, reply })
    }

    /// Converts a vertical position in raw PDF coordinates (as stored in bookmarks) to view space.
    pub fn view_y(&self, doc: DocId, page: u32, user_y: f32) -> Result<f32> {
        self.call(Priority::Interactive, |reply| Request::ViewY { doc, page, user_y, reply })
    }

    pub fn page_label(&self, doc: DocId, page: u32) -> Result<Option<String>> {
        self.call(Priority::Background, |reply| Request::PageLabel { doc, page, reply })
    }
}

struct LoadedPage<'a> {
    index: u32,
    page: PdfPage<'a>,
    geometry: PageGeometry,
}

struct OpenDoc<'a> {
    // Field order matters: pages must drop before the document that owns them.
    pages: VecDeque<LoadedPage<'a>>,
    text: VecDeque<(u32, Arc<PageText>)>,
    search_text: HashMap<u32, Arc<search::SearchText>>,
    page_count: u32,
    document: PdfDocument<'a>,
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
            let page = self.document.pages().get(index as PdfPageIndex).map_err(engine_err)?;
            let geometry = PageGeometry::of(&page);
            self.pages.push_front(LoadedPage { index, page, geometry });
            self.pages.truncate(PAGE_CACHE);
        }
        Ok(self.pages.front().unwrap())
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
    pdfium: &'a Pdfium,
    docs: HashMap<DocId, OpenDoc<'a>>,
    next_id: DocId,
}

impl<'a> Worker<'a> {
    fn new(pdfium: &'a Pdfium) -> Self {
        Worker { pdfium, docs: HashMap::new(), next_id: 1 }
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
            Request::Open { path, password, reply } => {
                let _ = reply.send(self.open(&path, password.as_deref()));
            }
            Request::Close { doc, reply } => {
                self.docs.remove(&doc);
                let _ = reply.send(Ok(()));
            }
            Request::Tile { req, cancel, reply } => {
                let result = if cancel.is_cancelled() { Err(Error::Cancelled) } else { self.tile(req) };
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
            Request::Search { doc, page, query, options, cancel, reply } => {
                let result = if cancel.is_cancelled() {
                    Err(Error::Cancelled)
                } else {
                    self.doc(doc).and_then(|d| search_page(d, page, &query, options))
                };
                let _ = reply.send(result);
            }
            Request::ViewY { doc, page, user_y, reply } => {
                let _ = reply.send(
                    self.doc(doc).and_then(|d| d.page(page).map(|p| p.geometry.to_view(0.0, user_y).1)),
                );
            }
            Request::PageLabel { doc, page, reply } => {
                let _ = reply.send(
                    self.doc(doc).and_then(|d| d.page(page).map(|p| p.page.label().map(str::to_owned))),
                );
            }
        }
    }

    fn open(&mut self, path: &Path, password: Option<&str>) -> Result<DocInfo> {
        if !path.is_file() {
            return Err(Error::Io(path.display().to_string()));
        }
        let document = self.pdfium.load_pdf_from_file(path, password).map_err(|e| match e {
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => Error::PasswordRequired,
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => Error::InvalidPdf,
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => Error::UnsupportedSecurity,
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FileError) | PdfiumError::IoError(_) => {
                Error::Io(path.display().to_string())
            }
            other => engine_err(other),
        })?;

        let pages: Vec<PageSize> = document
            .pages()
            .page_sizes()
            .map_err(engine_err)?
            .iter()
            .map(|r| PageSize { w: r.width().value, h: r.height().value })
            .collect();
        if pages.is_empty() {
            return Err(Error::InvalidPdf);
        }

        let meta = |tag| {
            document
                .metadata()
                .get(tag)
                .map(|t| t.value().trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let permissions = document.permissions();
        let id = self.next_id;
        self.next_id += 1;

        let info = DocInfo {
            id,
            path: path.display().to_string(),
            page_count: pages.len() as u32,
            title: meta(PdfDocumentMetadataTagType::Title),
            author: meta(PdfDocumentMetadataTagType::Author),
            subject: meta(PdfDocumentMetadataTagType::Subject),
            creator: meta(PdfDocumentMetadataTagType::Creator),
            producer: meta(PdfDocumentMetadataTagType::Producer),
            can_copy: permissions.can_extract_text_and_graphics().unwrap_or(true),
            can_print: permissions.can_print_high_quality().unwrap_or(true)
                || permissions.can_print_only_low_quality().unwrap_or(true),
            has_outline: document.bookmarks().root().is_some(),
            pages,
        };

        self.docs.insert(
            id,
            OpenDoc {
                pages: VecDeque::new(),
                text: VecDeque::new(),
                search_text: HashMap::new(),
                page_count: info.page_count,
                document,
            },
        );
        Ok(info)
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
        let pad = ((LEFT_PAD_POINTS * req.scale).ceil() as i32).clamp(8, 384).min(req.x.max(0));
        // Two spare columns on the right keep anti-aliasing at that edge exact as well.
        let (bw, bh) = (req.w as i32 + pad + 2, req.h as i32);
        let mut bitmap = PdfBitmap::empty(bw, bh, PdfBitmapFormat::BGRA).map_err(engine_err)?;
        let config = PdfRenderConfig::new()
            // Form field contents are drawn from their saved appearance; the matrix
            // renderer is used because it positions tiles exactly. The offsets are whole
            // pixels, so every tile samples the page on the same pixel grid.
            .render_form_data(false)
            // A fixed size makes the white fill and the clip cover the whole bitmap.
            .set_fixed_size(bw, bh)
            .apply_matrix(PdfMatrix::new(req.scale, 0.0, 0.0, req.scale, (pad - req.x) as f32, -req.y as f32))
            .map_err(engine_err)?
            .set_clear_color(PdfColor::WHITE)
            .render_annotations(true)
            // Ask PDFium for RGBA byte order so no per-pixel conversion is needed.
            .set_reverse_byte_order(true);
        loaded.page.render_into_bitmap_with_config(&mut bitmap, &config).map_err(engine_err)?;

        let raw = bitmap.as_raw_bytes();
        let stride = raw.len() / bh as usize;
        if stride < bw as usize * 4 {
            return Err(Error::Engine(format!("unexpected bitmap stride {stride}")));
        }
        let row_len = req.w as usize * 4;
        let mut rgba = Vec::with_capacity(row_len * req.h as usize);
        for row in 0..req.h as usize {
            let start = row * stride + pad as usize * 4;
            rgba.extend_from_slice(&raw[start..start + row_len]);
        }
        // Anything outside the page (tiles that overhang its edge) stays transparent black
        // in PDFium's buffer; make the whole tile opaque so it composites predictably.
        for px in rgba.chunks_exact_mut(4) {
            if px[3] == 0 {
                px.copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        Ok(Tile { w: req.w, h: req.h, rgba })
    }
}

fn engine_err(e: PdfiumError) -> Error {
    Error::Engine(format!("{e:?}"))
}

fn extract_text(page: &PdfPage, geometry: &PageGeometry) -> Result<PageText> {
    let text_page = page.text().map_err(engine_err)?;
    let chars = text_page.chars();
    let mut text = String::with_capacity(chars.len());
    let mut boxes = Vec::with_capacity(chars.len() * 4);
    for ch in chars.iter() {
        let c = ch.unicode_char().filter(|c| *c != '\0').unwrap_or('\u{FFFD}');
        text.push(c);
        // Generated characters (line breaks, inferred spaces) have no box of their own.
        let rect = match ch.loose_bounds() {
            Ok(r) if r.width().value > 0.0 || r.height().value > 0.0 => geometry.rect_to_view(&r),
            _ => Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
        };
        boxes.extend_from_slice(&[rect.x, rect.y, rect.w, rect.h]);
    }
    Ok(PageText { text, boxes })
}

fn search_page(doc: &mut OpenDoc, page: u32, query: &str, options: SearchOptions) -> Result<Vec<SearchHit>> {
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

fn dest_target(dest: &PdfDestination) -> (Option<u32>, Option<f32>) {
    let page = dest.page_index().ok().map(|p| p as u32);
    let y = match dest.view_settings() {
        Ok(PdfDestinationViewSettings::SpecificCoordinatesAndZoom(_, y, _)) => y.map(|v| v.value),
        Ok(PdfDestinationViewSettings::FitPageHorizontallyToWindow(y)) => y.map(|v| v.value),
        Ok(PdfDestinationViewSettings::FitPageToRectangle(r)) => Some(r.top().value),
        _ => None,
    };
    (page, y)
}

/// Resolves an action or destination to (page, raw user-space y, uri).
fn resolve(action: Option<PdfAction>, dest: Option<PdfDestination>) -> (Option<u32>, Option<f32>, Option<String>) {
    if let Some(dest) = dest {
        let (page, y) = dest_target(&dest);
        if page.is_some() {
            return (page, y, None);
        }
    }
    if let Some(action) = action {
        if let Some(local) = action.as_local_destination_action() {
            if let Ok(dest) = local.destination() {
                let (page, y) = dest_target(&dest);
                return (page, y, None);
            }
        }
        if let Some(uri) = action.as_uri_action() {
            return (None, None, uri.uri().ok().filter(|u| !u.is_empty()));
        }
    }
    (None, None, None)
}

fn outline(document: &PdfDocument) -> Vec<OutlineItem> {
    // Damaged files can contain cyclic outlines, so bound both depth and total size.
    const MAX_DEPTH: usize = 24;
    const MAX_ITEMS: usize = 20_000;

    fn walk(first: Option<PdfBookmark>, depth: usize, budget: &mut usize) -> Vec<OutlineItem> {
        let mut items = Vec::new();
        let mut node = first;
        while let Some(bookmark) = node {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let (page, y, uri) = resolve(bookmark.action(), bookmark.destination());
            let children = if depth < MAX_DEPTH { walk(bookmark.first_child(), depth + 1, budget) } else { Vec::new() };
            items.push(OutlineItem {
                title: bookmark.title().unwrap_or_default().trim().to_owned(),
                page,
                y,
                uri,
                children,
            });
            node = bookmark.next_sibling();
        }
        items
    }

    let mut budget = MAX_ITEMS;
    walk(document.bookmarks().root(), 0, &mut budget)
}

fn links(doc: &mut OpenDoc, page: u32) -> Result<Vec<LinkInfo>> {
    let loaded = doc.page(page)?;
    let mut out = Vec::new();
    for link in loaded.page.links().iter() {
        let Ok(rect) = link.rect() else { continue };
        let (target, y, uri) = resolve(link.action(), link.destination());
        if target.is_none() && uri.is_none() {
            continue;
        }
        out.push(LinkInfo { rect: loaded.geometry.rect_to_view(&rect), page: target, y, uri });
    }
    Ok(out)
}
