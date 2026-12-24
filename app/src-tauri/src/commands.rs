//! Commands the interface can call. Each one hands the work to the engine on a
//! background thread so the window never freezes.

use std::sync::Arc;

use pdf_core::{
    Annotation, AnnotationDraft, CancelToken, DocId, DocInfo, Error, FieldChange, FormField,
    LinkInfo, NewText, OutlineItem, PageEdit, PageText, Priority, Rect, Redacted, SearchHit,
    SearchOptions, Security, TextEdit, TextEditResult, TextLine, TextUndone, TileRequest,
};
use serde::Serialize;
use tauri::ipc::{Channel, Response};
use tauri::State;

use crate::AppState;

type CmdResult<T> = Result<T, Error>;

/// Runs blocking engine work off the async runtime's core threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| Error::Engine(format!("background task failed: {e}")))?
}

fn register(state: &AppState, ticket: Option<u64>) -> CancelToken {
    let token = CancelToken::new();
    if let Some(ticket) = ticket {
        state.tickets.lock().unwrap().insert(ticket, token.clone());
    }
    token
}

fn release(state: &AppState, ticket: Option<u64>) {
    if let Some(ticket) = ticket {
        state.tickets.lock().unwrap().remove(&ticket);
    }
}

#[tauri::command]
pub fn take_pending_files(state: State<'_, AppState>) -> Vec<String> {
    std::mem::take(&mut *state.pending_files.lock().unwrap())
}

