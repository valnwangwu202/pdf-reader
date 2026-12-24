//! Changing, deleting and adding the page's own words against real PDFium.

use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-textedit-tests-{}", std::process::id()));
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

fn edit(rect: Rect, text: &str) -> TextEdit {
    TextEdit { rect, text: text.to_owned(), font: None, size: None, color: None, bold: None, italic: None }
}

fn page_words(doc: DocId) -> String {
    engine().page_text(doc, 0).unwrap().text.clone()
}

#[test]
fn lines_are_listed_with_their_font_and_size() {
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "list"), None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    assert!(lines.len() > 10, "{} lines", lines.len());
    let words = page_words(info.id);
    for line in &lines {
        // Bullet marks come from a symbol font and are not offered for typing over.
        assert_eq!(line.editable, line.font != "OpenSymbol", "{:?}", line.text);
        assert!(line.size > 5.0 && line.size < 40.0, "{:?} at size {}", line.text, line.size);
        assert!(!line.font.is_empty() && !line.font.contains('+'), "font name {:?}", line.font);
        assert!(line.rect.w > 0.0 && line.rect.h > 0.0);
        assert!(line.baseline > line.rect.y && line.baseline <= line.rect.y + line.rect.h + 0.5, "baseline of {:?}", line.text);
        let first_word = line.text.split_whitespace().next().unwrap();
        assert!(!line.editable || words.contains(first_word), "{first_word:?} is on the page");
    }
    assert!(lines.iter().any(|l| l.bold), "the headings are bold");
    assert!(lines.iter().any(|l| !l.bold));
    e.close(info.id).unwrap();
}

