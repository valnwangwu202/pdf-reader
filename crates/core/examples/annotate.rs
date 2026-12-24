//! Writes a copy of a PDF with one annotation of every kind on its first page, for
//! checking by eye (and in other PDF readers) that saved annotations look right.
//!
//!   cargo run -p pdf-core --example annotate -- <pdfium dir> <in.pdf> <out.pdf>

use std::path::PathBuf;

use pdf_core::*;

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [pdfium, input, output] = args.as_slice() else {
        eprintln!("usage: annotate <pdfium dir> <in.pdf> <out.pdf>");
        std::process::exit(2);
    };
    let engine = Engine::start(pdfium).expect("PDFium should load");
    let doc = engine
        .open(input.clone(), None)
        .expect("input should open")
        .id;
    let base = |kind, color: &str| AnnotationDraft {
        kind,
        quads: Vec::new(),
        strokes: Vec::new(),
        rect: None,
        color: color.into(),
        fill: None,
        opacity: 1.0,
        width: 2.0,
        font_size: 12.0,
        contents: format!("{kind:?} comment"),
        author: "Demo".into(),
    };
    let line = |y: f32| {
        vec![Rect {
            x: 72.0,
            y,
            w: 250.0,
            h: 14.0,
        }]
    };
    let mut drafts = Vec::new();
    for (i, (kind, color)) in [
        (AnnotationKind::Highlight, "#ffeb3c"),
        (AnnotationKind::Underline, "#00aa00"),
        (AnnotationKind::Strikeout, "#cc0000"),
        (AnnotationKind::Squiggly, "#0000cc"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut d = base(kind, color);
        d.quads = line(130.0 + i as f32 * 16.0 - if i == 0 { 0.0 } else { 0.0 });
        drafts.push(d);
    }
    let mut ink = base(AnnotationKind::Ink, "#0055ff");
    ink.width = 3.0;
    ink.strokes = vec![(0..60)
        .flat_map(|i| {
            [
                100.0 + i as f32 * 4.0,
                400.0 + (i as f32 / 4.0).sin() * 20.0,
            ]
        })
        .collect()];
    drafts.push(ink);
    let mut rect = base(AnnotationKind::Rectangle, "#ff0000");
    rect.fill = Some("#ffe0e0".into());
    rect.rect = Some(Rect {
        x: 100.0,
        y: 450.0,
        w: 120.0,
        h: 60.0,
    });
    drafts.push(rect);
    let mut oval = base(AnnotationKind::Ellipse, "#aa00aa");
    oval.rect = Some(Rect {
        x: 260.0,
        y: 450.0,
        w: 120.0,
        h: 60.0,
    });
    drafts.push(oval);
    let mut faint = base(AnnotationKind::Rectangle, "#000000");
    faint.fill = Some("#000000".into());
    faint.opacity = 0.3;
    faint.rect = Some(Rect {
        x: 420.0,
        y: 450.0,
        w: 60.0,
        h: 60.0,
    });
    drafts.push(faint);
    let mut note = base(AnnotationKind::Note, "#ffcc00");
    note.rect = Some(Rect {
        x: 400.0,
        y: 130.0,
        w: 0.0,
        h: 0.0,
    });
    drafts.push(note);
    let mut text = base(AnnotationKind::Text, "#0000cc");
    text.font_size = 16.0;
    text.rect = Some(Rect {
        x: 100.0,
        y: 560.0,
        w: 220.0,
        h: 0.0,
    });
    text.contents =
        "Typed straight onto the page, and wrapped when the line gets too long.\nSecond paragraph."
            .into();
    drafts.push(text);
    for d in drafts {
        engine
            .add_annotation(doc, 0, d, None)
            .expect("annotation should be added");
    }
    engine
        .save(doc, Some(output.clone()))
        .expect("output should be written");
    println!("wrote {}", output.display());
}
