//! End-to-end tests of the engine against real PDFium and the fixture PDFs.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures").join(name)
}

/// PDFium can only be loaded once per process, so every test shares one engine.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let dir = std::env::var_os("PDFIUM_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let (platform, sub) = if cfg!(windows) {
                    ("win-x64", "bin")
                } else if cfg!(target_os = "macos") {
                    ("mac-arm64", "lib")
                } else {
                    ("linux-x64", "lib")
                };
                root().join("vendor/pdfium").join(platform).join(sub)
            });
        Engine::start(&dir).expect("PDFium should load; run scripts/fetch-pdfium first")
    })
}

fn tile(doc: DocId, page: u32, scale: f32, x: i32, y: i32, w: u32, h: u32) -> Tile {
    engine()
        .render_tile(
            TileRequest {
                doc,
                page,
                scale,
                x,
                y,
                w,
                h,
            },
            Priority::Visible,
            CancelToken::new(),
        )
        .unwrap()
}

fn pixel(t: &Tile, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * t.w + x) * 4) as usize;
    [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2], t.rgba[i + 3]]
}

const A4: (f32, f32) = (595.2756, 841.8898);

#[test]
fn opens_a_document_and_reports_its_shape() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    assert_eq!(info.page_count, 3);
    assert_eq!(info.pages.len(), 3);
    assert!((info.pages[0].w - A4.0).abs() < 0.01 && (info.pages[0].h - A4.1).abs() < 0.01);
    assert_eq!(info.title.as_deref(), Some("Basic fixture"));
    assert_eq!(info.author.as_deref(), Some("Test Author"));
    assert!(info.has_outline && info.can_copy && info.can_print);
    engine().close(info.id).unwrap();
    assert_eq!(
        engine().page_text(info.id, 0).unwrap_err(),
        Error::UnknownDocument
    );
}

#[test]
fn reports_clear_errors_for_files_it_cannot_open() {
    assert!(matches!(
        engine().open(fixture("missing.pdf"), None),
        Err(Error::Io(_))
    ));
    assert_eq!(
        engine().open(fixture("broken.pdf"), None).unwrap_err(),
        Error::InvalidPdf
    );
}

#[test]
fn password_protected_files_need_the_right_password() {
    assert_eq!(
        engine().open(fixture("encrypted.pdf"), None).unwrap_err(),
        Error::PasswordRequired
    );
    assert_eq!(
        engine()
            .open(fixture("encrypted.pdf"), Some("wrong".into()))
            .unwrap_err(),
        Error::PasswordRequired
    );
    let info = engine()
        .open(fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    assert_eq!(info.page_count, 3);
    assert!(engine()
        .page_text(info.id, 0)
        .unwrap()
        .text
        .contains("Chapter One"));
    engine().close(info.id).unwrap();
}

#[test]
fn reads_the_outline_with_nesting_and_targets() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    let outline = engine().outline(info.id).unwrap();
    assert_eq!(outline.len(), 2);
    assert_eq!(
        (outline[0].title.as_str(), outline[0].page),
        ("Chapter One", Some(0))
    );
    assert_eq!(
        (outline[1].title.as_str(), outline[1].page),
        ("Chapter Two", Some(1))
    );
    assert_eq!(outline[1].children.len(), 1);
    let section = &outline[1].children[0];
    assert_eq!(
        (section.title.as_str(), section.page),
        ("Section 2.1", Some(1))
    );
    // The section bookmark was placed 300pt below the top of the page.
    let y = engine()
        .view_y(info.id, 1, section.y.expect("section has a position"))
        .unwrap();
    assert!((y - 300.0).abs() < 1.0, "view y was {y}");
    engine().close(info.id).unwrap();
}

#[test]
fn extracts_text_with_a_box_per_character() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    let text = engine().page_text(info.id, 0).unwrap();
    assert!(text.text.starts_with("Chapter One"));
    assert_eq!(text.boxes.len(), text.text.chars().count() * 4);
    // "Chapter One" is 24pt type with its baseline 100pt from the top, starting 72pt in.
    let (x, y, w, h) = (text.boxes[0], text.boxes[1], text.boxes[2], text.boxes[3]);
    assert!((x - 72.0).abs() < 2.0, "x {x}");
    assert!(
        y > 70.0 && y < 90.0 && y + h > 99.0 && y + h < 112.0,
        "y {y} h {h}"
    );
    assert!(w > 10.0 && w < 24.0, "w {w}");
    engine().close(info.id).unwrap();
}

