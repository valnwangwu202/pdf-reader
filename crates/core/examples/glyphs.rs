//! Prints the characters of a page as the Word conversion sees them.
//! Run: cargo run -p pdf-core --example glyphs -- <pdfium dir> <file.pdf> <page from 1> [word to find]
use std::path::PathBuf;

use pdf_core::Engine;

fn main() {
    let mut args = std::env::args().skip(1);
    let engine = Engine::start(&PathBuf::from(args.next().expect("pdfium dir"))).expect("PDFium should load");
    let info = engine.open(&PathBuf::from(args.next().expect("file")), None).expect("opens");
    let page: u32 = args.next().and_then(|p| p.parse().ok()).unwrap_or(1);
    let find = args.next();
    let content = engine.page_content(info.id, page - 1).expect("page");
    let text: String = content.glyphs.iter().map(|g| g.ch).collect();
    let from = find.and_then(|f| text.find(&f)).map_or(0, |at| text[..at].chars().count());
    for g in content.glyphs.iter().skip(from).take(60) {
        println!("{:?} U+{:04X} x {:.1} w {:.1} base {:.1} size {:.1} gen {} {}", g.ch, g.ch as u32, g.x, g.w, g.baseline, g.size, g.generated, g.font);
    }
}
