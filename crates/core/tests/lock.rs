//! Putting a password on a PDF, changing it and taking it off, against real PDFium.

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
    let dir = std::env::temp_dir().join(format!("pdf-reader-lock-tests-{}", std::process::id()));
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

fn texts(doc: DocId, count: u32) -> Vec<String> {
    (0..count).map(|p| engine().page_text(doc, p).unwrap().text.clone()).collect()
}

fn holds(path: &std::path::Path, word: &str) -> bool {
    let bytes = std::fs::read(path).unwrap();
    bytes.windows(word.len()).any(|w| w == word.as_bytes())
}

#[test]
fn a_password_can_be_put_on_a_file() {
    let path = copy_of("basic.pdf", "lock");
    let info = engine().open(&path, None).unwrap();
    assert!(!info.locked);
    let before = texts(info.id, info.page_count);
    assert!(holds(&path, "Chapter One"), "bookmarks are readable in the plain file");

    let saved = engine().save_secured(info.id, None, Security::Set("open sesame".into())).unwrap();
    assert!(saved.locked);
    assert_eq!(saved.id, info.id);
    // The document carries on in the same tab, readable as before.
    assert_eq!(texts(info.id, saved.page_count), before);
    engine().close(info.id).unwrap();

    // On disk nothing is readable any more, and the file wants its password.
    assert!(!holds(&path, "Chapter One"));
    assert_eq!(engine().open(&path, None).unwrap_err(), Error::PasswordRequired);
    assert_eq!(engine().open(&path, Some("wrong".into())).unwrap_err(), Error::PasswordRequired);
    let again = engine().open(&path, Some("open sesame".into())).unwrap();
    assert!(again.locked);
    assert_eq!(texts(again.id, again.page_count), before);
    assert_eq!(again.title, info.title);
    assert!(again.has_outline);
    assert!(again.can_copy && again.can_print);

    // A plain Save afterwards keeps the password.
    let kept = engine().save(again.id, None).unwrap();
    assert!(kept.locked);
    engine().close(again.id).unwrap();
    assert_eq!(engine().open(&path, None).unwrap_err(), Error::PasswordRequired);
}

#[test]
fn a_password_can_be_taken_off_or_changed() {
    let path = copy_of("encrypted.pdf", "unlock");
    let info = engine().open(&path, Some("secret".into())).unwrap();
    assert!(info.locked);
    let before = texts(info.id, info.page_count);

    // Changed: the old password no longer opens it, the new one does.
    let changed = engine().save_secured(info.id, None, Security::Set("n\u{e9}w pass".into())).unwrap();
    assert!(changed.locked);
    engine().close(info.id).unwrap();
    assert_eq!(engine().open(&path, Some("secret".into())).unwrap_err(), Error::PasswordRequired);
    let reopened = engine().open(&path, Some("n\u{e9}w pass".into())).unwrap();
    assert_eq!(texts(reopened.id, reopened.page_count), before);

    // Taken off: it opens with no password at all.
    let open = engine().save_secured(reopened.id, None, Security::Remove).unwrap();
    assert!(!open.locked);
    assert_eq!(texts(reopened.id, open.page_count), before);
    engine().close(reopened.id).unwrap();
    let plain = engine().open(&path, None).unwrap();
    assert!(!plain.locked);
    assert_eq!(texts(plain.id, plain.page_count), before);
    engine().close(plain.id).unwrap();
}

#[test]
fn changes_made_before_are_saved_under_the_password() {
    let path = copy_of("spaced.pdf", "lock-edit");
    let copy = path.with_file_name("lock-edit-copy.pdf");
    let info = engine().open(&path, None).unwrap();
    // Black out part of a line, which also makes the page carry letter spacing to restore.
    let done = engine().redact(info.id, 0, vec![Rect { x: 72.0, y: 90.0, w: 80.0, h: 60.0 }]).unwrap();
    let after = texts(info.id, info.page_count);
    assert!(done.characters > 0 || done.as_picture);

    // Saved under a new name: the original stays as it was, without a password.
    let saved = engine().save_secured(info.id, Some(copy.clone()), Security::Set("pw".into())).unwrap();
    assert!(saved.locked);
    assert_eq!(saved.path, copy.display().to_string());
    engine().close(info.id).unwrap();
    assert!(!engine().open(&path, None).unwrap().locked);
    let again = engine().open(&copy, Some("pw".into())).unwrap();
    assert_eq!(texts(again.id, again.page_count), after);
    engine().close(again.id).unwrap();
}

#[test]
fn an_empty_or_endless_password_is_refused() {
    let path = copy_of("basic.pdf", "lock-bad");
    let original = std::fs::read(&path).unwrap();
    let info = engine().open(&path, None).unwrap();
    assert!(matches!(engine().save_secured(info.id, None, Security::Set(String::new())), Err(Error::BadRequest(_))));
    assert!(matches!(engine().save_secured(info.id, None, Security::Set("x".repeat(200))), Err(Error::BadRequest(_))));
    assert_eq!(std::fs::read(&path).unwrap(), original, "the file was not touched");
    engine().close(info.id).unwrap();
}

#[test]
fn a_file_that_cannot_be_written_says_why_and_keeps_the_document_open() {
    // The folder the file came from is taken away, as happens with files opened
    // straight from a download or a mail attachment.
    let dir = std::env::temp_dir().join(format!("pdf-reader-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("gone.pdf");
    std::fs::copy(fixture("basic.pdf"), &path).unwrap();
    let info = engine().open(&path, None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    match engine().save(info.id, None) {
        Err(Error::CannotSave(why)) => assert!(why.contains("no longer there") && why.contains("Save as"), "{why}"),
        other => panic!("expected a plain reason, got {other:?}"),
    }
    // Nothing is lost: the document can still be saved somewhere else.
    let copy = copy_of("basic.pdf", "rescued");
    let saved = engine().save(info.id, Some(copy.clone())).unwrap();
    assert_eq!(saved.page_count, info.page_count);
    engine().close(info.id).unwrap();

    // A read-only file is named as such.
    let locked = copy_of("basic.pdf", "readonly");
    let mut perms = std::fs::metadata(&locked).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&locked, perms).unwrap();
    let info = engine().open(&locked, None).unwrap();
    if cfg!(windows) {
        match engine().save(info.id, None) {
            Err(Error::CannotSave(why)) => assert!(why.contains("read-only"), "{why}"),
            other => panic!("expected a plain reason, got {other:?}"),
        }
    }
    engine().close(info.id).unwrap();
}
