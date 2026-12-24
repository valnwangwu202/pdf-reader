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
) -> CmdResult<()> {
    let engine = state.engine.clone();
    blocking(move || {
        pdf_core::convert::export_docx(
            &engine,
            doc,
            page_count,
            &title,
            std::path::Path::new(&path),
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