#[test]
fn changing_words_keeps_the_place_and_the_documents_own_font() {
    let e = engine();
    let path = copy_of("embedded-fonts.pdf", "change");
    let info = e.open(&path, None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    // A body line: plain weight, a good length, starting at the left margin.
    let line = lines.iter().find(|l| !l.bold && !l.italic && l.rect.x < 100.0 && l.text.split_whitespace().count() >= 6).unwrap().clone();
    // Rearranging the line's own words uses only letters its font is known to have.
    let mut words: Vec<&str> = line.text.split_whitespace().collect();
    words.reverse();
    let new_text = words[..words.len() - 2].join(" ");

    let result = e.edit_text(info.id, 0, edit(line.rect, &new_text)).unwrap();
    assert_eq!(result.substituted, None, "the document's own font has these letters");
    assert_eq!(result.lines.len(), lines.len());
    let changed = result.lines.iter().find(|l| l.text == new_text).expect("the new words are on the page");
    assert!((changed.rect.x - line.rect.x).abs() < 0.6 && (changed.baseline - line.baseline).abs() < 0.3, "it starts where the old line did");
    assert_eq!((changed.size, &changed.font, changed.bold), (line.size, &line.font, line.bold));
    assert!(!page_words(info.id).contains(&line.text));
    assert!(page_words(info.id).contains(&new_text));

    // The old box no longer names a line.
    assert!(e.edit_text(info.id, 0, edit(line.rect, "again")).is_err());

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(page_words(again.id).contains(&new_text), "the change is in the saved file");
    assert!(!page_words(again.id).contains(&line.text));
    assert_eq!(e.text_lines(again.id, 0).unwrap().len(), lines.len());
    e.close(again.id).unwrap();
}

#[test]
fn letters_the_documents_font_lacks_bring_in_a_matching_font() {
    let e = engine();
    let path = copy_of("embedded-fonts.pdf", "newletters");
    let info = e.open(&path, None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let line = lines.iter().find(|l| !l.bold && l.text.split_whitespace().count() >= 6).unwrap().clone();
    // No document uses all of these.
    let new_text = "Quiz: ¿Jäger & Zoë? {x} ~ 100% [OK]";

    let result = e.edit_text(info.id, 0, edit(line.rect, new_text)).unwrap();
    let family = result.substituted.expect("another font had to be used");
    assert!(Engine::font_families().contains(&family), "{family} is installed");
    let changed = result.lines.iter().find(|l| l.text == new_text).expect("every character reads back as typed");
    assert!((changed.size - line.size).abs() < 0.11, "{} vs {}", changed.size, line.size);
    assert!((changed.baseline - line.baseline).abs() < 0.3);
    // Editing it again works, now with the new font in the file.
    let second = e.edit_text(info.id, 0, edit(changed.rect, "Second thoughts (really)")).unwrap();
    assert!(second.lines.iter().any(|l| l.text == "Second thoughts (really)"));

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(page_words(again.id).contains("Second thoughts (really)"));
    e.close(again.id).unwrap();
}

#[test]
fn an_empty_edit_deletes_the_line() {
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "delete"), None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let line = lines[3].clone();
    assert!(line.editable);
    let result = e.edit_text(info.id, 0, edit(line.rect, "  ")).unwrap();
    assert_eq!(result.lines.len(), lines.len() - 1);
    assert!(!result.lines.iter().any(|l| l.rect == line.rect));
    assert_eq!(e.text_lines(info.id, 0).unwrap(), result.lines);

    // Deleting the words of a bulleted line takes its bullet too.
    let bullet = result.lines.iter().position(|l| !l.editable).expect("the fixture has bullets");
    let words = result.lines[bullet + 1].clone();
    let after = e.edit_text(info.id, 0, edit(words.rect, "")).unwrap();
    assert_eq!(after.lines.len(), result.lines.len() - 2);
    e.close(info.id).unwrap();
}

#[test]
fn a_bold_word_keeps_its_look_and_the_rest_of_the_line_moves_along() {
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "bold"), None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let at = lines.iter().position(|l| l.text == "Important:").expect("the bold word is its own stretch");
    assert!(lines[at].bold && !lines[at + 1].bold);
    let (word, next) = (lines[at].clone(), lines[at + 1].clone());
    assert!((next.baseline - word.baseline).abs() < 0.1, "they share a line");
    let gap = next.rect.x - (word.rect.x + word.rect.w);

    let result = e.edit_text(info.id, 0, edit(word.rect, "Note:")).unwrap();
    let (new_word, new_next) = (&result.lines[at], &result.lines[at + 1]);
    assert_eq!((new_word.text.as_str(), new_word.bold), ("Note:", true));
    assert_eq!((new_next.text.as_str(), new_next.bold), (next.text.as_str(), false));
    assert!(new_word.rect.w < word.rect.w - 10.0, "the shorter word takes less room");
    let new_gap = new_next.rect.x - (new_word.rect.x + new_word.rect.w);
    assert!((new_gap - gap).abs() < 0.6, "the rest closed up: gap {gap} became {new_gap}");
    // The line below did not move.
    assert_eq!(result.lines[at + 4].rect, lines[at + 4].rect);
    e.close(info.id).unwrap();
}

#[test]
fn a_chosen_font_size_and_colour_are_applied() {
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "style"), None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let line = lines.iter().find(|l| !l.bold && l.text.split_whitespace().count() >= 6).unwrap().clone();
    let family = Engine::font_families().into_iter().find(|f| f.contains("Mono") || f.contains("Courier") || f == "Consolas").expect("a fixed-width font is installed");
    let request = TextEdit { font: Some(family.clone()), size: Some(line.size * 2.0), color: Some("#c00000".into()), bold: Some(true), italic: Some(true), ..edit(line.rect, "Big red words") };
    let result = e.edit_text(info.id, 0, request).unwrap();
    assert_eq!(result.substituted, None, "the font asked for was used");
    let changed = result.lines.iter().find(|l| l.text == "Big red words").unwrap();
    assert_eq!(changed.font, family, "the font is named as the computer lists it");
    assert!((changed.size - line.size * 2.0).abs() < 0.11, "size {} for twice {}", changed.size, line.size);
    assert_eq!(changed.color, "#c00000");
    assert!(changed.bold && changed.italic);
    // Taking bold and italic off again stands the letters back up.
    let plain = TextEdit { bold: Some(false), italic: Some(false), ..edit(changed.rect, "Big red words") };
    let result = e.edit_text(info.id, 0, plain).unwrap();
    let changed = result.lines.iter().find(|l| l.text == "Big red words").unwrap();
    assert!(!changed.bold && !changed.italic);
    e.close(info.id).unwrap();
}

