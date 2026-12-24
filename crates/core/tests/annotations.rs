//! Adding, changing, removing and saving annotations against real PDFium.

use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A private copy of a fixture, so tests that save never touch the originals.
fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let to = dir.join(format!("{tag}-{name}"));
    std::fs::copy(root().join("tests/fixtures").join(name), &to).unwrap();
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

/// The colour of the page at a point given in points, drawn at 2 pixels per point.
fn color_at(doc: DocId, page: u32, x: f32, y: f32) -> [u8; 3] {
    let req = TileRequest {
        doc,
        page,
        scale: 2.0,
        x: (x * 2.0) as i32,
        y: (y * 2.0) as i32,
        w: 1,
        h: 1,
    };
    let t = engine()
        .render_tile(req, Priority::Visible, CancelToken::new())
        .unwrap();
    [t.rgba[0], t.rgba[1], t.rgba[2]]
}

/// The box around a run of text on a page.
fn box_of(doc: DocId, page: u32, needle: &str) -> Rect {
    let text = engine().page_text(doc, page).unwrap();
    let chars: Vec<char> = text.text.chars().collect();
    let want: Vec<char> = needle.chars().collect();
    let start = chars
        .windows(want.len())
        .position(|w| w == want.as_slice())
        .expect("text should be on the page");
    let (mut x1, mut y1, mut x2, mut y2) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for i in start..start + want.len() {
        let b = &text.boxes[i * 4..i * 4 + 4];
        x1 = x1.min(b[0]);
        y1 = y1.min(b[1]);
        x2 = x2.max(b[0] + b[2]);
        y2 = y2.max(b[1] + b[3]);
    }
    Rect {
        x: x1,
        y: y1,
        w: x2 - x1,
        h: y2 - y1,
    }
}

fn draft(kind: AnnotationKind, color: &str) -> AnnotationDraft {
    AnnotationDraft {
        kind,
        quads: Vec::new(),
        strokes: Vec::new(),
        rect: None,
        color: color.into(),
        fill: None,
        opacity: 1.0,
        width: 2.0,
        font_size: 12.0,
        contents: String::new(),
        author: "Tester".into(),
    }
}

fn close(a: [u8; 3], b: [u8; 3], tolerance: i32) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= tolerance)
}

const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn a_highlight_shows_behind_the_text_and_can_be_removed() {
    let doc = engine()
        .open(copy_of("basic.pdf", "highlight"), None)
        .unwrap()
        .id;
    assert!(engine().annotations(doc, 0).unwrap().is_empty());
    let word = box_of(doc, 0, "report");
    // A spot inside the box but above the lowercase letters, so it is plain paper.
    let (px, py) = (word.x + word.w / 2.0, word.y + 1.0);
    assert_eq!(color_at(doc, 0, px, py), WHITE);

    let mut d = draft(AnnotationKind::Highlight, "#ffeb3c");
    d.quads = vec![word];
    d.contents = "check this".into();
    let made = engine().add_annotation(doc, 0, d.clone(), None).unwrap();
    assert_eq!(made.draft.kind, AnnotationKind::Highlight);
    assert_eq!(made.draft.color, "#ffeb3c");
    assert_eq!(
        (made.draft.contents.as_str(), made.draft.author.as_str()),
        ("check this", "Tester")
    );
    assert!(made.modified.starts_with("D:20"), "{}", made.modified);
    assert_eq!(made.draft.quads.len(), 1);
    let q = made.draft.quads[0];
    assert!(
        (q.x - word.x).abs() < 0.01
            && (q.y - word.y).abs() < 0.01
            && (q.w - word.w).abs() < 0.01
            && (q.h - word.h).abs() < 0.01
    );
    assert_eq!(engine().annotations(doc, 0).unwrap(), vec![made.clone()]);

    assert!(
        close(color_at(doc, 0, px, py), [255, 235, 60], 3),
        "{:?}",
        color_at(doc, 0, px, py)
    );
    // The highlight sits behind the ink: somewhere in the word there are still dark pixels.
    let dark = (0..(word.w * 2.0) as i32)
        .filter(|i| {
            let c = color_at(doc, 0, word.x + *i as f32 / 2.0, word.y + word.h * 0.6);
            c[0] < 90 && c[1] < 90
        })
        .count();
    assert!(
        dark > 5,
        "text under the highlight should stay dark, found {dark} dark pixels"
    );
    // Just outside the box nothing changed.
    assert_eq!(color_at(doc, 0, word.x - 3.0, py), WHITE);

    engine().remove_annotation(doc, 0, &made.id).unwrap();
    assert!(engine().annotations(doc, 0).unwrap().is_empty());
    assert_eq!(color_at(doc, 0, px, py), WHITE);
    assert!(
        engine().remove_annotation(doc, 0, &made.id).is_err(),
        "removing twice is an error"
    );

    // Undo of a removal: it comes back under the same id.
    let again = engine()
        .add_annotation(doc, 0, d, Some(made.id.clone()))
        .unwrap();
    assert_eq!(again.id, made.id);
    engine().close(doc).unwrap();
}

