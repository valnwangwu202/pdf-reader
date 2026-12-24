//! Reading and filling in form fields against real PDFium.

use std::path::PathBuf;
use std::sync::OnceLock;

use pdf_core::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures").join(name)
}

fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf-reader-form-tests-{}", std::process::id()));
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

fn field<'a>(fields: &'a [FormField], name: &str) -> &'a FormField {
    fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no field called {name}"))
}

/// How many dark pixels there are inside a box on the page: ink from text or a tick.
fn ink_in(doc: DocId, r: Rect) -> usize {
    let scale = 2.0;
    let req = TileRequest {
        doc,
        page: 0,
        scale,
        x: ((r.x + 2.0) * scale) as i32,
        y: ((r.y + 2.0) * scale) as i32,
        w: ((r.w - 4.0) * scale) as u32,
        h: ((r.h - 4.0) * scale) as u32,
    };
    let t = engine()
        .render_tile(req, Priority::Visible, CancelToken::new())
        .unwrap();
    t.rgba
        .chunks(4)
        .filter(|p| p[0] < 110 && p[1] < 110 && p[2] < 110)
        .count()
}

#[test]
fn reads_the_fields_of_a_form() {
    let e = engine();
    let info = e.open(fixture("form.pdf"), None).unwrap();
    let fields = e.form_fields(info.id, 0).unwrap();
    assert_eq!(fields.len(), 9, "{fields:#?}");

    let name = field(&fields, "name");
    assert_eq!(name.kind, FieldKind::Text);
    assert_eq!(name.label, "Full name");
    assert_eq!(name.value, "");
    assert!(!name.read_only && !name.multiline);
    // Placed where it is drawn: 180pt from the left, near the top of an A4 page.
    assert!(
        (name.rect.x - 180.0).abs() < 1.0 && (name.rect.w - 250.0).abs() < 1.0,
        "{:?}",
        name.rect
    );
    assert!(name.rect.y > 100.0 && name.rect.y < 140.0);

    assert_eq!(field(&fields, "email").value, "old@example.com");
    assert!(field(&fields, "comments").multiline);
    assert!(field(&fields, "reference").read_only);
    let tick = field(&fields, "subscribe");
    assert_eq!(tick.kind, FieldKind::Checkbox);
    assert!(!tick.checked);

    let radios: Vec<_> = fields.iter().filter(|f| f.name == "contact").collect();
    assert_eq!(radios.len(), 2);
    assert!(radios.iter().all(|f| f.kind == FieldKind::Radio));
    assert_eq!(
        radios.iter().map(|f| f.checked).collect::<Vec<_>>(),
        vec![false, true]
    );

    let country = field(&fields, "country");
    assert_eq!(country.kind, FieldKind::Dropdown);
    assert_eq!(
        country
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Ireland", "Nigeria", "France"]
    );
    assert_eq!(country.value, "Ireland");
    let interests = field(&fields, "interests");
    assert_eq!(interests.kind, FieldKind::List);
    assert_eq!(interests.options.len(), 4);
    assert!(interests.options[1].selected);
    e.close(info.id).unwrap();

    // A document without a form has none, and says so quietly.
    let plain = e.open(fixture("basic.pdf"), None).unwrap();
    assert!(e.form_fields(plain.id, 0).unwrap().is_empty());
    e.close(plain.id).unwrap();
}

