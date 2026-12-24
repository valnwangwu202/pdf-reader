//! Lists the fonts a page uses, as the converter sees them.
use std::collections::BTreeMap;
use std::path::PathBuf;
fn main() {
    let mut args = std::env::args().skip(1);
    let engine = pdf_core::Engine::start(&PathBuf::from(args.next().unwrap())).unwrap();
    let info = engine
        .open(PathBuf::from(args.next().unwrap()), None)
        .unwrap();
    let page: u32 = args.next().map_or(0, |p| p.parse().unwrap());
    let content = engine.page_content(info.id, page).unwrap();
    let mut seen: BTreeMap<(String, bool, bool, i32), usize> = BTreeMap::new();
    for g in &content.glyphs {
        *seen
            .entry((g.font.clone(), g.bold, g.italic, (g.size * 10.0) as i32))
            .or_default() += 1;
    }
    for ((font, bold, italic, size), n) in seen {
        println!(
            "{n:6}  {font:40} bold={bold} italic={italic} size={}",
            size as f32 / 10.0
        );
    }
    println!("{} pictures", content.images.len());
}