#[test]
fn every_kind_draws_in_its_colour() {
    let doc = engine()
        .open(copy_of("basic.pdf", "kinds"), None)
        .unwrap()
        .id;
    let page = 2; // nearly empty page

    // Underline and strikeout draw a line low in / across the middle of the box.
    let line = Rect {
        x: 100.0,
        y: 300.0,
        w: 200.0,
        h: 14.0,
    };
    for (kind, color) in [
        (AnnotationKind::Underline, "#00aa00"),
        (AnnotationKind::Strikeout, "#cc0000"),
        (AnnotationKind::Squiggly, "#0000cc"),
    ] {
        let mut d = draft(kind, color);
        d.quads = vec![line];
        let made = engine().add_annotation(doc, page, d, None).unwrap();
        let coloured = (0..=28)
            .map(|i| color_at(doc, page, 200.0, line.y + i as f32 / 2.0))
            .filter(|c| *c != WHITE)
            .count();
        assert!(coloured >= 1, "{kind:?} drew nothing");
        engine().remove_annotation(doc, page, &made.id).unwrap();
    }

    // A freehand stroke: a horizontal line 4 points thick.
    let mut ink = draft(AnnotationKind::Ink, "#0055ff");
    ink.width = 4.0;
    ink.strokes = vec![vec![100.0, 400.0, 200.0, 400.0, 300.0, 400.0]];
    let ink = engine().add_annotation(doc, page, ink, None).unwrap();
    assert!(
        close(color_at(doc, page, 200.0, 400.0), [0, 85, 255], 3),
        "{:?}",
        color_at(doc, page, 200.0, 400.0)
    );
    assert_eq!(color_at(doc, page, 200.0, 410.0), WHITE);
    assert_eq!(ink.draft.strokes.len(), 1);
    assert_eq!(ink.draft.strokes[0].len(), 6);
    assert!(
        (ink.draft.strokes[0][2] - 200.0).abs() < 0.01
            && (ink.draft.strokes[0][3] - 400.0).abs() < 0.01
    );
    assert!((ink.draft.width - 4.0).abs() < 0.001);
    assert!(
        ink.bounds.x <= 98.0
            && ink.bounds.y <= 398.0
            && ink.bounds.x + ink.bounds.w >= 302.0
            && ink.bounds.y + ink.bounds.h >= 402.0
    );

    // A filled rectangle with a different border colour.
    let mut rect = draft(AnnotationKind::Rectangle, "#ff0000");
    rect.fill = Some("#00ff00".into());
    rect.width = 4.0;
    rect.rect = Some(Rect {
        x: 100.0,
        y: 450.0,
        w: 100.0,
        h: 60.0,
    });
    let rect = engine().add_annotation(doc, page, rect, None).unwrap();
    assert!(
        close(color_at(doc, page, 150.0, 480.0), [0, 255, 0], 3),
        "fill {:?}",
        color_at(doc, page, 150.0, 480.0)
    );
    assert!(
        close(color_at(doc, page, 101.0, 480.0), [255, 0, 0], 3),
        "border {:?}",
        color_at(doc, page, 101.0, 480.0)
    );
    assert_eq!(rect.draft.fill.as_deref(), Some("#00ff00"));

    // An outlined ellipse: hollow in the middle, coloured on its edge.
    let mut oval = draft(AnnotationKind::Ellipse, "#aa00aa");
    oval.width = 4.0;
    oval.rect = Some(Rect {
        x: 300.0,
        y: 450.0,
        w: 100.0,
        h: 60.0,
    });
    engine().add_annotation(doc, page, oval, None).unwrap();
    assert_eq!(color_at(doc, page, 350.0, 480.0), WHITE);
    assert!(
        close(color_at(doc, page, 302.0, 480.0), [170, 0, 170], 40),
        "{:?}",
        color_at(doc, page, 302.0, 480.0)
    );

    // A see-through shape lets the paper show.
    let mut faint = draft(AnnotationKind::Rectangle, "#000000");
    faint.fill = Some("#000000".into());
    faint.opacity = 0.5;
    faint.rect = Some(Rect {
        x: 100.0,
        y: 550.0,
        w: 50.0,
        h: 50.0,
    });
    let faint = engine().add_annotation(doc, page, faint, None).unwrap();
    let c = color_at(doc, page, 125.0, 575.0);
    assert!(close(c, [128, 128, 128], 6), "{c:?}");
    assert!((faint.draft.opacity - 0.5).abs() < 0.01);

    // A sticky note shows an icon where it was placed and carries its comment.
    let mut note = draft(AnnotationKind::Note, "#ffcc00");
    note.rect = Some(Rect {
        x: 400.0,
        y: 200.0,
        w: 0.0,
        h: 0.0,
    });
    note.contents = "Remember this.\nSecond line, with ünïcödé.".into();
    let note = engine().add_annotation(doc, page, note, None).unwrap();
    assert_eq!(
        note.draft.contents,
        "Remember this.\nSecond line, with ünïcödé."
    );
    assert!(
        (note.bounds.x - 400.0).abs() < 0.01
            && (note.bounds.y - 200.0).abs() < 0.01
            && (note.bounds.w - 20.0).abs() < 0.01
    );
    let icon = (0..40)
        .flat_map(|y| (0..40).map(move |x| (x, y)))
        .filter(|(x, y)| {
            color_at(doc, page, 400.0 + *x as f32 / 2.0, 200.0 + *y as f32 / 2.0) != WHITE
        })
        .count();
    assert!(
        icon > 50,
        "the note icon should be visible, {icon} pixels drawn"
    );

    // Changing a comment keeps everything else.
    let edited = engine()
        .set_annotation_contents(doc, page, &note.id, "Changed")
        .unwrap();
    assert_eq!(edited.draft.contents, "Changed");
    assert_eq!(
        (edited.id.as_str(), edited.bounds),
        (note.id.as_str(), note.bounds)
    );

    assert_eq!(engine().annotations(doc, page).unwrap().len(), 5);
    assert!(
        engine().annotations(doc, 0).unwrap().is_empty(),
        "other pages are untouched"
    );
    engine().close(doc).unwrap();
}

