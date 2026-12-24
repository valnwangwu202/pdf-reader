//! Blacking out parts of a page for good, against real PDFium. The point of every test
//! here is that what was blacked out is gone from the file, not merely covered.

use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-redact-tests-{}", std::process::id()));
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

fn words(doc: DocId, page: u32) -> String {
    engine().page_text(doc, page).unwrap().text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where a phrase is drawn on a page, in view space.
fn place_of(doc: DocId, page: u32, phrase: &str) -> Rect {
    let hits = engine().search_page(doc, page, phrase, SearchOptions::default(), CancelToken::new()).unwrap();
    assert!(!hits.is_empty(), "{phrase:?} is on page {page}");
    hits[0].rects[0]
}

/// Where each character of the page is drawn: (character, left edge, top edge).
fn letters(doc: DocId, page: u32) -> Vec<(char, f32, f32)> {
    let text = engine().page_text(doc, page).unwrap();
    text.text.chars().zip(text.boxes.chunks(4)).filter(|(c, _)| !c.is_whitespace()).map(|(c, b)| (c, b[0], b[1])).collect()
}

/// The share of an area that is drawn pure black.
fn black_share(doc: DocId, page: u32, area: &Rect) -> f32 {
    let tile = engine()
        .render_tile(
            TileRequest { doc, page, scale: 2.0, x: (area.x * 2.0) as i32, y: (area.y * 2.0) as i32, w: (area.w * 2.0) as u32, h: (area.h * 2.0) as u32 },
            Priority::Interactive,
            CancelToken::new(),
        )
        .unwrap();
    let black = tile.rgba.chunks(4).filter(|p| p[0] < 8 && p[1] < 8 && p[2] < 8).count();
    black as f32 / (tile.w * tile.h) as f32
}

/// Every stream in a saved file, unpacked, plus the file as it is: all the places
/// page text could be written.
fn everything_in(path: &PathBuf) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let find = |from: usize, what: &[u8]| bytes[from..].windows(what.len()).position(|w| w == what).map(|i| i + from);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find(at, b"stream") {
        let mut body = start + 6;
        while body < bytes.len() && (bytes[body] == b'\r' || bytes[body] == b'\n') {
            body += 1;
        }
        let Some(end) = find(body, b"endstream") else { break };
        let mut unpacked = Vec::new();
        if flate2::read::ZlibDecoder::new(&bytes[body..end]).read_to_end(&mut unpacked).is_ok() || !unpacked.is_empty() {
            out.push(unpacked);
        }
        at = end + 9;
    }
    out.push(bytes);
    out
}

/// Whether a word is written anywhere in there, plainly or in the two-digit codes
/// PDFium writes page text in.
fn holds(haystacks: &[Vec<u8>], needle: &str) -> bool {
    let coded: String = needle.bytes().map(|b| format!("{b:02X}")).collect();
    [needle.as_bytes(), coded.as_bytes()].iter().any(|n| haystacks.iter().any(|h| h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))))
}

#[test]
fn blacked_out_words_are_gone_from_the_saved_file() {
    let e = engine();
    let path = copy_of("basic.pdf", "words");
    let info = e.open(&path, None).unwrap();
    let area = place_of(info.id, 0, "annual");
    let before = letters(info.id, 0);

    let done = e.redact(info.id, 0, vec![area]).unwrap();
    assert_eq!(done.characters, 6);
    assert!(!words(info.id, 0).contains("annual"), "{}", words(info.id, 0));
    assert!(words(info.id, 0).contains("report covers Example topics"), "{}", words(info.id, 0));
    assert!(black_share(info.id, 0, &area) > 0.9, "the area is drawn black");
    // Searching finds nothing where the word was.
    assert!(e.search_page(info.id, 0, "annual", SearchOptions::default(), CancelToken::new()).unwrap().is_empty());

    // Every other letter stands exactly where it stood.
    let after = letters(info.id, 0);
    assert_eq!(after.len(), before.len() - 6);
    for (c, x, y) in &after {
        assert!(before.iter().any(|(bc, bx, by)| bc == c && (bx - x).abs() < 0.6 && (by - y).abs() < 0.6), "{c:?} moved to {x}, {y}");
    }

    let saved = e.save(info.id, None).unwrap();
    assert!(!words(saved.id, 0).contains("annual"));
    let file = everything_in(&path);
    assert!(!holds(&file, "annual"), "the word is nowhere in the saved file");
    assert!(holds(&file, "report"), "the words beside it are still there");
}

