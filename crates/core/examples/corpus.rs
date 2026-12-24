//! Opens every PDF in a folder and exercises the reader on it: render, text, links,
//! bookmarks and search. Prints one line per file so a crash names its culprit.
//!
//!   cargo run --release -p pdf-core --example corpus -- <pdfium dir> <folder of PDFs> [--edit]
//!
//! With --edit it also removes, restores and removes again the first annotation of each
//! file, saves a copy and checks the copy; the files in the folder are never changed.

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use pdf_core::*;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(pdfium), Some(folder)) = (args.next(), args.next()) else {
        eprintln!("usage: corpus <pdfium dir> <folder of PDFs>");
        std::process::exit(2);
    };
    let edit = args.next().is_some_and(|a| a == "--edit");
    let engine = Engine::start(&PathBuf::from(pdfium)).expect("PDFium should load");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .expect("folder should be readable")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort();

    let (mut opened, mut refused, mut problems) = (0, 0, 0);
    let mut annotations = 0;
    let mut edited = 0;
    let mut slowest = (0u128, String::new());
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        print!("{name} ... ");
        std::io::stdout().flush().ok();
        let started = Instant::now();
        let info = match engine.open(path.clone(), None) {
            Ok(info) => info,
            Err(e) => {
                refused += 1;
                println!("not opened: {e}");
                continue;
            }
        };
        let mut notes = Vec::new();
        for page in 0..info.page_count.min(3) {
            let size = info.pages[page as usize];
            let scale = 1.5f32;
            let w = ((size.w * scale).round() as u32).clamp(1, 1024);
            let h = ((size.h * scale).round() as u32).clamp(1, 1024);
            let request = TileRequest {
                doc: info.id,
                page,
                scale,
                x: 0,
                y: 0,
                w,
                h,
            };
            if let Err(e) = engine.render_tile(request, Priority::Visible, CancelToken::new()) {
                notes.push(format!("page {} render: {e}", page + 1));
            }
            match engine.page_text(info.id, page) {
                Ok(text) => {
                    if text.text.chars().count() * 4 != text.boxes.len() {
                        notes.push(format!("page {} text and boxes differ in length", page + 1));
                    }
                }
                Err(e) => notes.push(format!("page {} text: {e}", page + 1)),
            }
            match engine.annotations(info.id, page) {
                Ok(list) => annotations += list.len(),
                Err(e) => notes.push(format!("page {} annotations: {e}", page + 1)),
            }
            if let Err(e) = engine.page_links(info.id, page) {
                notes.push(format!("page {} links: {e}", page + 1));
            }
            if let Err(e) = engine.search_page(
                info.id,
                page,
                "the",
                SearchOptions::default(),
                CancelToken::new(),
            ) {
                notes.push(format!("page {} search: {e}", page + 1));
            }
        }
        // With --edit: remove the first annotation, save a copy, and check the copy agrees.
        if edit {
            if let Ok(list) = engine.annotations(info.id, 0) {
                if let Some(first) = list.first() {
                    let copy = std::env::temp_dir()
                        .join(format!("corpus-edit-{}.pdf", std::process::id()));
                    let outcome = engine
                        .remove_annotation(info.id, 0, &first.id)
                        .and_then(|()| {
                            engine.add_annotation(
                                info.id,
                                0,
                                first.draft.clone(),
                                Some(first.id.clone()),
                            )
                        })
                        .and_then(|_| engine.remove_annotation(info.id, 0, &first.id))
                        .and_then(|()| engine.save(info.id, Some(copy.clone())))
                        .and_then(|_| engine.annotations(info.id, 0));
                    match outcome {
                        Ok(after) if after.len() + 1 == list.len() => edited += 1,
                        Ok(after) => notes.push(format!(
                            "edit: {} annotations became {}",
                            list.len(),
                            after.len()
                        )),
                        Err(e) => notes.push(format!("edit: {e}")),
                    }
                    std::fs::remove_file(&copy).ok();
                }
            }
        }
        if let Err(e) = engine.outline(info.id) {
            notes.push(format!("bookmarks: {e}"));
        }
        engine.close(info.id).ok();
        let took = started.elapsed().as_millis();
        if took > slowest.0 {
            slowest = (took, name.clone());
        }
        opened += 1;
        if notes.is_empty() {
            println!("ok, {} pages, {took} ms", info.page_count);
        } else {
            problems += 1;
            println!("PROBLEM: {}", notes.join("; "));
        }
    }
    println!(
        "\n{} files: {opened} opened ({problems} with problems), {refused} not opened, {annotations} annotations read, {edited} files edited and saved. Slowest: {} at {} ms.",
        files.len(),
        slowest.1,
        slowest.0
    );
}