#[test]
fn bad_drafts_are_refused_and_change_nothing() {
    let doc = engine().open(copy_of("basic.pdf", "bad"), None).unwrap().id;
    let is_bad = |d: AnnotationDraft| {
        matches!(
            engine().add_annotation(doc, 0, d, None),
            Err(Error::BadRequest(_))
        )
    };

    assert!(
        is_bad(draft(AnnotationKind::Highlight, "#ffff00")),
        "no lines"
    );
    let mut d = draft(AnnotationKind::Highlight, "yellow");
    d.quads = vec![Rect {
        x: 1.0,
        y: 1.0,
        w: 5.0,
        h: 5.0,
    }];
    assert!(is_bad(d.clone()), "colour name");
    d.color = "#ffff00".into();
    d.quads[0].w = f32::NAN;
    assert!(is_bad(d), "not a number");
    let mut d = draft(AnnotationKind::Ink, "#000000");
    d.strokes = vec![vec![1.0, 2.0]];
    assert!(is_bad(d), "single point");
    assert!(
        is_bad(draft(AnnotationKind::Rectangle, "#000000")),
        "no box"
    );
    assert!(
        is_bad(draft(AnnotationKind::Note, "#000000")),
        "no position"
    );

    assert!(engine().annotations(doc, 0).unwrap().is_empty());
    assert_eq!(
        engine().annotations(doc, 99).unwrap_err(),
        Error::PageOutOfRange(99)
    );
    assert!(matches!(
        engine().set_annotation_contents(doc, 0, "nope", "x"),
        Err(Error::BadRequest(_))
    ));
    engine().close(doc).unwrap();
}