#[test]
fn fills_in_every_kind_of_field_and_keeps_it_after_saving() {
    let path = copy_of("form.pdf", "fill");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let doc = info.id;
    let fields = e.form_fields(doc, 0).unwrap();
    let index = |name: &str| field(&fields, name).index;
    let name_box = field(&fields, "name").rect;
    let tick_box = field(&fields, "subscribe").rect;
    assert_eq!(ink_in(doc, name_box), 0, "the name box starts empty");
    let tick_before = ink_in(doc, tick_box);

    let after = e
        .set_form_field(
            doc,
            0,
            index("name"),
            FieldChange::Text("Valentine Nwangwu".into()),
        )
        .unwrap();
    assert_eq!(field(&after, "name").value, "Valentine Nwangwu");
    assert!(
        ink_in(doc, name_box) > 50,
        "the typed name is drawn on the page"
    );

    let after = e
        .set_form_field(
            doc,
            0,
            index("email"),
            FieldChange::Text("new@example.com".into()),
        )
        .unwrap();
    assert_eq!(field(&after, "email").value, "new@example.com");
    let after = e
        .set_form_field(
            doc,
            0,
            index("comments"),
            FieldChange::Text("First line\nSecond line".into()),
        )
        .unwrap();
    assert!(field(&after, "comments").value.contains("Second line"));

    let after = e
        .set_form_field(doc, 0, index("subscribe"), FieldChange::Checked(true))
        .unwrap();
    assert!(field(&after, "subscribe").checked);
    assert!(
        ink_in(doc, tick_box) > tick_before + 10,
        "the tick is drawn"
    );
    // Asking for what is already so changes nothing.
    let after = e
        .set_form_field(doc, 0, index("subscribe"), FieldChange::Checked(true))
        .unwrap();
    assert!(field(&after, "subscribe").checked);

    let radios: Vec<u32> = fields
        .iter()
        .filter(|f| f.name == "contact")
        .map(|f| f.index)
        .collect();
    let after = e
        .set_form_field(doc, 0, radios[0], FieldChange::Checked(true))
        .unwrap();
    let now: Vec<bool> = after
        .iter()
        .filter(|f| f.name == "contact")
        .map(|f| f.checked)
        .collect();
    assert_eq!(
        now,
        vec![true, false],
        "choosing one option clears the other"
    );

    let after = e
        .set_form_field(doc, 0, index("country"), FieldChange::Select(vec![1]))
        .unwrap();
    assert_eq!(field(&after, "country").value, "Nigeria");
    let after = e
        .set_form_field(doc, 0, index("interests"), FieldChange::Select(vec![3]))
        .unwrap();
    let picked: Vec<bool> = field(&after, "interests")
        .options
        .iter()
        .map(|o| o.selected)
        .collect();
    assert_eq!(picked, vec![false, false, false, true]);

    e.save(doc, None).unwrap();
    let saved = e.form_fields(doc, 0).unwrap();
    assert_eq!(field(&saved, "name").value, "Valentine Nwangwu");
    assert_eq!(field(&saved, "email").value, "new@example.com");
    assert!(field(&saved, "subscribe").checked);
    assert_eq!(field(&saved, "country").value, "Nigeria");
    assert!(field(&saved, "interests").options[3].selected);
    assert_eq!(
        saved
            .iter()
            .filter(|f| f.name == "contact")
            .map(|f| f.checked)
            .collect::<Vec<_>>(),
        vec![true, false]
    );
    assert!(ink_in(doc, field(&saved, "name").rect) > 50);
    e.close(doc).unwrap();
}

#[test]
fn refuses_answers_that_do_not_fit() {
    let path = copy_of("form.pdf", "refuse");
    let e = engine();
    let info = e.open(&path, None).unwrap();
    let doc = info.id;
    let fields = e.form_fields(doc, 0).unwrap();
    let index = |name: &str| field(&fields, name).index;
    let bad = |r: Result<Vec<FormField>>| matches!(r, Err(Error::BadRequest(_)));

    assert!(
        bad(e.set_form_field(
            doc,
            0,
            index("reference"),
            FieldChange::Text("changed".into())
        )),
        "read-only"
    );
    assert!(bad(e.set_form_field(
        doc,
        0,
        index("name"),
        FieldChange::Checked(true)
    )));
    assert!(bad(e.set_form_field(
        doc,
        0,
        index("subscribe"),
        FieldChange::Text("yes".into())
    )));
    assert!(bad(e.set_form_field(
        doc,
        0,
        index("country"),
        FieldChange::Select(vec![9])
    )));
    assert!(
        bad(e.set_form_field(doc, 0, index("country"), FieldChange::Text("Spain".into()))),
        "not an editable drop-down"
    );
    assert!(bad(e.set_form_field(
        doc,
        0,
        999,
        FieldChange::Text("x".into())
    )));
    assert_eq!(e.form_fields(doc, 0).unwrap(), fields, "nothing changed");
    e.close(doc).unwrap();
}