/// Opens another window of the app, showing `path` if one is given.
#[tauri::command]
pub async fn new_window(app: tauri::AppHandle, path: Option<String>, x: Option<f64>, y: Option<f64>) -> Result<(), String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(2);
    let label = format!("window-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    // The file travels in the address, percent-encoded, and the new window opens it.
    let mut address = String::from("index.html");
    if let Some(path) = path {
        address.push_str("?open=");
        for byte in path.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                address.push(byte as char);
            } else {
                address.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    let window = tauri::WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::App(address.into()))
        .title("Inkwell")
        .inner_size(1200.0, 850.0)
        .min_inner_size(480.0, 360.0);
    // On Windows a trackpad pinch only reaches the page when the web view's own zoom
    // is switched on; the page then takes the pinch for itself (see main.tsx). The
    // first window gets the same setting from tauri.windows.conf.json.
    #[cfg(windows)]
    let window = window.zoom_hotkeys_enabled(true);
    // A tab pulled out of a window opens where it was let go, kept on the screen.
    let window = match (x, y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => window.position(x.max(0.0), y.max(0.0)),
        _ => window,
    };
    window
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A PDF on this computer that has not been opened here yet.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggested {
    path: String,
    /// When it was last changed, in milliseconds since 1970.
    modified: u64,
}

/// The newest PDFs in the folders where they usually arrive: Downloads, Documents and
/// the Desktop. Nothing is opened or read; only names and dates are looked at.
#[tauri::command]
pub async fn suggested_files(app: tauri::AppHandle) -> Vec<Suggested> {
    use tauri::Manager;
    let paths = app.path();
    let folders: Vec<std::path::PathBuf> = [paths.download_dir(), paths.document_dir(), paths.desktop_dir()].into_iter().flatten().collect();
    tauri::async_runtime::spawn_blocking(move || {
        let mut found: Vec<Suggested> = Vec::new();
        for folder in folders {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten().take(5000) {
                let path = entry.path();
                if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                found.push(Suggested { path: path.display().to_string(), modified });
            }
        }
        found.sort_by(|a, b| b.modified.cmp(&a.modified));
        found.dedup_by(|a, b| a.path == b.path);
        found.truncate(24);
        found
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn open_document(
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> CmdResult<DocInfo> {
    let engine = state.engine.clone();
    blocking(move || engine.open(path, password)).await
}

#[tauri::command]
pub async fn close_document(state: State<'_, AppState>, doc: DocId) -> CmdResult<()> {
    let engine = state.engine.clone();
    blocking(move || engine.close(doc)).await
}

/// Returns raw RGBA pixels (`w * h * 4` bytes) with no encoding step.
#[tauri::command]
pub async fn render_tile(
    state: State<'_, AppState>,
    request: TileRequest,
    background: bool,
    ticket: Option<u64>,
) -> CmdResult<Response> {
    let engine = state.engine.clone();
    let token = register(&state, ticket);
    let priority = if background {
        Priority::Background
    } else {
        Priority::Visible
    };
    let result = blocking(move || engine.render_tile(request, priority, token)).await;
    release(&state, ticket);
    result.map(|tile| Response::new(tile.rgba))
}

/// Adds a line to a small diagnostics file in the temporary folder of this computer.
/// Nothing leaves the machine; the file helps track down faults seen on one PC only.
#[tauri::command]
pub fn note(text: String) {
    use std::io::Write;
    let dir = std::env::temp_dir().join("pdf-reader-working");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join("diagnostics.log");
    // Start again rather than grow without end.
    if std::fs::metadata(&file).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&file);
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line: String = text.chars().filter(|c| !c.is_control()).take(600).collect();
    if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(out, "{seconds} {} {line}", env!("CARGO_PKG_VERSION"));
    }
}

/// Abandons queued work the interface no longer needs, such as tiles scrolled out of view.
#[tauri::command]
pub fn cancel(state: State<'_, AppState>, tickets: Vec<u64>) {
    let map = state.tickets.lock().unwrap();
    for ticket in tickets {
        if let Some(token) = map.get(&ticket) {
            token.cancel();
        }
    }
}

#[tauri::command]
pub async fn page_text(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Arc<PageText>> {
    let engine = state.engine.clone();
    blocking(move || engine.page_text(doc, page)).await
}

#[tauri::command]
pub async fn page_links(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Vec<LinkInfo>> {
    let engine = state.engine.clone();
    blocking(move || engine.page_links(doc, page)).await
}

#[tauri::command]
pub async fn outline(state: State<'_, AppState>, doc: DocId) -> CmdResult<Vec<OutlineItem>> {
    let engine = state.engine.clone();
    blocking(move || engine.outline(doc)).await
}

#[tauri::command]
pub async fn view_y(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    user_y: f32,
) -> CmdResult<f32> {
    let engine = state.engine.clone();
    blocking(move || engine.view_y(doc, page, user_y)).await
}

#[tauri::command]
pub async fn page_label(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Option<String>> {
    let engine = state.engine.clone();
    blocking(move || engine.page_label(doc, page)).await
}

#[tauri::command]
pub async fn annotations(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Vec<Annotation>> {
    let engine = state.engine.clone();
    blocking(move || engine.annotations(doc, page)).await
}

/// Adds an annotation; with `id`, restores a removed one under its old id.
#[tauri::command]
pub async fn add_annotation(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    draft: AnnotationDraft,
    id: Option<String>,
) -> CmdResult<Annotation> {
    let engine = state.engine.clone();
    blocking(move || engine.add_annotation(doc, page, draft, id)).await
}

#[tauri::command]
pub async fn remove_annotation(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    id: String,
) -> CmdResult<()> {
    let engine = state.engine.clone();
    blocking(move || engine.remove_annotation(doc, page, &id)).await
}

#[tauri::command]
pub async fn set_annotation_contents(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    id: String,
    contents: String,
) -> CmdResult<Annotation> {
    let engine = state.engine.clone();
    blocking(move || engine.set_annotation_contents(doc, page, &id, &contents)).await
}

/// Saves the document over its own file, or to `path` for "Save As".
#[tauri::command]
pub async fn save_document(
    state: State<'_, AppState>,
    doc: DocId,
    path: Option<String>,
    security: Option<Security>,
) -> CmdResult<DocInfo> {
    let engine = state.engine.clone();
    blocking(move || match security {
        Some(security) => engine.save_secured(doc, path.map(Into::into), security),
        None => engine.save(doc, path.map(Into::into)),
    })
    .await
}

/// Converts the document to a Word file at `path`.
#[tauri::command]
pub async fn export_word(
    state: State<'_, AppState>,
    doc: DocId,
    page_count: u32,
    title: String,
    path: String,
    layout: Option<pdf_core::convert::WordLayout>,
) -> CmdResult<()> {
    let engine = state.engine.clone();
    blocking(move || {
        pdf_core::convert::export_docx(
            &engine,
            doc,
            page_count,
            &title,
            std::path::Path::new(&path),
            layout.unwrap_or_default(),
            &CancelToken::new(),
            |_| {},
        )
    })
    .await
}

/// Whether the document seems to be a scan with no text of its own.
#[tauri::command]
pub async fn looks_scanned(state: State<'_, AppState>, doc: DocId) -> CmdResult<bool> {
    let engine = state.engine.clone();
    blocking(move || engine.looks_scanned(doc)).await
}

/// Reads the words off every scanned page and sets them invisibly on it, so the
/// document can be searched, copied from and converted. Reports each page as it is done.
#[tauri::command]
pub async fn read_scans(
    state: State<'_, AppState>,
    doc: DocId,
    page_count: u32,
    on_progress: Channel<u32>,
) -> CmdResult<pdf_core::ocr::Summary> {
    let engine = state.engine.clone();
    blocking(move || {
        pdf_core::ocr::run(&engine, doc, page_count, &CancelToken::new(), |done| {
            let _ = on_progress.send(done);
        })
    })
    .await
}

/// The fillable form controls on a page.
#[tauri::command]
pub async fn form_fields(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Vec<FormField>> {
    let engine = state.engine.clone();
    blocking(move || engine.form_fields(doc, page)).await
}

/// Fills in one form control; returns the page's controls as they are afterwards.
#[tauri::command]
pub async fn set_form_field(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    index: u32,
    change: FieldChange,
) -> CmdResult<Vec<FormField>> {
    let engine = state.engine.clone();
    blocking(move || engine.set_form_field(doc, page, index, change)).await
}

/// The page's own text, in the stretches offered for editing.
#[tauri::command]
pub async fn text_lines(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
) -> CmdResult<Vec<TextLine>> {
    let engine = state.engine.clone();
    blocking(move || engine.text_lines(doc, page)).await
}

/// Changes or deletes a stretch of the page's own text.
#[tauri::command]
pub async fn edit_text(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    edit: TextEdit,
) -> CmdResult<TextEditResult> {
    let engine = state.engine.clone();
    blocking(move || engine.edit_text(doc, page, edit)).await
}

/// Sets new words on the page.
#[tauri::command]
pub async fn add_text(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    text: NewText,
) -> CmdResult<TextEditResult> {
    let engine = state.engine.clone();
    blocking(move || engine.add_text(doc, page, text)).await
}

/// Blacks out areas of a page for good: what is under them leaves the document.
#[tauri::command]
pub async fn redact(
    state: State<'_, AppState>,
    doc: DocId,
    page: u32,
    areas: Vec<Rect>,
) -> CmdResult<Redacted> {
    let engine = state.engine.clone();
    blocking(move || engine.redact(doc, page, areas)).await
}

/// Takes back the latest text edit, or with `redo` makes it again.
#[tauri::command]
pub async fn undo_text(
    state: State<'_, AppState>,
    doc: DocId,
    redo: bool,
) -> CmdResult<Option<TextUndone>> {
    let engine = state.engine.clone();
    blocking(move || {
        if redo {
            engine.redo_text(doc)
        } else {
            engine.undo_text(doc)
        }
    })
    .await
}

/// The font families on this computer that text can be set in.
#[tauri::command]
pub async fn font_families() -> CmdResult<Vec<String>> {
    blocking(|| Ok(pdf_core::Engine::font_families())).await
}

/// Rotates, deletes, reorders or inserts pages. Nothing is written until the document is saved.
#[tauri::command]
pub async fn edit_pages(
    state: State<'_, AppState>,
    doc: DocId,
    edit: PageEdit,
) -> CmdResult<DocInfo> {
    let engine = state.engine.clone();
    blocking(move || engine.edit_pages(doc, edit)).await
}

/// Writes the chosen pages to a new PDF.
#[tauri::command]
pub async fn extract_pages(
    state: State<'_, AppState>,
    doc: DocId,
    pages: Vec<u32>,
    path: String,
) -> CmdResult<()> {
    let engine = state.engine.clone();
    blocking(move || engine.extract_pages(doc, pages, path)).await
}

#[derive(Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum SearchEvent {
    /// Matches found on one page.
    Hits { hits: Vec<SearchHit> },
    /// How far the search has got.
    #[serde(rename_all = "camelCase")]
    Progress { pages_done: u32 },
}

/// Searches the whole document starting at `start_page` and wrapping round, streaming
/// results as they are found. Resolves to `true` if it ran to the end, `false` if cancelled.
#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    doc: DocId,
    page_count: u32,
    start_page: u32,
    query: String,
    options: SearchOptions,
    ticket: u64,
    on_event: Channel<SearchEvent>,
) -> CmdResult<bool> {
    let engine = state.engine.clone();
    let token = register(&state, Some(ticket));
    let result = blocking(move || {
        for step in 0..page_count {
            if token.is_cancelled() {
                return Ok(false);
            }
            let page = (start_page + step) % page_count.max(1);
            match engine.search_page(doc, page, &query, options, token.clone()) {
                Ok(hits) if !hits.is_empty() => {
                    let _ = on_event.send(SearchEvent::Hits { hits });
                }
                Ok(_) => {}
                Err(Error::Cancelled) => return Ok(false),
                Err(e) => return Err(e),
            }
            if step % 16 == 15 || step + 1 == page_count {
                let _ = on_event.send(SearchEvent::Progress {
                    pages_done: step + 1,
                });
            }
        }
        Ok(true)
    })
    .await;
    release(&state, Some(ticket));
    result
}