#[test]
fn annotations_land_in_the_right_place_on_rotated_pages() {
    let doc = engine()
        .open(copy_of("rotated.pdf", "rotated"), None)
        .unwrap()
        .id;
    for page in 0..4 {
        let marker = box_of(doc, page, "MARKER");
        let mut d = draft(AnnotationKind::Highlight, "#ffeb3c");
        d.quads = vec![marker];
        let made = engine().add_annotation(doc, page, d, None).unwrap();
        let q = made.draft.quads[0];
        assert!(
            (q.x - marker.x).abs() < 0.01
                && (q.y - marker.y).abs() < 0.01
                && (q.w - marker.w).abs() < 0.01,
            "page {page}"
        );
        // Yellow somewhere inside the box (a corner clear of the letters), white outside it.
        let inside = color_at(doc, page, marker.x + 0.75, marker.y + 0.75);
        assert!(close(inside, [255, 235, 60], 3), "page {page}: {inside:?}");
        assert_eq!(
            color_at(doc, page, marker.x - 3.0, marker.y - 3.0),
            WHITE,
            "page {page}"
        );

        let mut ink = draft(AnnotationKind::Ink, "#ff0000");
        ink.width = 4.0;
        ink.strokes = vec![vec![20.0, 30.0, 60.0, 30.0]];
        engine().add_annotation(doc, page, ink, None).unwrap();
        assert!(
            close(color_at(doc, page, 40.0, 30.0), [255, 0, 0], 3),
            "page {page}"
        );
    }
    engine().close(doc).unwrap();
}

