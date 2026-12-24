//! Times how long a PDF takes to open and to draw, to find out why a document is
//! slow or stays blurry. Prints one line per step.
//!
//!   cargo run --release -p pdf-core --example render_time -- <pdfium dir> <file.pdf> [page]

use std::path::PathBuf;
use std::time::Instant;

use pdf_core::*;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(pdfium), Some(file)) = (args.next(), args.next()) else {
        eprintln!("usage: render_time <pdfium dir> <file.pdf> [page]");
        std::process::exit(2);
    };
    let page: u32 = args.next().and_then(|p| p.to_string_lossy().parse().ok()).unwrap_or(1);
    let engine = Engine::start(&PathBuf::from(pdfium)).expect("PDFium should load");
    let file = PathBuf::from(file);
    println!("file size: {:.1} MB", std::fs::metadata(&file).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0));
    let t = Instant::now();
    let info = match engine.open(&file, None) {
        Ok(info) => info,
        Err(e) => {
            println!("open failed after {:?}: {e}", t.elapsed());
            return;
        }
    };
    println!("open: {:?}, {} pages, locked: {}", t.elapsed(), info.page_count, info.locked);
    let page = page.clamp(1, info.page_count) - 1;
    let size = &info.pages[page as usize];
    println!("page {}: {:.0} x {:.0} points", page + 1, size.w, size.h);
    let draw = |label: &str, scale: f32, x: i32, y: i32, w: u32, h: u32| {
        let t = Instant::now();
        let req = TileRequest { doc: info.id, page, scale, x, y, w, h };
        match engine.render_tile(req, Priority::Visible, CancelToken::new()) {
            Ok(tile) => {
                let ink = tile.rgba.chunks(4).filter(|p| p[0] < 250 || p[1] < 250 || p[2] < 250).count();
                println!("{label}: {:?} ({}x{}, {:.0}% not white)", t.elapsed(), tile.w, tile.h, 100.0 * ink as f64 / (tile.w * tile.h) as f64);
            }
            Err(e) => println!("{label}: FAILED after {:?}: {e}", t.elapsed()),
        }
    };
    let preview = 256.0 / size.w.max(size.h);
    draw("small preview", preview, 0, 0, (size.w * preview) as u32, (size.h * preview) as u32);
    // The tiles the screen asks for at about 120% on an ordinary and a sharp display.
    for scale in [1.6f32, 3.2] {
        for (i, (x, y)) in [(0, 0), (512, 0), (0, 512), (512, 512)].into_iter().enumerate() {
            draw(&format!("tile {} at scale {scale}", i + 1), scale, x, y, 512, 512);
        }
    }
    let t = Instant::now();
    match engine.page_text(info.id, page) {
        Ok(text) => println!("text: {:?}, {} letters", t.elapsed(), text.text.chars().count()),
        Err(e) => println!("text: FAILED after {:?}: {e}", t.elapsed()),
    }
    let t = Instant::now();
    let pages = info.page_count.min(20);
    for p in 0..pages {
        let s = &info.pages[p as usize];
        let k = 256.0 / s.w.max(s.h);
        let _ = engine.render_tile(TileRequest { doc: info.id, page: p, scale: k, x: 0, y: 0, w: (s.w * k) as u32, h: (s.h * k) as u32 }, Priority::Background, CancelToken::new());
    }
    println!("previews of the first {pages} pages: {:?}", t.elapsed());
}
