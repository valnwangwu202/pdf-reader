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
    let result = convert::export_docx(e, info.id, info.page_count, "", &target, &cancel, |n| {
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