#[test]
fn new_words_can_be_added_anywhere_on_the_page() {
    let e = engine();
    let path = copy_of("basic.pdf", "add");
    let info = e.open(&path, None).unwrap();
    let before = e.text_lines(info.id, 0).unwrap();
    let family = Engine::font_families().into_iter().next().expect("a font is installed");
    let new = NewText { x: 100.0, y: 500.0, text: "Added later".into(), font: family, size: 14.0, color: "#003399".into(), bold: false, italic: false };
    let result = e.add_text(info.id, 0, new.clone()).unwrap();
    assert_eq!(result.lines.len(), before.len() + 1);
    let added = result.lines.iter().find(|l| l.text == "Added later").unwrap();
    assert!((added.rect.x - 100.0).abs() < 2.0 && (added.baseline - 500.0).abs() < 0.3, "{:?}", added.rect);
    assert!((added.size - 14.0).abs() < 0.11);
    assert_eq!(added.color, "#003399");

    assert!(e.add_text(info.id, 0, NewText { text: "  ".into(), ..new.clone() }).is_err());
    assert!(e.add_text(info.id, 0, NewText { x: -5.0, ..new.clone() }).is_err());
    assert!(e.add_text(info.id, 0, NewText { size: 0.0, ..new }).is_err());

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(page_words(again.id).contains("Added later"));
    e.close(again.id).unwrap();
}

#[test]
fn spaces_and_hyphens_read_back_plainly_whatever_the_font() {
    // Many fonts (Arial and Times New Roman among them) draw the no-break space with the
    // space's shape and the soft hyphen with the hyphen's; the words must still read as typed.
    let e = engine();
    let info = e.open(&copy_of("basic.pdf", "plain"), None).unwrap();
    let mut y = 300.0;
    let (mut tried, mut named) = (0, 0);
    for family in Engine::font_families() {
        let text = format!("A well-known phrase {}", y as u32);
        let new = NewText { x: 60.0, y, text: text.clone(), font: family.clone(), size: 9.0, color: "#000000".into(), bold: false, italic: false };
        let result = e.add_text(info.id, 0, new).unwrap_or_else(|err| panic!("{family}: {err}"));
        let line = result.lines.iter().find(|l| l.text == text).unwrap_or_else(|| panic!("{family}: {:?}", result.lines.iter().map(|l| &l.text).collect::<Vec<_>>()));
        tried += 1;
        if result.substituted.is_none() {
            if line.font == family {
                named += 1;
            } else {
                eprintln!("{family} reads back named {:?}", line.font);
            }
        }
        y += 10.0;
        if y > 760.0 {
            break;
        }
    }
    assert!(tried > 0, "at least one font was tried");
    e.close(info.id).unwrap();

    // Bold and italic work for every font, including those that come in one cut only.
    let info = e.open(&copy_of("basic.pdf", "bolditalic"), None).unwrap();
    let mut y = 300.0;
    for family in Engine::font_families() {
        let text = format!("Heavy and leaning {}", y as u32);
        let new = NewText { x: 60.0, y, text: text.clone(), font: family.clone(), size: 9.0, color: "#000000".into(), bold: true, italic: true };
        let result = e.add_text(info.id, 0, new).unwrap_or_else(|err| panic!("{family}: {err}"));
        let line = result.lines.iter().find(|l| l.text == text).unwrap_or_else(|| panic!("{family}: {:?}", result.lines.iter().map(|l| &l.text).collect::<Vec<_>>()));
        assert!(line.bold, "{family} in bold");
        assert!(line.italic, "{family} in italic");
        assert!((line.size - 9.0).abs() < 0.11, "{family}: size {} for 9", line.size);
        y += 10.0;
        if y > 760.0 {
            break;
        }
    }
    assert!(named * 2 >= tried, "most fonts are named as the computer names them: {named} of {tried}");
    e.close(info.id).unwrap();
}

