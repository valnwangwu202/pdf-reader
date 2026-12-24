//! Tries a text edit on every PDF in a folder: on each of the first pages, the first
//! editable stretch gets its own words back in reverse order. Prints what went wrong.
//!
//!   cargo run --release -p pdf-core --example edit_corpus -- <pdfium dir> <folder of PDFs>

use std::io::Write;
use std::path::PathBuf;

use pdf_core::*;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(pdfium), Some(folder)) = (args.next(), args.next()) else {
        eprintln!("usage: edit_corpus <pdfium dir> <folder of PDFs>");
        std::process::exit(2);
    };
    let engine = Engine::start(&PathBuf::from(pdfium)).expect("PDFium should load");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf"))).collect();
    files.sort();
    let out = std::env::temp_dir().join("edit-corpus-out.pdf");
    let (mut edited, mut own_font, mut nothing, mut problems) = (0, 0, 0, 0);
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        print!("{name} ... ");
        std::io::stdout().flush().unwrap();
        let Ok(info) = engine.open(file, None) else {
            println!("not opened");
            continue;
        };
        let mut did = 0;
        let mut notes: Vec<String> = Vec::new();
        for page in 0..info.page_count.min(3) {
            let Ok(lines) = engine.text_lines(info.id, page) else { continue };
            let Some(line) = lines.iter().find(|l| l.editable && l.text.split_whitespace().count() >= 2) else { continue };
            let mut words: Vec<&str> = line.text.split_whitespace().collect();
            words.reverse();
            let text = words.join(" ");
            let edit = TextEdit { rect: line.rect, text: text.clone(), font: None, size: None, color: None, bold: None, italic: None };
            match engine.edit_text(info.id, page, edit) {
                Ok(result) => {
                    did += 1;
                    if result.substituted.is_none() {
                        own_font += 1;
                    }
                    if !result.lines.iter().any(|l| l.text == text) {
                        notes.push(format!("page {}: {:?} did not read back", page + 1, text));
                    }
                    if result.lines.len() != lines.len() {
                        notes.push(format!("page {}: {} stretches became {}", page + 1, lines.len(), result.lines.len()));
                    }
                }
                Err(e) => notes.push(format!("page {}: {e}", page + 1)),
            }
        }
        if did > 0 {
            if let Err(e) = engine.save(info.id, Some(out.clone())) {
                notes.push(format!("save: {e}"));
            }
            edited += 1;
        } else if notes.is_empty() {
            nothing += 1;
        }
        let _ = engine.close(info.id);
        if notes.is_empty() {
            println!("ok ({did})");
        } else {
            problems += 1;
            println!("PROBLEM {}", notes.join("; "));
        }
    }
    println!("{} files: {edited} edited ({own_font} edits kept the file's own font), {nothing} with nothing to edit, {problems} with problems", files.len());
}
