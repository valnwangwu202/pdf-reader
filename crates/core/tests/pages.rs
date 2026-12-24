//! Rotating, deleting, reordering, inserting and extracting pages against real PDFium.

use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures").join(name)
}

/// A private copy of a fixture, so tests that save never touch the originals.
fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-page-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let to = dir.join(format!("{tag}-{name}"));
    std::fs::copy(fixture(name), &to).unwrap();
    to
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

/// The words on every page, which tells the pages of a document apart.
fn texts(doc: DocId, count: u32) -> Vec<String> {
    (0..count)
        .map(|p| engine().page_text(doc, p).unwrap().text.clone())
        .collect()
}

#[test]
fn rotating_turns_the_page_and_survives_saving() {
    let path = copy_of("long.pdf", "rotate");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let before = info.pages[1];
    assert!(before.h > before.w, "the fixture page should be upright");

    let after = e
        .edit_pages(
            info.id,
            PageEdit::Rotate {
                pages: vec![1],
                turns: 1,
            },
        )
        .unwrap();
    assert_eq!(after.page_count, info.page_count);
    assert_eq!((after.pages[1].w, after.pages[1].h), (before.h, before.w));
    assert_eq!(
        after.pages[0], info.pages[0],
        "other pages stay as they were"
    );
    // The words are still found, now laid out for the turned page.
    let text = e.page_text(info.id, 1).unwrap();
    assert!(!text.text.trim().is_empty());

    let saved = e.save(info.id, None).unwrap();
    assert_eq!((saved.pages[1].w, saved.pages[1].h), (before.h, before.w));

    // Three more quarter turns bring it back; a negative turn works too.
    let back = e
        .edit_pages(
            info.id,
            PageEdit::Rotate {
                pages: vec![1],
                turns: -1,
            },
        )
        .unwrap();
    assert_eq!(back.pages[1], before);
    e.close(info.id).unwrap();
}

#[test]
fn deleting_removes_the_right_pages() {
    let path = copy_of("long.pdf", "delete");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    assert!(info.page_count >= 5);
    let before = texts(info.id, info.page_count);

    let after = e
        .edit_pages(info.id, PageEdit::Delete { pages: vec![3, 0] })
        .unwrap();
    assert_eq!(after.page_count, info.page_count - 2);
    let mut expected = before.clone();
    expected.remove(3);
    expected.remove(0);
    assert_eq!(texts(info.id, after.page_count), expected);

    let saved = e.save(info.id, None).unwrap();
    assert_eq!(saved.page_count, after.page_count);
    assert_eq!(texts(info.id, saved.page_count), expected);

    // The last page cannot be taken away, and nothing changes when asked.
    let all: Vec<u32> = (0..saved.page_count).collect();
    assert!(matches!(
        e.edit_pages(info.id, PageEdit::Delete { pages: all }),
        Err(Error::BadRequest(_))
    ));
    assert_eq!(texts(info.id, saved.page_count), expected);
    e.close(info.id).unwrap();
}

#[test]
fn moving_reorders_pages() {
    let path = copy_of("long.pdf", "move");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let n = info.page_count;
    let before = texts(info.id, n);

    // The first page goes to the end.
    let after = e
        .edit_pages(
            info.id,
            PageEdit::Move {
                pages: vec![0],
                to: n - 1,
            },
        )
        .unwrap();
    assert_eq!(after.page_count, n);
    let mut expected = before.clone();
    let first = expected.remove(0);
    expected.push(first);
    assert_eq!(texts(info.id, n), expected);

    // Two pages together, in the order given, to the front.
    e.edit_pages(
        info.id,
        PageEdit::Move {
            pages: vec![3, 1],
            to: 0,
        },
    )
    .unwrap();
    let (a, b) = (expected[3].clone(), expected[1].clone());
    expected.remove(3);
    expected.remove(1);
    expected.insert(0, b);
    expected.insert(0, a);
    assert_eq!(texts(info.id, n), expected);

    let saved = e.save(info.id, None).unwrap();
    assert_eq!(texts(info.id, saved.page_count), expected);
    e.close(info.id).unwrap();
}