#[test]
fn saving_keeps_annotations_and_the_document_stays_usable() {
    let path = copy_of("basic.pdf", "save");
    let before = std::fs::metadata(&path).unwrap().len();
    let info = engine().open(&path, None).unwrap();
    let doc = info.id;
    let word = box_of(doc, 0, "report");
    let mut d = draft(AnnotationKind::Highlight, "#ffeb3c");
    d.quads = vec![word];
    d.contents = "saved comment".into();
    let highlight = engine().add_annotation(doc, 0, d, None).unwrap();
    let mut ink = draft(AnnotationKind::Ink, "#0055ff");
    ink.strokes = vec![
        vec![100.0, 400.0, 300.0, 400.0],
        vec![100.0, 420.0, 300.0, 430.0],
    ];
    let ink = engine().add_annotation(doc, 2, ink, None).unwrap();

    // Save over the file it was opened from.
    let saved = engine().save(doc, None).unwrap();
    assert_eq!(
        (saved.id, saved.page_count, saved.path.as_str()),
        (doc, 3, info.path.as_str())
    );
    assert_eq!(saved.title.as_deref(), Some("Basic fixture"));
    assert!(saved.has_outline, "bookmarks survive a save");
    assert_ne!(std::fs::metadata(&path).unwrap().len(), before);
    let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".saving"))
        .collect();
    assert!(leftovers.is_empty(), "no temporary files left behind");

    // Still open under the same id, and what it shows matches.
    assert_eq!(
        engine().annotations(doc, 0).unwrap(),
        vec![highlight.clone()]
    );
    assert_eq!(engine().annotations(doc, 2).unwrap(), vec![ink.clone()]);
    assert!(close(
        color_at(doc, 0, word.x + word.w / 2.0, word.y + 1.0),
        [255, 235, 60],
        3
    ));
    assert_eq!(
        engine()
            .search_page(
                doc,
                0,
                "report",
                SearchOptions::default(),
                CancelToken::new()
            )
            .unwrap()
            .len(),
        1
    );

    // A second, independent open of the saved file sees the same annotations.
    let other = engine().open(&path, None).unwrap().id;
    assert_eq!(
        engine().annotations(other, 0).unwrap(),
        vec![highlight.clone()]
    );
    assert_eq!(engine().annotations(other, 2).unwrap(), vec![ink]);
    engine().close(other).unwrap();

    // Save a copy elsewhere after one more change: the document moves to the new file
    // and the first file keeps what was saved to it.
    engine().remove_annotation(doc, 0, &highlight.id).unwrap();
    let copy = path.with_file_name("save-as-copy.pdf");
    let moved = engine().save(doc, Some(copy.clone())).unwrap();
    assert_eq!(moved.path, copy.display().to_string());
    assert!(engine().annotations(doc, 0).unwrap().is_empty());
    let first = engine().open(&path, None).unwrap().id;
    assert_eq!(engine().annotations(first, 0).unwrap().len(), 1);
    engine().close(first).unwrap();

    // A folder that does not exist is reported, and the document carries on.
    let nowhere = path.with_file_name("no-such-folder").join("x.pdf");
    assert!(matches!(
        engine().save(doc, Some(nowhere)),
        Err(Error::CannotSave(_))
    ));
    assert_eq!(engine().annotations(doc, 2).unwrap().len(), 1);
    engine().close(doc).unwrap();
}

#[test]
fn saving_a_protected_file_keeps_it_protected() {
    let path = copy_of("encrypted.pdf", "locked");
    let doc = engine().open(&path, Some("secret".into())).unwrap().id;
    let mut note = draft(AnnotationKind::Note, "#ffcc00");
    note.rect = Some(Rect {
        x: 50.0,
        y: 50.0,
        w: 0.0,
        h: 0.0,
    });
    note.contents = "private".into();
    engine().add_annotation(doc, 0, note, None).unwrap();
    engine().save(doc, None).unwrap();
    assert_eq!(
        engine().annotations(doc, 0).unwrap().len(),
        1,
        "still open after saving"
    );
    engine().close(doc).unwrap();

    assert_eq!(
        engine().open(&path, None).unwrap_err(),
        Error::PasswordRequired
    );
    let again = engine().open(&path, Some("secret".into())).unwrap().id;
    let notes = engine().annotations(again, 0).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].draft.contents, "private");
    engine().close(again).unwrap();
}

/// How many pixels in a box (in points) are not white, sampled at 2 pixels per point.
fn ink_in(doc: DocId, page: u32, r: Rect) -> usize {
    let (x, y) = ((r.x * 2.0).floor() as i32, (r.y * 2.0).floor() as i32);
    let (w, h) = (
        (r.w * 2.0).ceil().max(1.0) as u32,
        (r.h * 2.0).ceil().max(1.0) as u32,
    );
    let t = engine()
        .render_tile(
            TileRequest {
                doc,
                page,
                scale: 2.0,
                x,
                y,
                w,
                h,
            },
            Priority::Visible,
            CancelToken::new(),
        )
        .unwrap();
    t.rgba
        .chunks_exact(4)
        .filter(|p| p[0] < 200 || p[1] < 200 || p[2] < 200)
        .count()
}

