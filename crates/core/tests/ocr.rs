//! Reading scanned pages against real PDFium and the computer's own text reader.

use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-ocr-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let to = dir.join(format!("{tag}-{name}"));
    std::fs::copy(root().join("tests/fixtures").join(name), &to).unwrap();
    to
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let dir = std::env::var_os("PDFIUM_DIR").map(PathBuf::from).unwrap_or_else(|| {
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

#[test]
fn only_pictures_of_text_are_offered_for_reading() {
    let e = engine();
    let scan = e.open(&copy_of("scan.pdf", "offer"), None).unwrap();
    assert!(e.looks_scanned(scan.id).unwrap());
    let (image, scale) = e.scan_picture(scan.id, 0).unwrap().expect("a scanned page");
    assert!((scale - 300.0 / 72.0).abs() < 0.01);
    assert_eq!(image.pixels.len(), (image.width * image.height) as usize);
    assert!((image.width as f32 - scan.pages[0].w * scale).abs() <= 1.0);
    let dark = image.pixels.iter().filter(|p| **p < 100).count();
    assert!(dark > 5000 && dark < image.pixels.len() / 4, "ink on paper: {dark} dark pixels");
    e.close(scan.id).unwrap();

    // A page with real text is left alone, pictures or not.
    let typed = e.open(&copy_of("embedded-fonts.pdf", "offer"), None).unwrap();
    assert!(!e.looks_scanned(typed.id).unwrap());
    for page in 0..typed.page_count {
        assert!(e.scan_picture(typed.id, page).unwrap().is_none());
    }
    e.close(typed.id).unwrap();
}

#[test]
fn hidden_words_can_be_found_where_they_are_put() {
    let e = engine();
    let path = copy_of("scan.pdf", "hidden");
    let info = e.open(&path, None).unwrap();
    let lines = vec![
        ocr::HiddenLine { baseline: 120.0, size: 20.0, words: vec![("Tenancy".into(), 90.0, 80.0), ("Agreement".into(), 178.0, 105.0)] },
        // Words whose boxes touch, as a reader sometimes gives them, still read apart.
        ocr::HiddenLine { baseline: 200.0, size: 14.0, words: vec![("on".into(), 90.0, 14.0), ("3".into(), 104.0, 7.0), ("March".into(), 111.0, 36.0)] },
        ocr::HiddenLine { baseline: 300.0, size: 11.0, words: vec![("naïve".into(), 90.0, 26.0), ("Ελληνικά".into(), 120.0, 40.0), ("".into(), 170.0, 10.0)] },
    ];
    let set = e.add_hidden_text(info.id, 0, lines).unwrap();
    assert!(set == 6 || set == 7, "the empty word is skipped; Greek needs a font that has it: {set}");
    let text = e.page_text(info.id, 0).unwrap().text.clone();
    assert!(text.contains("Tenancy Agreement") && text.contains("naïve") && text.contains("on 3 March"), "{text:?}");

    let hits = e.search_page(info.id, 0, "agreement", SearchOptions::default(), CancelToken::default()).unwrap();
    assert_eq!(hits.len(), 1);
    let r = hits[0].rects[0];
    assert!((r.x - 178.0).abs() < 1.5 && (r.w - 105.0).abs() < 3.0, "the word covers its place in the picture: {r:?}");
    assert!(r.y < 120.0 && r.y + r.h > 120.0, "and sits on its line: {r:?}");

    // Hidden words are for finding, not for changing.
    assert!(e.text_lines(info.id, 0).unwrap().iter().all(|l| !l.editable));
    // With text on it now, the page is not read a second time.
    assert!(e.scan_picture(info.id, 0).unwrap().is_none());

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(e.page_text(again.id, 0).unwrap().text.contains("Tenancy Agreement"));
    e.close(again.id).unwrap();
}

#[test]
fn a_scanned_document_becomes_searchable() {
    if let Some(why) = ocr::unavailable() {
        eprintln!("skipped: {why}");
        return;
    }
    let e = engine();
    let path = copy_of("scan.pdf", "read");
    let info = e.open(&path, None).unwrap();
    assert!(e.page_text(info.id, 0).unwrap().text.trim().is_empty(), "nothing to find before reading");

    let mut seen = Vec::new();
    let summary = ocr::run(e, info.id, info.page_count, &CancelToken::default(), |done| seen.push(done)).unwrap();
    assert_eq!(seen, (1..=info.page_count).collect::<Vec<_>>());
    assert_eq!(summary.pages_read, info.page_count);
    assert!(summary.words > 300, "{} words", summary.words);

    let text = e.page_text(info.id, 0).unwrap().text.clone();
    eprintln!("read from page 1: {}", text.chars().take(300).collect::<String>().replace('\n', " / "));
    for words in ["Tenancy", "landlord", "inspection"] {
        assert!(text.contains(words), "{words:?} was read");
    }
    // The words lie where the picture shows them: compare with the document the scan was made from.
    let original = e.open(&copy_of("embedded-fonts.pdf", "read"), None).unwrap();
    let find = |doc: DocId| e.search_page(doc, 0, "Obligations", SearchOptions::default(), CancelToken::default()).unwrap();
    let (was, is) = (find(original.id), find(info.id));
    assert_eq!((was.len(), is.len()), (1, 1));
    let (a, b) = (was[0].rects[0], is[0].rects[0]);
    assert!((a.x - b.x).abs() < 8.0 && (a.y + a.h / 2.0 - b.y - b.h / 2.0).abs() < 8.0 && (a.w - b.w).abs() < 10.0, "{a:?} against {b:?}");
    e.close(original.id).unwrap();

    // For a Word file the words are what counts; the picture of the page stays behind.
    let content = e.page_content(info.id, 0).unwrap();
    assert!(content.glyphs.len() > 500 && content.images.is_empty(), "{} letters, {} pictures", content.glyphs.len(), content.images.len());

    // A second run finds nothing left to do.
    let second = ocr::run(e, info.id, info.page_count, &CancelToken::default(), |_| ()).unwrap();
    assert_eq!(second, ocr::Summary::default());

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(e.page_text(again.id, 0).unwrap().text.contains("landlord"), "the words are in the saved file");
    e.close(again.id).unwrap();
}