#[test]
fn part_of_a_line_goes_and_the_rest_keeps_its_place() {
    let e = engine();
    let path = copy_of("embedded-fonts.pdf", "part");
    let info = e.open(&path, None).unwrap();
    let area = place_of(info.id, 0, "3 March 2026");
    let before = letters(info.id, 0);
    let fonts_before: Vec<String> = e.text_lines(info.id, 0).unwrap().into_iter().map(|l| l.font).collect();

    let done = e.redact(info.id, 0, vec![area]).unwrap();
    assert_eq!(done.characters, 10);
    let now = words(info.id, 0);
    assert!(!now.contains("3 March") && !now.contains("2026 between"), "{now}");
    assert!(now.contains("Made on") && now.contains("between the parties named below"), "{now}");

    let after = letters(info.id, 0);
    assert_eq!(after.len(), before.len() - 10);
    for (c, x, y) in &after {
        assert!(before.iter().any(|(bc, bx, by)| bc == c && (bx - x).abs() < 0.8 && (by - y).abs() < 0.8), "{c:?} moved to {x}, {y}");
    }
    // The words that stay are still in the file's own fonts.
    for line in e.text_lines(info.id, 0).unwrap() {
        assert!(fonts_before.contains(&line.font), "{:?} is now in {}", line.text, line.font);
    }

    let saved = e.save(info.id, None).unwrap();
    let now = words(saved.id, 0);
    assert!(!now.contains("3 March") && now.contains("Made on between the parties named below"), "{now}");
    assert!(black_share(saved.id, 0, &area) > 0.9);
    // The other pages are untouched.
    assert!(words(saved.id, 1).len() > 100);
}

#[test]
fn several_areas_and_whole_lines_go_at_once() {
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "several"), None).unwrap();
    let first = place_of(info.id, 0, "Tenancy Agreement");
    let second = place_of(info.id, 0, "landlord");
    e.redact(info.id, 0, vec![first, second]).unwrap();
    let now = words(info.id, 0);
    assert!(now.starts_with("Made on 3 March") && now.contains("is made between the and the tenant for the letting"), "{now}");
    assert!(now.contains("and the tenant for the letting"), "{now}");
    assert!(black_share(info.id, 0, &first) > 0.9, "{}", black_share(info.id, 0, &first));
    assert!(black_share(info.id, 0, &second) > 0.9, "{} {second:?}", black_share(info.id, 0, &second));
}

#[test]
fn text_edits_made_before_cannot_be_brought_back() {
    let e = engine();
    let path = copy_of("embedded-fonts.pdf", "history");
    let info = e.open(&path, None).unwrap();
    // The line is changed first, which keeps its old words for Undo...
    let line = e.text_lines(info.id, 0).unwrap().into_iter().find(|l| l.text.starts_with("Made on")).unwrap();
    e.edit_text(info.id, 0, TextEdit { rect: line.rect, text: "Made between the parties".into(), font: None, size: None, color: None, bold: None, italic: None }).unwrap();
    // ...then blacked out, after which there is nothing to undo back to.
    let area = place_of(info.id, 0, "Made between the parties");
    e.redact(info.id, 0, vec![area]).unwrap();
    assert!(e.undo_text(info.id).unwrap().is_none());
    let saved = e.save(info.id, None).unwrap();
    let now = words(saved.id, 0);
    assert!(now.starts_with("Tenancy Agreement 1. The parties"), "{now}");
}

#[test]
fn a_scanned_page_is_painted_over_in_the_picture_itself() {
    let e = engine();
    let path = copy_of("scan.pdf", "scan");
    let info = e.open(&path, None).unwrap();
    let area = Rect { x: 60.0, y: 60.0, w: 300.0, h: 60.0 };
    assert!(black_share(info.id, 0, &area) < 0.5, "there is something to read there first");
    // Each of the two pages is one photograph (stored the way cameras store them).
    let photographs = |file: &PathBuf| std::fs::read(file).unwrap().windows(9).filter(|w| w == b"DCTDecode").count();
    assert_eq!(photographs(&path), 2);
    let done = e.redact(info.id, 0, vec![area]).unwrap();
    assert_eq!(done.pictures, 1);
    assert!(!done.as_picture);

    let saved = e.save(info.id, None).unwrap();
    // The scan itself, taken out of the saved file, is black there: lifting the box
    // off the top would show nothing. The fixture's scan is 1700 by 2200 dots.
    let (w, h) = (1700usize, 2200usize);
    // The first page's photograph is no longer in the file at all; its place is taken
    // by the copy with the area painted out.
    assert_eq!(photographs(&path), 1);
    let streams = everything_in(&path);
    let scan = streams.iter().find(|s| s.len() == w * h || s.len() == w * h * 3).expect("the scan is stored unpacked to plain dots");
    let each = scan.len() / (w * h);
    let dots = w as f32 / 612.0;
    let (x0, x1) = (((area.x + 1.0) * dots) as usize, ((area.x + area.w - 1.0) * dots) as usize);
    let mut light = 0;
    for y in ((area.y + 1.0) * dots) as usize..((area.y + area.h - 1.0) * dots) as usize {
        light += scan[(y * w + x0) * each..(y * w + x1) * each].iter().filter(|p| **p != 0).count();
    }
    assert_eq!(light, 0, "no dot of the scan is left under the area");
    assert!(scan.iter().filter(|p| **p > 200).count() > scan.len() / 2, "the rest of the scan is untouched");
    let saved_doc = saved.id;
    // And the rest of the scan is still there.
    let below = Rect { x: 60.0, y: 200.0, w: 400.0, h: 200.0 };
    assert!(black_share(saved_doc, 0, &below) < 0.5);
}

