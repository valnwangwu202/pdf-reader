//! Blacks out a band across the middle of the first pages of every PDF in a folder,
//! saves, reopens, and checks that no letter is left under the band and that every
//! other letter is still where it was. Prints what went wrong.
//!
//!   cargo run --release -p pdf-core --example redact_corpus -- <pdfium dir> <folder of PDFs>

use std::io::Write;
use std::path::PathBuf;

use pdf_core::*;

/// Letters with the middle of each one's box: (letter, x, y).
fn letters(engine: &Engine, doc: DocId, page: u32) -> Vec<(char, f32, f32)> {
    let Ok(text) = engine.page_text(doc, page) else { return Vec::new() };
    text.text.chars().zip(text.boxes.chunks(4)).filter(|(c, b)| !c.is_whitespace() && b[2] > 0.0 && b[3] > 0.0).map(|(c, b)| (c, b[0] + b[2] / 2.0, b[1] + b[3] / 2.0)).collect()
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(pdfium), Some(folder)) = (args.next(), args.next()) else {
        eprintln!("usage: redact_corpus <pdfium dir> <folder of PDFs>");
        std::process::exit(2);
    };
    let engine = Engine::start(&PathBuf::from(pdfium)).expect("PDFium should load");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf"))).collect();
    files.sort();
    let out = std::env::temp_dir().join("redact-corpus-out.pdf");
    let (mut done, mut refused, mut problems, mut pictures) = (0, 0, 0, 0);
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        print!("{name} ... ");
        std::io::stdout().flush().unwrap();
        let Ok(info) = engine.open(file, None) else {
            println!("not opened");
            continue;
        };
        let mut notes: Vec<String> = Vec::new();
        let mut bands: Vec<(u32, Rect, Vec<(char, f32, f32)>)> = Vec::new();
        for page in 0..info.page_count.min(2) {
            let size = &info.pages[page as usize];
            // A band over the middle of the page, a third of its width and a fifth of its height.
            let band = Rect { x: size.w * 0.3, y: size.h * 0.3, w: size.w * 0.35, h: size.h * 0.2 };
            let before = letters(&engine, info.id, page);
            match engine.redact(info.id, page, vec![band]) {
                Ok(done) if done.as_picture => {
                    pictures += 1;
                    // Nothing can be read under the band of a page that is now a picture; that is checked.
                    bands.push((page, band, Vec::new()));
                }
                Ok(_) => bands.push((page, band, before)),
                Err(e) => {
                    refused += 1;
                    notes.push(format!("page {}: refused ({e})", page + 1));
                }
            }
        }
        if !bands.is_empty() {
            match engine.save(info.id, Some(out.clone())) {
                Ok(saved) => {
                    for (page, band, before) in &bands {
                        let after = letters(&engine, saved.id, *page);
                        let under = |x: f32, y: f32, grow: f32| x >= band.x - grow && x <= band.x + band.w + grow && y >= band.y - grow && y <= band.y + band.h + grow;
                        let left = after.iter().filter(|(_, x, y)| under(*x, *y, -1.0)).count();
                        if left > 0 {
                            problems += 1;
                            notes.push(format!("page {}: {left} letters still under the band", page + 1));
                        }
                        // Letters well clear of the band must all still be there, where they were.
                        let clear: Vec<_> = before.iter().filter(|(_, x, y)| !under(*x, *y, 30.0)).collect();
                        let lost = clear.iter().filter(|(c, x, y)| !after.iter().any(|(ac, ax, ay)| ac == c && (ax - x).abs() < 1.5 && (ay - y).abs() < 1.5)).count();
                        if std::env::var_os("REDACT_DETAILS").is_some() {
                            println!("\nband {band:?}");
                            for (c, x, y) in before.iter().filter(|(_, x, y)| !under(*x, *y, 3.0)) {
                                if !after.iter().any(|(ac, ax, ay)| ac == c && (ax - x).abs() < 1.5 && (ay - y).abs() < 1.5) {
                                    let near: Vec<_> = after.iter().filter(|(_, ax, ay)| (ax - x).abs() < 12.0 && (ay - y).abs() < 4.0).collect();
                                    println!("  lost {c:?} at {x:.1}, {y:.1}; now near it: {near:?}");
                                }
                            }
                            for (c, x, y) in after.iter().filter(|(_, x, y)| under(*x, *y, -1.0)) {
                                println!("  under the band: {c:?} at {x:.1}, {y:.1}");
                            }
                        }
                        if lost > 0 {
                            problems += 1;
                            notes.push(format!("page {}: {lost} of {} letters away from the band changed", page + 1, clear.len()));
                        }
                        // Letters beside the band on the same lines keep their place too.
                        let near: Vec<_> = before.iter().filter(|(_, x, y)| under(*x, *y, 30.0) && !under(*x, *y, 3.0)).collect();
                        let moved = near.iter().filter(|(c, x, y)| !after.iter().any(|(ac, ax, ay)| ac == c && (ax - x).abs() < 1.5 && (ay - y).abs() < 1.5)).count();
                        if moved > 0 {
                            problems += 1;
                            notes.push(format!("page {}: {moved} of {} letters beside the band changed", page + 1, near.len()));
                        }
                        done += 1;
                    }
                    let _ = engine.close(saved.id);
                }
                Err(e) => {
                    problems += 1;
                    notes.push(format!("did not save ({e})"));
                    let _ = engine.close(info.id);
                }
            }
        } else {
            let _ = engine.close(info.id);
        }
        println!("{}", if notes.is_empty() { "ok".to_owned() } else { notes.join("; ") });
    }
    println!("\n{done} pages blacked out and checked ({pictures} of them by turning the page into a picture), {refused} refused, {problems} problems");
}