#[test]
fn text_on_a_turned_page_is_edited_in_place() {
    let e = engine();
    let info = e.open(&copy_of("rotated.pdf", "turned"), None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let Some(line) = lines.iter().find(|l| l.editable).cloned() else {
        // Text that runs sideways as shown is listed but not offered for editing.
        assert!(lines.iter().all(|l| !l.editable));
        return;
    };
    let result = e.edit_text(info.id, 0, edit(line.rect, "Turned")).unwrap();
    let changed = result.lines.iter().find(|l| l.text == "Turned").unwrap();
    assert!((changed.rect.x - line.rect.x).abs() < 1.0 && (changed.baseline - line.baseline).abs() < 0.5);
    e.close(info.id).unwrap();
}

#[test]
fn edits_can_be_taken_back_exactly_and_made_again() {
    let e = engine();
    let path = copy_of("embedded-fonts.pdf", "undo");
    let info = e.open(&path, None).unwrap();
    let start = e.text_lines(info.id, 0).unwrap();
    let start_words = page_words(info.id);
    assert_eq!(e.undo_text(info.id).unwrap(), None, "nothing to take back yet");

    // Three edits: a bold word swapped (the line moves along), words deleted, words added.
    let at = start.iter().position(|l| l.text == "Important:").unwrap();
    let one = e.edit_text(info.id, 0, edit(start[at].rect, "Please note (really):")).unwrap().lines;
    let two = e.edit_text(info.id, 0, edit(one[1].rect, "")).unwrap().lines;
    let family = Engine::font_families().into_iter().next().unwrap();
    let three = e.add_text(info.id, 0, NewText { x: 300.0, y: 60.0, text: "Stamped".into(), font: family, size: 12.0, color: "#000000".into(), bold: false, italic: false }).unwrap().lines;
    assert_eq!((one.len(), two.len(), three.len()), (start.len(), start.len() - 1, start.len()));

    // Back, one at a time, each step landing exactly on the earlier state.
    assert_eq!(e.undo_text(info.id).unwrap(), Some(TextUndone { page: 0, lines: two.clone() }));
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, one);
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, start, "the first words are back as they were, own font and all");
    assert_eq!(page_words(info.id), start_words);
    assert_eq!(e.undo_text(info.id).unwrap(), None);

    // And forward again.
    assert_eq!(e.redo_text(info.id).unwrap().unwrap().lines, one);
    assert_eq!(e.redo_text(info.id).unwrap().unwrap().lines, two);
    // A new edit after going back drops what could have been made again.
    let other = e.edit_text(info.id, 0, edit(two[0].rect, "Another title")).unwrap().lines;
    assert_eq!(e.redo_text(info.id).unwrap(), None);
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, two);
    assert_eq!(e.redo_text(info.id).unwrap().unwrap().lines, other);

    // Looking at many other pages in between does not lose the history.
    let long = e.open(&copy_of("long.pdf", "undo"), None).unwrap();
    for page in 0..40 {
        e.page_text(long.id, page).unwrap();
        e.page_text(info.id, page % info.page_count).unwrap();
    }
    e.close(long.id).unwrap();
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, two);

    // What is saved is what is on the page now; after saving there is nothing to take back.
    e.save(info.id, None).unwrap();
    assert_eq!(e.undo_text(info.id).unwrap(), None);
    assert_eq!(e.text_lines(info.id, 0).unwrap().len(), two.len());
    assert!(page_words(info.id).contains("Please note (really):"));
    e.close(info.id).unwrap();
}