#[test]
fn inserting_another_file_adds_its_pages() {
    let path = copy_of("basic.pdf", "insert");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let before = texts(info.id, info.page_count);
    let other = e.open(fixture("long.pdf"), None).unwrap();
    let added = texts(other.id, other.page_count);
    e.close(other.id).unwrap();

    let edit = PageEdit::Insert {
        path: fixture("long.pdf").display().to_string(),
        password: None,
        at: 1,
    };
    let after = e.edit_pages(info.id, edit).unwrap();
    assert_eq!(after.page_count, info.page_count + other.page_count);
    let mut expected = before.clone();
    for (i, t) in added.iter().enumerate() {
        expected.insert(1 + i, t.clone());
    }
    assert_eq!(texts(info.id, after.page_count), expected);
    assert_eq!(after.pages[1], other.pages[0]);

    let saved = e.save(info.id, None).unwrap();
    assert_eq!(texts(info.id, saved.page_count), expected);

    // A protected file needs its password; a wrong file is refused without harm.
    let locked = PageEdit::Insert {
        path: fixture("encrypted.pdf").display().to_string(),
        password: None,
        at: 0,
    };
    assert!(matches!(
        e.edit_pages(info.id, locked),
        Err(Error::PasswordRequired)
    ));
    let broken = PageEdit::Insert {
        path: fixture("broken.pdf").display().to_string(),
        password: None,
        at: 0,
    };
    assert!(e.edit_pages(info.id, broken).is_err());
    assert_eq!(texts(info.id, saved.page_count), expected);
    e.close(info.id).unwrap();
}

#[test]
fn extracting_writes_chosen_pages_to_a_new_file() {
    let e = engine();
    let info = e.open(fixture("long.pdf"), None).unwrap();
    let before = texts(info.id, info.page_count);
    let out = copy_of("basic.pdf", "extract-target");

    e.extract_pages(info.id, vec![2, 0], &out).unwrap();
    // The open document is untouched.
    assert_eq!(texts(info.id, info.page_count), before);

    let made = e.open(&out, None).unwrap();
    assert_eq!(made.page_count, 2);
    assert_eq!(
        texts(made.id, 2),
        vec![before[2].clone(), before[0].clone()]
    );
    e.close(made.id).unwrap();

    assert!(matches!(
        e.extract_pages(info.id, vec![], &out),
        Err(Error::BadRequest(_))
    ));
    assert!(matches!(
        e.extract_pages(info.id, vec![999], &out),
        Err(Error::PageOutOfRange(999))
    ));
    assert!(e
        .extract_pages(info.id, vec![0], fixture("long.pdf"))
        .is_err());
    e.close(info.id).unwrap();
}

#[test]
fn bad_page_requests_are_refused() {
    let e = engine();
    let info = e.open(fixture("long.pdf"), None).unwrap();
    let n = info.page_count;
    assert!(matches!(
        e.edit_pages(
            info.id,
            PageEdit::Rotate {
                pages: vec![n],
                turns: 1
            }
        ),
        Err(Error::PageOutOfRange(_))
    ));
    assert!(matches!(
        e.edit_pages(
            info.id,
            PageEdit::Rotate {
                pages: vec![],
                turns: 1
            }
        ),
        Err(Error::BadRequest(_))
    ));
    assert!(matches!(
        e.edit_pages(info.id, PageEdit::Delete { pages: vec![1, 1] }),
        Err(Error::BadRequest(_))
    ));
    assert!(matches!(
        e.edit_pages(
            info.id,
            PageEdit::Move {
                pages: vec![0, 1],
                to: n - 1
            }
        ),
        Err(Error::BadRequest(_))
    ));
    e.close(info.id).unwrap();
}

#[test]
fn annotations_follow_their_page() {
    let path = copy_of("long.pdf", "follow");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let draft = AnnotationDraft {
        kind: AnnotationKind::Rectangle,
        rect: Some(Rect {
            x: 50.0,
            y: 50.0,
            w: 80.0,
            h: 40.0,
        }),
        color: "#ff0000".into(),
        quads: Vec::new(),
        strokes: Vec::new(),
        fill: None,
        opacity: 1.0,
        width: 2.0,
        font_size: 12.0,
        contents: String::new(),
        author: "Tester".into(),
    };
    let made = e.add_annotation(info.id, 2, draft, None).unwrap();
    e.edit_pages(info.id, PageEdit::Delete { pages: vec![0] })
        .unwrap();
    assert!(e.annotations(info.id, 2).unwrap().is_empty());
    let moved = e.annotations(info.id, 1).unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].id, made.id);
    e.close(info.id).unwrap();
}