#[test]
fn finds_links_to_pages_and_to_the_web() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    let links = engine().page_links(info.id, 0).unwrap();
    assert_eq!(links.len(), 2);
    let internal = links.iter().find(|l| l.page.is_some()).unwrap();
    assert_eq!(internal.page, Some(1));
    assert!((internal.rect.x - 72.0).abs() < 1.0 && (internal.rect.y - 188.0).abs() < 1.0);
    assert!((internal.rect.w - 118.0).abs() < 1.0 && (internal.rect.h - 16.0).abs() < 1.0);
    let web = links.iter().find(|l| l.uri.is_some()).unwrap();
    assert_eq!(web.uri.as_deref(), Some("https://example.com/"));
    assert!(engine().page_links(info.id, 2).unwrap().is_empty());
    engine().close(info.id).unwrap();
}

#[test]
fn searches_pages_including_phrases_that_wrap() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    let find = |page, query: &str, options| {
        engine()
            .search_page(info.id, page, query, options, CancelToken::new())
            .unwrap()
    };
    let plain = SearchOptions::default();

    let hits = find(0, "annual report", plain);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rects.len(), 2, "the phrase wraps over two lines");
    assert!(hits[0].rects[1].y > hits[0].rects[0].y);
    let (a, b) = hits[0].snippet_match;
    assert_eq!(&hits[0].snippet[a as usize..b as usize], "annual report");

    assert_eq!(find(0, "example", plain).len(), 2);
    assert_eq!(find(1, "EXAMPLE", plain).len(), 1);
    assert_eq!(find(2, "example", plain).len(), 0);
    assert_eq!(
        find(
            0,
            "Example",
            SearchOptions {
                match_case: true,
                whole_word: false
            }
        )
        .len(),
        1
    );
    assert_eq!(
        find(
            0,
            "case",
            SearchOptions {
                match_case: false,
                whole_word: true
            }
        )
        .len(),
        0
    );
    assert_eq!(
        find(
            0,
            "cases",
            SearchOptions {
                match_case: false,
                whole_word: true
            }
        )
        .len(),
        1
    );
    assert!(find(0, "   ", plain).is_empty());
    engine().close(info.id).unwrap();
}

#[test]
fn renders_pages_and_tiles_agree_with_a_full_render() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    // Page 3 has a red square in its top-left corner.
    let full = tile(info.id, 2, 1.0, 0, 0, 595, 842);
    assert_eq!(full.rgba.len(), 595 * 842 * 4);
    assert_eq!(pixel(&full, 10, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&full, 60, 60), [255, 0, 0, 255]);
    assert_eq!(pixel(&full, 300, 500), [255, 255, 255, 255]);

    // Four tiles at 2x must reproduce a single 2x render exactly.
    let (w, h) = (1190u32, 1684u32);
    let whole = tile(info.id, 0, 2.0, 0, 0, w, h);
    let (tw, th) = (w / 2, h / 2);
    for (tx, ty) in [(0, 0), (tw, 0), (0, th), (tw, th)] {
        let part = tile(info.id, 0, 2.0, tx as i32, ty as i32, tw, th);
        let mut differing = 0usize;
        for row in 0..th {
            let a = ((row * tw) * 4) as usize;
            let b = (((ty + row) * w + tx) * 4) as usize;
            let len = (tw * 4) as usize;
            differing += part.rgba[a..a + len]
                .iter()
                .zip(&whole.rgba[b..b + len])
                .filter(|(p, q)| p != q)
                .count();
        }
        assert_eq!(
            differing, 0,
            "tile at {tx},{ty} differs from the full render in {differing} bytes"
        );
    }
    engine().close(info.id).unwrap();
}

#[test]
fn rejects_bad_render_requests() {
    let info = engine().open(fixture("basic.pdf"), None).unwrap();
    let ask = |req| engine().render_tile(req, Priority::Visible, CancelToken::new());
    let ok = TileRequest {
        doc: info.id,
        page: 0,
        scale: 1.0,
        x: 0,
        y: 0,
        w: 10,
        h: 10,
    };
    assert!(ask(ok).is_ok());
    assert!(matches!(
        ask(TileRequest { w: 0, ..ok }),
        Err(Error::BadRequest(_))
    ));
    assert!(matches!(
        ask(TileRequest {
            w: MAX_TILE_EDGE + 1,
            ..ok
        }),
        Err(Error::BadRequest(_))
    ));
    assert!(matches!(
        ask(TileRequest {
            scale: f32::NAN,
            ..ok
        }),
        Err(Error::BadRequest(_))
    ));
    assert_eq!(
        ask(TileRequest { page: 3, ..ok }).unwrap_err(),
        Error::PageOutOfRange(3)
    );

    let cancelled = CancelToken::new();
    cancelled.cancel();
    assert_eq!(
        engine()
            .render_tile(ok, Priority::Visible, cancelled)
            .unwrap_err(),
        Error::Cancelled
    );
    engine().close(info.id).unwrap();
}

