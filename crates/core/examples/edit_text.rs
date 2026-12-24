//! Lists a page's lines, or changes one: edit_text <in.pdf> <page> [<line> <new text> <out.pdf> [font]]
use std::path::PathBuf;

use pdf_core::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::env::var_os("PDFIUM_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("vendor/pdfium/linux-x64/lib"));
    let engine = Engine::start(&dir).expect("PDFium");
    let info = engine.open(&PathBuf::from(&args[1]), None).expect("open");
    let page: u32 = args[2].parse().unwrap();
    let lines = engine.text_lines(info.id, page).unwrap();
    if args.len() < 6 {
        for (i, l) in lines.iter().enumerate() {
            println!("{i:3} {} {:5.1} {}{}{} {:?}", if l.editable { ' ' } else { 'x' }, l.size, l.font, if l.bold { " bold" } else { "" }, if l.italic { " italic" } else { "" }, l.text);
        }
        return;
    }
    let line = &lines[args[3].parse::<usize>().unwrap()];
    let edit = TextEdit { rect: line.rect, text: args[4].clone(), font: args.get(6).cloned(), size: None, color: None, bold: None, italic: None };
    let result = engine.edit_text(info.id, page, edit).expect("edit");
    println!("substituted: {:?}", result.substituted);
    engine.save(info.id, Some(PathBuf::from(&args[5]))).expect("save");
}