#[test]
fn text_boxes_put_readable_text_on_the_page() {
    let path = copy_of("basic.pdf", "text");
    let doc = engine().open(&path, None).unwrap().id;
    let page = 2;
    let mut d = draft(AnnotationKind::Text, "#0000cc");
    d.font_size = 18.0;
    d.rect = Some(Rect {
        x: 100.0,
        y: 600.0,
        w: 0.0,
        h: 0.0,
    });
    d.contents = "Hello text box".into();
    let before = ink_in(
        doc,
        page,
        Rect {
            x: 90.0,
            y: 590.0,
            w: 300.0,
            h: 60.0,
        },
    );
    assert_eq!(before, 0);
    let made = engine().add_annotation(doc, page, d.clone(), None).unwrap();
    assert_eq!(made.draft.kind, AnnotationKind::Text);
    assert_eq!(
        (
            made.draft.contents.as_str(),
            made.draft.color.as_str(),
            made.draft.font_size
        ),
        ("Hello text box", "#0000cc", 18.0)
    );
    let b = made.bounds;
    assert!(
        (b.x - 100.0).abs() < 0.01 && (b.y - 600.0).abs() < 0.01,
        "{b:?}"
    );
    assert!(
        b.w > 90.0 && b.w < 150.0,
        "about the width of the words at 18 pt: {b:?}"
    );
    assert!((b.h - (18.0 * 1.2 + 4.5)).abs() < 0.01, "{b:?}");
    // The words are drawn, in blue, inside the box and nowhere else.
    let inside = ink_in(doc, page, b);
    assert!(
        inside > 300,
        "text should be visible, {inside} pixels drawn"
    );
    assert_eq!(
        ink_in(
            doc,
            page,
            Rect {
                x: 90.0,
                y: 590.0,
                w: 300.0,
                h: 60.0
            }
        ),
        inside
    );
    let blue = (0..(b.w * 2.0) as i32)
        .flat_map(|i| (0..(b.h * 2.0) as i32).map(move |j| (i, j)))
        .map(|(i, j)| color_at(doc, page, b.x + i as f32 / 2.0, b.y + j as f32 / 2.0))
        .filter(|c| c[2] > 150 && c[0] < 60 && c[1] < 60)
        .count();
    assert!(blue > 100, "{blue} solid blue pixels");

    // A narrow box wraps onto more lines; an explicit line break makes another.
    let mut narrow = d.clone();
    narrow.rect = Some(Rect {
        x: 100.0,
        y: 300.0,
        w: 70.0,
        h: 0.0,
    });
    narrow.contents = "Hello text box\nagain".into();
    let narrow = engine().add_annotation(doc, page, narrow, None).unwrap();
    let lines = ((narrow.bounds.h - 4.5) / (18.0 * 1.2)).round() as u32;
    assert!(
        lines >= 3,
        "expected at least three lines, got {lines}: {:?}",
        narrow.bounds
    );
    assert!(narrow.bounds.w <= 80.0, "{:?}", narrow.bounds);
    assert_eq!(
        narrow.draft.rect.unwrap().w,
        70.0,
        "the wrapping width is remembered"
    );
    assert_eq!(narrow.draft.contents, "Hello text box\nagain");

    // Empty text is refused.
    let mut empty = d.clone();
    empty.contents = "  ".into();
    assert!(matches!(
        engine().add_annotation(doc, page, empty, None),
        Err(Error::BadRequest(_))
    ));

    // It survives saving, and can be removed afterwards.
    engine().save(doc, None).unwrap();
    let after = engine().annotations(doc, page).unwrap();
    assert_eq!(after, vec![made.clone(), narrow]);
    assert_eq!(ink_in(doc, page, b), inside);
    engine().remove_annotation(doc, page, &made.id).unwrap();
    assert_eq!(ink_in(doc, page, b), 0);
    engine().close(doc).unwrap();
}

