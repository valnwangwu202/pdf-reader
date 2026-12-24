//! Converts PDFs to Word files, for looking at the result.
//! Run: cargo run -p pdf-core --example to_word -- <pdfium dir> <out dir> <file.pdf>...
use std::path::PathBuf;

use pdf_core::{convert, CancelToken, Engine};

fn main() {
    let mut args = std::env::args().skip(1);
    let pdfium = PathBuf::from(args.next().expect("pdfium dir"));
    let out = PathBuf::from(args.next().expect("output dir"));
    // PDF_WORD_LAYOUT=flowing or exact picks the layout; otherwise the app's own choice.
    let layout = match std::env::var("PDF_WORD_LAYOUT").as_deref() {
        Ok("flowing") => convert::WordLayout::Flowing,
        Ok("exact") => convert::WordLayout::Exact,
        _ => convert::WordLayout::Auto,
    };
    std::fs::create_dir_all(&out).unwrap();
    let engine = Engine::start(&pdfium).expect("PDFium should load");
    for file in args {
        let path = PathBuf::from(&file);
        let started = std::time::Instant::now();
        match engine.open(&path, None) {
            Ok(info) => {
                let target = out.join(path.file_stem().unwrap()).with_extension("docx");
                let title = info.title.clone().unwrap_or_default();
                // A scan has its words read off the pages first, as the app does.
                if engine.looks_scanned(info.id).unwrap_or(false) {
                    let read = pdf_core::ocr::run(&engine, info.id, info.page_count, &CancelToken::new(), |_| {});
                    println!("{file}: scanned, {read:?}");
                }
                let result = convert::export_docx(
                    &engine,
                    info.id,
                    info.page_count,
                    &title,
                    &target,
                    layout,
                    &CancelToken::new(),
                    |_| {},
                );
                println!(
                    "{file}: {:?}, {} pages, {} ms",
                    result.map(|()| "ok"),
                    info.page_count,
                    started.elapsed().as_millis()
                );
                let _ = engine.close(info.id);
            }
            Err(e) => println!("{file}: not opened ({e})"),
        }
    }
}
