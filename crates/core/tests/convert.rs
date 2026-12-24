//! Converting real PDFs to Word files.

use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures").join(name)
}

fn out(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-convert-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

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

/// Converts a fixture and returns the main part of the Word file and the names of all its parts.
fn convert(name: &str) -> (String, Vec<String>) {
    let e = engine();
    let info = e.open(fixture(name), None).unwrap();
    let target = out(&format!("{name}.docx"));
    let mut seen = Vec::new();
    convert::export_docx(
        e,
        info.id,
        info.page_count,
        info.title.as_deref().unwrap_or(""),
        &target,
        convert::WordLayout::Flowing,
        &CancelToken::new(),
        |n| seen.push(n),
    )
    .unwrap();
    assert_eq!(
        seen,
        (1..=info.page_count).collect::<Vec<_>>(),
        "progress is reported page by page"
    );
    e.close(info.id).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
    let names = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    (xml, names)
}

#[test]
fn headings_text_and_page_breaks_come_across() {
    let (xml, names) = convert("basic.pdf");
    assert!(names.iter().any(|n| n == "word/styles.xml"));
    // The 24 point chapter titles are headings; the rest is ordinary text.
    assert!(xml.contains(r#"<w:pStyle w:val="Heading1"/>"#), "{xml}");
    assert!(xml.contains(">Chapter One</w:t>"));
    assert!(xml.contains(">report covers Example topics and example cases.</w:t>"));
    // Each of the three short pages starts on a new page.
    assert_eq!(xml.matches("<w:pageBreakBefore/>").count(), 2);
    // A4.
    assert!(
        xml.contains(r#"<w:pgSz w:w="11906" w:h="16838"/>"#),
        "{xml}"
    );
}

#[test]
fn a_long_document_converts_quickly_and_completely() {
    let started = std::time::Instant::now();
    let (xml, _) = convert("long.pdf");
    assert!(started.elapsed().as_secs() < 30);
    assert!(xml.contains("Page 1 line 1: the quick brown fox"));
    assert!(xml.contains("Page 500 line 45: the quick brown fox"));
    assert!(xml.contains("The needle is hidden here."));
}

#[test]
fn a_form_converts_its_printed_words() {
    let (xml, _) = convert("form.pdf");
    assert!(xml.contains(">Application form</w:t>"));
    assert!(xml.contains("Full name"));
}

#[test]
fn stopping_part_way_leaves_no_file() {
    let e = engine();
    let info = e.open(fixture("long.pdf"), None).unwrap();
    let target = out("stopped.docx");
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    let result = convert::export_docx(e, info.id, info.page_count, "", &target, convert::WordLayout::Flowing, &cancel, |n| {
        if n == 3 {
            stopper.cancel();
        }
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(!target.exists());
    e.close(info.id).unwrap();
}

#[test]
fn a_ruled_table_comes_across_as_a_table() {
    let (xml, _) = convert("embedded-fonts.pdf");
    assert_eq!(xml.matches("<w:tbl>").count(), 1);
    assert_eq!(xml.matches("<w:tr>").count(), 4, "a heading row and three months");
    assert_eq!(xml.matches("<w:tc>").count(), 12);
    let table = &xml[xml.find("<w:tbl>").unwrap()..xml.find("</w:tbl>").unwrap()];
    for words in ["Month", "Amount due", "Paid on", "January", "€1,200.00", "1 Feb"] {
        assert!(table.contains(words), "{words:?} is in the table");
    }
    // The table's words are in the table only, and the text round it is still there.
    assert_eq!(xml.matches("Amount due").count(), 1);
    assert!(!table.contains("Rent schedule") && xml.contains("Rent schedule"));
}

/// Converts a fixture page for page and returns the main part of the Word file and
/// the names of all its parts.
fn convert_exact(name: &str) -> (String, Vec<String>) {
    let e = engine();
    let info = e.open(fixture(name), None).unwrap();
    let before = e.page_content(info.id, 0).unwrap().glyphs;
    let target = out(&format!("{name}-exact.docx"));
    let mut seen = Vec::new();
    convert::export_docx(e, info.id, info.page_count, "", &target, convert::WordLayout::Exact, &CancelToken::new(), |n| seen.push(n)).unwrap();
    assert_eq!(seen, (1..=info.page_count).collect::<Vec<_>>(), "progress is reported page by page");
    // The pages were drawn without their words on a copy: the open document still has them.
    assert_eq!(e.page_content(info.id, 0).unwrap().glyphs, before);
    e.close(info.id).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
    let names = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    let mut xml = String::new();
    zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
    (xml, names)
}

#[test]
fn keeping_the_layout_sets_each_page_on_its_own_page() {
    let (xml, _) = convert_exact("basic.pdf");
    // Three pages, each its own section of A4, with the words in boxes.
    assert_eq!(xml.matches(r#"<w:pgSz w:w="11906" w:h="16838"/>"#).count(), 3, "{xml}");
    assert!(xml.contains(">Chapter One</w:t>"));
    assert!(xml.contains("<wps:txbx>"));
    assert!(!xml.contains("<w:pageBreakBefore/>"));
}

#[test]
fn keeping_the_layout_puts_what_is_not_text_behind_as_pictures() {
    // The form's boxes and lines are drawings; its printed words are text.
    let (xml, names) = convert_exact("form.pdf");
    assert!(xml.contains("Full name"));
    assert!(names.iter().any(|n| n == "word/media/image1.png"), "{names:?}");
    assert!(xml.contains(r#"behindDoc="1""#));
}

#[test]
fn keeping_the_layout_leaves_no_working_copy_behind() {
    let e = engine();
    let info = e.open(fixture("long.pdf"), None).unwrap();
    let target = out("stopped-exact.docx");
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    let result = convert::export_docx(e, info.id, info.page_count, "", &target, convert::WordLayout::Exact, &cancel, |n| {
        if n == 3 {
            stopper.cancel();
        }
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(!target.exists());
    e.close(info.id).unwrap();
    let working = std::env::temp_dir().join("pdf-reader-working");
    let mine = format!("{}-copy-", std::process::id());
    let left: Vec<_> = std::fs::read_dir(&working).map(|d| d.flatten().filter(|f| f.file_name().to_string_lossy().starts_with(&mine)).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn keeping_the_layout_brings_notes_drawings_and_typed_text_across() {
    let e = engine();
    // Unsaved annotations count too: the working copy is made from the document as it stands.
    let info = e.open(fixture("aligned.pdf"), None).unwrap();
    let draft = |kind, rect: Option<Rect>, contents: &str| AnnotationDraft {
        kind,
        quads: Vec::new(),
        strokes: Vec::new(),
        rect,
        color: "#ff0000".into(),
        fill: None,
        opacity: 1.0,
        width: 3.0,
        font_size: 14.0,
        contents: contents.into(),
        author: "Tester".into(),
    };
    e.add_annotation(info.id, 0, draft(AnnotationKind::Note, Some(Rect { x: 300.0, y: 500.0, w: 0.0, h: 0.0 }), "Look at this again"), None).unwrap();
    e.add_annotation(info.id, 0, draft(AnnotationKind::Text, Some(Rect { x: 320.0, y: 600.0, w: 0.0, h: 0.0 }), "Typed on top"), None).unwrap();
    e.add_annotation(info.id, 0, draft(AnnotationKind::Ellipse, Some(Rect { x: 400.0, y: 700.0, w: 80.0, h: 60.0 }), ""), None).unwrap();
    let plain = out("plain-exact.docx");
    let marked = out("marked-exact.docx");
    convert::export_docx(e, info.id, info.page_count, "", &marked, convert::WordLayout::Exact, &CancelToken::new(), |_| {}).unwrap();
    assert_eq!(e.annotations(info.id, 0).unwrap().len(), 3, "the open document keeps its annotations");
    e.close(info.id).unwrap();
    let info = e.open(fixture("aligned.pdf"), None).unwrap();
    convert::export_docx(e, info.id, info.page_count, "", &plain, convert::WordLayout::Exact, &CancelToken::new(), |_| {}).unwrap();
    e.close(info.id).unwrap();

    let read = |path: &std::path::Path, part: &str| {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut text = String::new();
        zip.by_name(part).map(|mut f| f.read_to_string(&mut text).unwrap()).ok().map(|_| text)
    };
    let pictures = |path: &std::path::Path| zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap().file_names().filter(|n| n.as_ref().is_ok_and(|n| n.starts_with("word/media/"))).count();
    // The note's words are a comment, by the person who wrote it.
    let comments = read(&marked, "word/comments.xml").expect("a comments part");
    assert!(comments.contains("Look at this again") && comments.contains(r#"w:author="Tester""#), "{comments}");
    assert!(read(&plain, "word/comments.xml").is_none());
    // Typed text is text again, in its colour; the note's icon and the ellipse are pictures.
    let xml = read(&marked, "word/document.xml").unwrap();
    assert!(xml.contains(">Typed on top</w:t>"), "{xml}");
    assert!(xml.contains(r#"<w:color w:val="FF0000"/>"#));
    assert!(xml.contains(r#"<w:commentReference w:id="0"/>"#));
    assert_eq!(pictures(&marked), pictures(&plain) + 2);
}