/// On rotated pages with an offset crop box, text boxes and bookmark positions must
/// land on the pixels PDFium actually draws.
#[test]
fn geometry_matches_the_render_on_rotated_and_cropped_pages() {
    let info = engine().open(fixture("rotated.pdf"), None).unwrap();
    assert_eq!(info.page_count, 4);
    for page in 0..4u32 {
        let size = info.pages[page as usize];
        let expect = if page % 2 == 0 {
            (512.0, 712.0)
        } else {
            (712.0, 512.0)
        };
        assert_eq!((size.w, size.h), expect, "page {page}");

        let (w, h) = (size.w as u32, size.h as u32);
        let img = tile(info.id, page, 1.0, 0, 0, w, h);
        let dark = |x: f32, y: f32, bw: f32, bh: f32| {
            let mut n = 0;
            for py in y.floor().max(0.0) as u32..((y + bh).ceil() as u32).min(h) {
                for px in x.floor().max(0.0) as u32..((x + bw).ceil() as u32).min(w) {
                    let p = pixel(&img, px, py);
                    if p[0] < 100 && p[1] < 100 && p[2] < 100 {
                        n += 1;
                    }
                }
            }
            n
        };

        let text = engine().page_text(info.id, page).unwrap();
        assert!(
            text.text.starts_with("MARKER"),
            "page {page}: {:?}",
            text.text
        );
        let mut total_dark = 0;
        for i in 0..6 {
            let b = &text.boxes[i * 4..i * 4 + 4];
            assert!(
                b[0] >= 0.0 && b[1] >= 0.0 && b[0] + b[2] <= size.w && b[1] + b[3] <= size.h,
                "page {page}"
            );
            let inside = dark(b[0], b[1], b[2], b[3]);
            assert!(
                inside > 10,
                "page {page} char {i}: only {inside} dark pixels inside its box"
            );
            total_dark += inside;
        }
        // Nearly all the ink on the page is inside the six character boxes.
        let all_dark = dark(0.0, 0.0, size.w, size.h);
        assert!(
            total_dark as f32 > all_dark as f32 * 0.9,
            "page {page}: {total_dark} of {all_dark}"
        );

        // The blue square spans user-space y 100..150; its centre maps into the square.
        let vy = engine().view_y(info.id, page, 125.0).unwrap();
        if page % 2 == 0 {
            let row = vy.round() as u32;
            let blue = (0..w)
                .filter(|x| pixel(&img, *x, row) == [0, 0, 255, 255])
                .count();
            assert!(
                (45..=55).contains(&blue),
                "page {page}: {blue} blue pixels on row {row}"
            );
        }
    }
    engine().close(info.id).unwrap();
}

#[test]
fn handles_a_long_document_quickly() {
    let start = Instant::now();
    let info = engine().open(fixture("long.pdf"), None).unwrap();
    let opened = start.elapsed();
    assert_eq!(info.page_count, 500);

    let start = Instant::now();
    let first = tile(info.id, 0, 1.5, 0, 0, 893, 1024);
    let first_tile = start.elapsed();
    assert!(
        first.rgba.iter().any(|b| *b < 128),
        "the page should not be blank"
    );

    let start = Instant::now();
    let mut found = Vec::new();
    for page in 0..info.page_count {
        let hits = engine()
            .search_page(
                info.id,
                page,
                "needle is hidden",
                SearchOptions::default(),
                CancelToken::new(),
            )
            .unwrap();
        found.extend(hits);
    }
    let searched = start.elapsed();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].page, 320);

    let start = Instant::now();
    for page in 0..info.page_count {
        engine()
            .search_page(
                info.id,
                page,
                "lazy cat",
                SearchOptions::default(),
                CancelToken::new(),
            )
            .unwrap();
    }
    let searched_again = start.elapsed();

    eprintln!("open {opened:?}, first tile {first_tile:?}, search {searched:?}, repeat search {searched_again:?}");
    assert!(opened.as_millis() < 1000, "open took {opened:?}");
    assert!(
        first_tile.as_millis() < 1000,
        "first tile took {first_tile:?}"
    );
    engine().close(info.id).unwrap();
}
