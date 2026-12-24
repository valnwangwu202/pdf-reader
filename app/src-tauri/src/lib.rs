//! The desktop shell: a window, and commands that connect the interface to the engine.

mod commands;
mod startup;

use std::collections::HashMap;
use std::sync::Mutex;

use pdf_core::{CancelToken, Engine};
use tauri::{Emitter, Manager};

/// Shared state behind every command.
pub struct AppState {
    engine: Engine,
    /// Requests the interface may still cancel, by the ticket it chose.
    tickets: Mutex<HashMap<u64, CancelToken>>,
    /// Files passed on the command line, handed to the interface once it has loaded.
    pending_files: Mutex<Vec<String>>,
}

pub fn run() {
    tauri::Builder::default()
        // Opening a second PDF from Explorer hands the path to the window that is already open.
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let files = startup::pdf_paths(&args, Some(&cwd));
            // The window in use takes the file; with none in front, any window does.
            let windows = app.webview_windows();
            let front = windows
                .values()
                .find(|w| w.is_focused().unwrap_or(false))
                .or_else(|| windows.get("main"))
                .or_else(|| windows.values().next());
            if let Some(window) = front {
                let _ = window.unminimize();
                let _ = window.set_focus();
                if !files.is_empty() {
                    let _ = app.emit_to(window.label(), "open-files", files);
                }
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let library_dir = startup::find_pdfium(app.handle())?;
            let engine = Engine::start(&library_dir).map_err(|e| e.to_string())?;
            let args: Vec<String> = std::env::args().collect();
            app.manage(AppState {
                engine,
                tickets: Mutex::new(HashMap::new()),
                pending_files: Mutex::new(startup::pdf_paths(&args, None)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::take_pending_files,
            commands::new_window,
            commands::suggested_files,
            commands::note,
            commands::open_document,
            commands::close_document,
            commands::render_tile,
            commands::cancel,
            commands::page_text,
            commands::page_links,
            commands::outline,
            commands::view_y,
            commands::page_label,
            commands::search,
            commands::annotations,
            commands::add_annotation,
            commands::remove_annotation,
            commands::set_annotation_contents,
            commands::save_document,
            commands::edit_pages,
            commands::export_word,
            commands::form_fields,
            commands::looks_scanned,
            commands::read_scans,
            commands::text_lines,
            commands::edit_text,
            commands::add_text,
            commands::undo_text,
            commands::redact,
            commands::font_families,
            commands::set_form_field,
            commands::extract_pages,
        ])
        .run(tauri::generate_context!())
        .expect("the application failed to start");
}