#[test]
fn nothing_marked_is_refused() {
    let e = engine();
    let info = e.open(&copy_of("basic.pdf", "empty"), None).unwrap();
    assert!(e.redact(info.id, 0, vec![]).is_err());
    assert!(words(info.id, 0).contains("annual"));
}

/// Where each letter of the page starts, to a tenth of a point.
fn starts(doc: DocId, page: u32) -> Vec<(char, i32, i32)> {
    letters(doc, page).into_iter().map(|(c, x, y)| (c, (x * 10.0).round() as i32, (y * 10.0).round() as i32)).collect()
}

#[test]
fn lines_with_spread_letters_keep_their_spacing() {
    let e = engine();
    let path = copy_of("spaced.pdf", "spacing");
    let info = e.open(&path, None).unwrap();
    let before = starts(info.id, 0);
    // One word goes from the last line; the lines above use extra room after their
    // letters and spaces, which a page loses when it is written out again unless
    // it is put back.
    let area = place_of(info.id, 0, "4,310");
    let done = e.redact(info.id, 0, vec![area]).unwrap();
    assert!(!done.as_picture, "the page keeps its text");
    assert_eq!(done.characters, 5);

    let saved = e.save(info.id, None).unwrap();
    let now = words(saved.id, 0);
    assert!(!now.contains("4,310") && now.contains("a balance of in the account"), "{now}");
    let after = starts(saved.id, 0);
    assert_eq!(after.len(), before.len() - 5);
    for letter in &after {
        assert!(before.iter().any(|b| b.0 == letter.0 && (b.1 - letter.1).abs() <= 3 && (b.2 - letter.2).abs() <= 3), "{letter:?} is not where it was");
    }
    // The spread lines really are spread: their settings are in the saved file.
    let file = everything_in(&path);
    assert!(file.iter().any(|part| part.windows(3).any(|w| w == b" Tc")) && file.iter().any(|part| part.windows(3).any(|w| w == b" Tw")));
}

#[test]
fn editing_a_line_leaves_spread_lines_as_they_were() {
    let e = engine();
    let path = copy_of("spaced.pdf", "edit-spacing");
    let info = e.open(&path, None).unwrap();
    let before = starts(info.id, 0);
    let first = e.text_lines(info.id, 0).unwrap().into_iter().find(|l| l.text.starts_with("Minutes")).unwrap();
    e.edit_text(info.id, 0, TextEdit { rect: first.rect, text: "Minutes".into(), font: None, size: None, color: None, bold: None, italic: None }).unwrap();
    let saved = e.save(info.id, None).unwrap();
    let after = starts(saved.id, 0);
    // Everything below the first line is exactly where it was.
    let below = |all: &[(char, i32, i32)]| all.iter().filter(|l| l.2 > 1100).copied().collect::<Vec<_>>();
    assert_eq!(below(&after).len(), below(&before).len());
    for (a, b) in below(&after).iter().zip(&below(&before)) {
        assert!(a.0 == b.0 && (a.1 - b.1).abs() <= 3 && (a.2 - b.2).abs() <= 3, "{a:?} was {b:?}");
    }
    // And a second save, with nothing changed in between, keeps it so.
    let again = e.save(saved.id, None).unwrap();
    assert_eq!(starts(again.id, 0), after);
}