#[test]
fn text_boxes_read_upright_on_rotated_pages() {
    let doc = engine()
        .open(copy_of("rotated.pdf", "text-rotated"), None)
        .unwrap()
        .id;
    for page in 0..4 {
        let mut d = draft(AnnotationKind::Text, "#cc0000");
        d.font_size = 20.0;
        // Find a blank patch of this page to write on.
        let (x, y) = [
            (40.0, 60.0),
            (300.0, 300.0),
            (200.0, 400.0),
            (60.0, 300.0),
            (350.0, 60.0),
        ]
        .into_iter()
        .find(|&(x, y)| {
            ink_in(
                doc,
                page,
                Rect {
                    x: x - 20.0,
                    y: y - 20.0,
                    w: 160.0,
                    h: 70.0,
                },
            ) == 0
        })
        .expect("a blank patch");
        d.rect = Some(Rect {
            x,
            y,
            w: 0.0,
            h: 0.0,
        });
        d.contents = "Upright".into();
        let made = engine().add_annotation(doc, page, d, None).unwrap();
        let b = made.bounds;
        assert!(
            (b.x - x).abs() < 0.01 && (b.y - y).abs() < 0.01,
            "page {page}: {b:?}"
        );
        // Wider than tall on screen means it reads left to right, whatever the page rotation.
        assert!(b.w > b.h * 2.0, "page {page}: {b:?}");
        let inside = ink_in(doc, page, b);
        assert!(
            inside > 200,
            "page {page}: {inside} pixels drawn inside the box"
        );
        let around = ink_in(
            doc,
            page,
            Rect {
                x: b.x - 20.0,
                y: b.y - 20.0,
                w: b.w + 40.0,
                h: b.h + 40.0,
            },
        );
        assert_eq!(around, inside, "page {page}: nothing drawn outside the box");
        // The capital U has two tall stems: the left half of the first letter's column
        // is inked near the top of the line, as it would not be if the text were upside down.
        let top_left = ink_in(
            doc,
            page,
            Rect {
                x: b.x,
                y: b.y + 4.0,
                w: 6.0,
                h: 6.0,
            },
        );
        assert!(
            top_left > 5,
            "page {page}: the text should start at the top-left, found {top_left}"
        );
    }
    engine().close(doc).unwrap();
}

#[test]
fn a_note_is_drawn_in_its_own_colour() {
    let path = copy_of("basic.pdf", "note-colour");
    let doc = engine().open(&path, None).unwrap().id;
    let mut seen = Vec::new();
    for (i, colour) in ["#1e6fd9", "#2e9e4f", "#d93025"].iter().enumerate() {
        let mut d = draft(AnnotationKind::Note, colour);
        d.rect = Some(Rect { x: 300.0, y: 300.0 + 60.0 * i as f32, w: 0.0, h: 0.0 });
        let note = engine().add_annotation(doc, 0, d, None).unwrap();
        assert_eq!(&note.draft.color, colour);
        // Somewhere on the note the paper is covered by its colour.
        let mut found = [255u8; 3];
        for dy in 2..(note.bounds.h as i32 - 1) {
            for dx in 2..(note.bounds.w as i32 - 1) {
                let c = color_at(doc, 0, note.bounds.x + dx as f32, note.bounds.y + dy as f32);
                if c.iter().map(|v| *v as i32).sum::<i32>() < found.iter().map(|v| *v as i32).sum::<i32>() && c.iter().max().unwrap() - c.iter().min().unwrap() > 60 {
                    found = c;
                }
            }
        }
        seen.push(found);
    }
    println!("{seen:?}");
    assert!(seen[0][2] > seen[0][0] + 60, "the first is blue: {seen:?}");
    assert!(seen[1][1] > seen[1][0] + 40, "the second is green: {seen:?}");
    assert!(seen[2][0] > seen[2][2] + 60, "the third is red: {seen:?}");
    engine().close(doc).unwrap();
}