#[test]
fn a_deletion_taken_back_can_be_made_again() {
    // The order the app's own test goes through: several edits, then delete, then add.
    let e = engine();
    let info = e.open(&copy_of("embedded-fonts.pdf", "redo"), None).unwrap();
    let start = e.text_lines(info.id, 0).unwrap();
    let target = start.iter().find(|l| l.text == "reasonable notice.").unwrap().clone();
    let deleted = e.edit_text(info.id, 0, edit(target.rect, "")).unwrap().lines;
    let family = Engine::font_families().into_iter().next().unwrap();
    let added = e.add_text(info.id, 0, NewText { x: 330.0, y: 62.0, text: "DRAFT copy".into(), font: family, size: 11.0, color: "#000000".into(), bold: false, italic: false }).unwrap().lines;
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, deleted);
    assert_eq!(e.undo_text(info.id).unwrap().unwrap().lines, start);
    assert_eq!(e.redo_text(info.id).unwrap().unwrap().lines, deleted);
    assert_eq!(e.redo_text(info.id).unwrap().unwrap().lines, added);
    e.close(info.id).unwrap();
}

#[test]
fn a_centred_line_stays_centred_and_a_right_hand_line_keeps_its_right_edge() {
    let e = engine();
    let path = copy_of("aligned.pdf", "aligned");
    let info = e.open(&path, None).unwrap();
    let lines = e.text_lines(info.id, 0).unwrap();
    let find = |lines: &[TextLine], words: &str| lines.iter().find(|l| l.text.trim() == words).unwrap_or_else(|| panic!("{words:?} is on the page")).clone();
    let middle = |l: &TextLine| l.rect.x + l.rect.w / 2.0;
    let right = |l: &TextLine| l.rect.x + l.rect.w;

    // The heading is centred: made shorter, it is still centred.
    let heading = find(&lines, "Notice of the Annual Meeting");
    let result = e.edit_text(info.id, 0, edit(heading.rect, "Annual Meeting")).unwrap();
    let now = find(&result.lines, "Annual Meeting");
    assert!(now.rect.w < heading.rect.w - 50.0);
    assert!((middle(&now) - middle(&heading)).abs() < 1.0, "centre moved from {} to {}", middle(&heading), middle(&now));

    // The address is set to the right: made longer, it grows to the left.
    let town = find(&result.lines, "Kinsale, County Cork");
    let result = e.edit_text(info.id, 0, edit(town.rect, "Kinsale, County Cork, Ireland")).unwrap();
    let now = find(&result.lines, "Kinsale, County Cork, Ireland");
    assert!((right(&now) - right(&town)).abs() < 1.0, "right edge moved from {} to {}", right(&town), right(&now));
    assert!(now.rect.x < town.rect.x - 20.0);

    // Body text keeps its left edge, also a first line set in from the margin,
    // which happens to end near where the others do.
    for words in ["served afterwards. Please bring this notice with you.", "Anyone who cannot come may send a note to the secretary before the day."] {
        let line = find(&result.lines, words);
        let result = e.edit_text(info.id, 0, edit(line.rect, "Please come.")).unwrap();
        let now = find(&result.lines, "Please come.");
        assert!((now.rect.x - line.rect.x).abs() < 0.6, "{words:?} moved its left edge");
        // Taken back, so the next line is judged against the page as it was.
        e.undo_text(info.id).unwrap();
    }

    // Undo puts the right-hand line back exactly.
    let undone = e.undo_text(info.id).unwrap();
    let back = undone.expect("there was an edit to take back").lines;
    let town_again = find(&back, "Kinsale, County Cork");
    assert!((town_again.rect.x - town.rect.x).abs() < 0.1);

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    let saved = e.text_lines(again.id, 0).unwrap();
    assert!((middle(&find(&saved, "Annual Meeting")) - middle(&heading)).abs() < 1.0, "still centred in the saved file");
    e.close(again.id).unwrap();
}

