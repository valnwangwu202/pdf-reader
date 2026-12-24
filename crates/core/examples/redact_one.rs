//! Blacks out one area of one page and saves the result, saying what the page reads
//! as before, after, and once saved.
//!
//!   cargo run -p pdf-core --example redact_one -- <pdfium dir> <in.pdf> <page> <x> <y> <w> <h> <out.pdf>
//!
//! The page counts from 1; the area is in points from the page's top-left corner.

use std::path::PathBuf;

use pdf_core::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 8 {
        eprintln!("usage: redact_one <pdfium dir> <in.pdf> <page> <x> <y> <w> <h> <out.pdf>");
        std::process::exit(2);
    }
    let number = |at: usize| args[at].parse::<f32>().expect("a number");
    let engine = Engine::start(PathBuf::from(&args[0])).expect("PDFium should load");
    let info = engine.open(PathBuf::from(&args[1]), None).expect("the file should open");
    let page = number(2) as u32 - 1;
    let reads = |doc: DocId| engine.page_text(doc, page).map(|t| t.text.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let show = |label: &str, text: &str| println!("{label}: {} letters: {}", text.chars().count(), text.chars().take(160).collect::<String>());
    show("before", &reads(info.id));
    let area = Rect { x: number(3), y: number(4), w: number(5), h: number(6) };
    match engine.redact(info.id, page, vec![area]) {
        Ok(done) => println!("blacked out: {done:?}"),
        Err(e) => {
            println!("refused: {e}");
            return;
        }
    }
    show("after", &reads(info.id));
    let saved = engine.save(info.id, Some(PathBuf::from(&args[7]))).expect("the file should save");
    show("saved", &reads(saved.id));
}
