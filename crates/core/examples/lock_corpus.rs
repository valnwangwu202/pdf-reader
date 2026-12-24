//! Puts a password on every PDF in a folder, reopens each with it, and checks that
//! the first pages read and look exactly as before. Prints what went wrong.
//!
//!   cargo run --release -p pdf-core --example lock_corpus -- <pdfium dir> <folder of PDFs>

use std::io::Write;
use std::path::PathBuf;

use pdf_core::*;

/// The words and the picture of a page, at 72 dots per inch.
fn look(engine: &Engine, info: &DocInfo, page: u32) -> (String, Vec<u8>) {
    let text = engine.page_text(info.id, page).map(|t| t.text.clone()).unwrap_or_default();
    let size = &info.pages[page as usize];
    let req = TileRequest { doc: info.id, page, scale: 1.0, x: 0, y: 0, w: (size.w as u32).clamp(1, 2000), h: (size.h as u32).clamp(1, 2000) };
    let tile = engine.render_tile(req, Priority::Visible, CancelToken::new()).map(|t| t.rgba).unwrap_or_default();
    (text, tile)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(pdfium), Some(folder)) = (args.next(), args.next()) else {
        eprintln!("usage: lock_corpus <pdfium dir> <folder of PDFs>");
        std::process::exit(2);
    };
    let engine = Engine::start(&PathBuf::from(pdfium)).expect("PDFium should load");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf"))).collect();
    files.sort();
    let out = std::env::temp_dir().join("lock-corpus-out.pdf");
    let (mut done, mut refused, mut problems) = (0, 0, 0);
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        print!("{name} ... ");
        std::io::stdout().flush().unwrap();
        let Ok(info) = engine.open(file, None) else {
            println!("not opened");
            continue;
        };
        let pages = info.page_count.min(3);
        let before: Vec<_> = (0..pages).map(|p| look(&engine, &info, p)).collect();
        let saved = engine.save_secured(info.id, Some(out.clone()), Security::Set("corpus".into()));
        let _ = engine.close(info.id);
        match saved {
            Err(e) => {
                refused += 1;
                println!("refused ({e})");
            }
            Ok(_) => {
                let mut notes = Vec::new();
                if engine.open(&out, None).is_ok() {
                    notes.push("opens without the password".to_string());
                }
                match engine.open(&out, Some("corpus".into())) {
                    Err(e) => notes.push(format!("does not open with the password ({e})")),
                    Ok(again) => {
                        if again.page_count != info.page_count {
                            notes.push("page count differs".into());
                        }
                        for p in 0..pages.min(again.page_count) {
                            let now = look(&engine, &again, p);
                            if now.0 != before[p as usize].0 {
                                notes.push(format!("page {}: words differ", p + 1));
                            }
                            if now.1 != before[p as usize].1 {
                                let n = now.1.chunks(4).zip(before[p as usize].1.chunks(4)).filter(|(a, b)| a != b).count();
                                notes.push(format!("page {}: {n} dots differ", p + 1));
                            }
                        }
                        let _ = engine.close(again.id);
                    }
                }
                if notes.is_empty() {
                    done += 1;
                    println!("ok");
                } else {
                    problems += 1;
                    println!("PROBLEM: {}", notes.join("; "));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&out);
    println!("\n{done} protected and identical, {refused} refused, {problems} with problems");
}