#[test]
fn words_typed_past_the_margin_wrap_onto_the_next_line() {
    let e = engine();
    let path = copy_of("aligned.pdf", "wrap");
    let info = e.open(&path, None).unwrap();
    let before = e.text_lines(info.id, 0).unwrap();
    let find = |lines: &[TextLine], start: &str| lines.iter().find(|l| l.text.trim().starts_with(start)).unwrap_or_else(|| panic!("a line starting {start:?}")).clone();
    let right = |l: &TextLine| l.rect.x + l.rect.w;
    let body = |lines: &[TextLine]| {
        let mut body: Vec<TextLine> = lines.iter().filter(|l| l.font.contains("Times")).cloned().collect();
        body.sort_by(|a, b| a.baseline.total_cmp(&b.baseline));
        body
    };
    let words = |lines: &[TextLine]| body(lines).iter().map(|l| l.text.trim().to_owned()).collect::<Vec<_>>().join(" ");
    // The paragraph is set ragged, so its measure is the page between its margins.
    let limit = info.pages[0].w - 72.0;
    assert!(body(&before).iter().all(|l| right(l) <= limit));

    // Six words added in the middle of the paragraph's second line.
    let second = find(&before, "accounts for the year");
    let longer = second.text.trim().replace("will be read", "will be read out loud by the honorary treasurer");
    let result = e.edit_text(info.id, 0, edit(second.rect, &longer)).unwrap();
    let after = body(&result.lines);
    assert_eq!(after.len(), 4, "no line was added: the next one had room");
    for line in &after {
        assert!(right(line) <= limit + 1.0, "{:?} ends at {} past {limit}", line.text, right(line));
    }
    // Every word is still there, in order, and the line below now starts with the overflow.
    assert_eq!(words(&result.lines), words(&before).replace("will be read", "will be read out loud by the honorary treasurer"));
    let third = &after[2];
    assert!(third.text.trim().ends_with("Please bring this notice with you."), "{:?}", third.text);
    assert!(!third.text.trim().starts_with("served afterwards"), "{:?}", third.text);
    assert!((third.rect.x - find(&before, "served afterwards").rect.x).abs() < 0.6);
    // The lines kept their places.
    for (old, new) in body(&before).iter().zip(&after) {
        assert!((old.baseline - new.baseline).abs() < 0.3 && (old.rect.x - new.rect.x).abs() < 0.6);
    }

    // One Undo takes the whole thing back.
    let undone = e.undo_text(info.id).unwrap().unwrap();
    assert_eq!(words(&undone.lines), words(&before));
    assert_eq!(body(&undone.lines).iter().map(|l| l.text.clone()).collect::<Vec<_>>(), body(&before).iter().map(|l| l.text.clone()).collect::<Vec<_>>());
    // And one Redo makes it again.
    let redone = e.redo_text(info.id).unwrap().unwrap();
    assert_eq!(words(&redone.lines), words(&result.lines));
    e.undo_text(info.id).unwrap();

    // The paragraph's last line has nothing below it to run into, so a new line is made.
    let last = find(&before, "Anyone who cannot come");
    let longer = format!("{} Notes sent later than that cannot be read out at the meeting.", last.text.trim());
    let result = e.edit_text(info.id, 0, edit(last.rect, &longer)).unwrap();
    let after = body(&result.lines);
    let below: Vec<&TextLine> = result.lines.iter().filter(|l| l.baseline > last.baseline + 5.0 && l.baseline < last.baseline + 25.0).collect();
    assert_eq!(below.len(), 1, "one new line under the paragraph: {:?}", after.iter().map(|l| &l.text).collect::<Vec<_>>());
    assert!((below[0].rect.x - last.rect.x).abs() < 1.0);
    let kept = find(&result.lines, "Anyone who cannot come");
    assert!(right(&kept) <= limit + 1.0);
    assert_eq!(format!("{} {}", kept.text.trim(), below[0].text.trim()), longer);

    e.save(info.id, None).unwrap();
    e.close(info.id).unwrap();
    let again = e.open(&path, None).unwrap();
    assert!(e.page_text(again.id, 0).unwrap().text.contains("at the meeting."));
    e.close(again.id).unwrap();
}