#[test]
fn a_page_that_cannot_be_changed_piece_by_piece_becomes_a_picture() {
    let e = engine();
    let path = copy_of("spaced.pdf", "picture");
    let info = e.open(&path, None).unwrap();
    // The stamp is kept in the file as one block; an area over half of it cannot
    // take half of it out, so the whole page is drawn as a picture instead.
    let stamp = place_of(info.id, 0, "Received by the secretary");
    let area = Rect { x: stamp.x - 4.0, y: stamp.y - 4.0, w: stamp.w / 2.0, h: stamp.h + 8.0 };
    let outside = Rect { x: 72.0, y: 90.0, w: 300.0, h: 150.0 };
    let ink_before = black_share(info.id, 0, &outside);
    let done = e.redact(info.id, 0, vec![area]).unwrap();
    assert!(done.as_picture);
    assert_eq!(words(info.id, 0), "", "a picture has no words to select");
    assert!(black_share(info.id, 0, &area) > 0.9);

    let saved = e.save(info.id, None).unwrap();
    assert_eq!(words(saved.id, 0), "");
    assert!(e.search_page(saved.id, 0, "secretary", SearchOptions::default(), CancelToken::new()).unwrap().is_empty());
    // The page still looks the same away from the area.
    assert!((black_share(saved.id, 0, &outside) - ink_before).abs() < 0.01);
    assert!(black_share(saved.id, 0, &Rect { x: stamp.x + stamp.w * 0.6, y: stamp.y, w: stamp.w * 0.3, h: stamp.h }) > 0.05, "the uncovered half of the stamp is still drawn");
    // Neither the stamp's words nor the page's are anywhere in the file.
    let file = everything_in(&path);
    for gone in ["Received", "secretary", "treasurer", "Minutes"] {
        assert!(!holds(&file, gone), "{gone:?} is still in the saved file");
    }
}

#[test]
fn an_area_over_a_form_box_is_refused() {
    let e = engine();
    let info = e.open(&copy_of("form.pdf", "form"), None).unwrap();
    let field = e.form_fields(info.id, 0).unwrap().into_iter().next().expect("the form has fields");
    let before = words(info.id, 0);
    let refused = e.redact(info.id, 0, vec![field.rect]);
    assert!(refused.is_err(), "what is typed in the box would stay in the file");
    assert_eq!(words(info.id, 0), before);
}

#[test]
fn spacing_survives_pages_being_turned_before_saving() {
    let e = engine();
    let path = copy_of("spaced.pdf", "turned");
    let original = std::fs::read(&path).unwrap();
    let info = e.open(&path, None).unwrap();
    let before = starts(info.id, 0);
    let first = e.text_lines(info.id, 0).unwrap().into_iter().find(|l| l.text.starts_with("Minutes")).unwrap();
    e.edit_text(info.id, 0, TextEdit { rect: first.rect, text: "Minutes".into(), font: None, size: None, color: None, bold: None, italic: None }).unwrap();
    // Turning a page lets go of every page in memory; the spacing must not go with them.
    e.edit_pages(info.id, PageEdit::Rotate { pages: vec![0], turns: 1 }).unwrap();
    e.edit_pages(info.id, PageEdit::Rotate { pages: vec![0], turns: -1 }).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original, "nothing is written to the user's file until they save");
    let below = |all: &[(char, i32, i32)]| all.iter().filter(|l| l.2 > 1100).copied().collect::<Vec<_>>();
    let close = |a: &[(char, i32, i32)], b: &[(char, i32, i32)]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() <= 3 && (a.2 - b.2).abs() <= 3);
    assert!(close(&below(&starts(info.id, 0)), &below(&before)), "on screen, before saving");
    // A further change after the turn is kept just as well.
    let last = e.text_lines(info.id, 0).unwrap().into_iter().find(|l| l.text.starts_with("The treasurer")).unwrap();
    e.edit_text(info.id, 0, TextEdit { rect: last.rect, text: "The treasurer reported".into(), font: None, size: None, color: None, bold: None, italic: None }).unwrap();
    let saved = e.save(info.id, None).unwrap();
    let middle = |all: &[(char, i32, i32)]| all.iter().filter(|l| l.2 > 1100 && l.2 < 2200).copied().collect::<Vec<_>>();
    let (now, was) = (middle(&starts(saved.id, 0)), middle(&before));
    let moved: Vec<_> = now.iter().zip(&was).filter(|(a, b)| a != b).take(6).collect();
    assert!(close(&now, &was), "in the saved file: {} letters against {}, first differences {moved:?}", now.len(), was.len());
    assert!(words(saved.id, 0).starts_with("Minutes Every letter"), "{}", words(saved.id, 0));
}
