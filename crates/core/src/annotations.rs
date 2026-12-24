//! Reading and writing annotations on a page.
//!
//! Annotations are stored the standard way, so other PDF readers show them too. PDFium
//! will not let an annotation's colour or shape change once its appearance has been
//! generated, so changing one means removing it and adding it again under the same id.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::geometry::PageGeometry;
use crate::pdfium::{self, Annot, Document, Page, UserRect};
use crate::types::*;

/// A private key holding the exact style an annotation was created with, because PDFium
/// cannot read the colour back once the appearance exists.
const STYLE_KEY: &str = "PDFReaderStyle";
/// Size of a sticky note's icon in points.
const NOTE_SIZE: f32 = 20.0;

fn bad(message: &str) -> Error {
    Error::BadRequest(message.to_owned())
}

fn failed(what: &str) -> Error {
    Error::Engine(format!("could not {what}"))
}

pub fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("pr-{nanos:016x}-{n:04x}")
}

/// The current time in the format PDF files use, in UTC.
pub fn pdf_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    pdf_date(secs)
}

fn pdf_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "D:{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub(crate) fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn format_color(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn kind_of(annot: &Annot) -> Option<AnnotationKind> {
    Some(match annot.subtype() {
        // Text boxes are stored as stamps (see `add`); other programs' stamps are left alone.
        pdfium::SUBTYPE_STAMP
            if decode_style(&annot.string(STYLE_KEY)).is_some_and(|s| s.font_size > 0.0) =>
        {
            AnnotationKind::Text
        }
        pdfium::SUBTYPE_HIGHLIGHT => AnnotationKind::Highlight,
        pdfium::SUBTYPE_UNDERLINE => AnnotationKind::Underline,
        pdfium::SUBTYPE_STRIKEOUT => AnnotationKind::Strikeout,
        pdfium::SUBTYPE_SQUIGGLY => AnnotationKind::Squiggly,
        pdfium::SUBTYPE_TEXT => AnnotationKind::Note,
        pdfium::SUBTYPE_INK => AnnotationKind::Ink,
        pdfium::SUBTYPE_SQUARE => AnnotationKind::Rectangle,
        pdfium::SUBTYPE_CIRCLE => AnnotationKind::Ellipse,
        _ => return None,
    })
}

fn subtype_of(kind: AnnotationKind) -> i32 {
    match kind {
        AnnotationKind::Highlight => pdfium::SUBTYPE_HIGHLIGHT,
        AnnotationKind::Underline => pdfium::SUBTYPE_UNDERLINE,
        AnnotationKind::Strikeout => pdfium::SUBTYPE_STRIKEOUT,
        AnnotationKind::Squiggly => pdfium::SUBTYPE_SQUIGGLY,
        AnnotationKind::Note => pdfium::SUBTYPE_TEXT,
        AnnotationKind::Ink => pdfium::SUBTYPE_INK,
        AnnotationKind::Rectangle => pdfium::SUBTYPE_SQUARE,
        AnnotationKind::Ellipse => pdfium::SUBTYPE_CIRCLE,
        AnnotationKind::Text => pdfium::SUBTYPE_STAMP,
    }
}

fn is_markup(kind: AnnotationKind) -> bool {
    matches!(
        kind,
        AnnotationKind::Highlight
            | AnnotationKind::Underline
            | AnnotationKind::Strikeout
            | AnnotationKind::Squiggly
    )
}

// ---- style round trip ---------------------------------------------------------------

struct Style {
    color: [u8; 3],
    fill: Option<[u8; 3]>,
    opacity: f32,
    width: f32,
    /// Type size for text boxes; zero for everything else.
    font_size: f32,
    /// The width a text box wraps at; zero for none.
    wrap: f32,
}

fn encode_style(s: &Style) -> String {
    let fill = s.fill.map(format_color).unwrap_or_default();
    format!(
        "1;{};{};{};{};{};{}",
        format_color(s.color),
        fill,
        s.opacity,
        s.width,
        s.font_size,
        s.wrap
    )
}

fn decode_style(text: &str) -> Option<Style> {
    let mut parts = text.split(';');
    if parts.next()? != "1" {
        return None;
    }
    let color = parse_color(parts.next()?)?;
    let fill = parts.next().and_then(parse_color);
    let opacity = parts.next()?.parse().ok()?;
    let width = parts.next()?.parse().ok()?;
    let font_size = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.0);
    let wrap = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0.0);
    Some(Style {
        color,
        fill,
        opacity,
        width,
        font_size,
        wrap,
    })
}

/// Finds colours in an appearance stream written by another program: the last stroke
/// ("RG") and fill ("rg") colour operators, as (stroke, fill).
fn colors_in_appearance(stream: &str) -> (Option<[u8; 3]>, Option<[u8; 3]>) {
    let tokens: Vec<&str> = stream.split_ascii_whitespace().collect();
    let (mut stroke, mut fill) = (None, None);
    let channel = |t: &str| {
        t.parse::<f32>()
            .ok()
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    for (i, token) in tokens.iter().enumerate() {
        if (*token == "RG" || *token == "rg") && i >= 3 {
            if let (Some(r), Some(g), Some(b)) = (
                channel(tokens[i - 3]),
                channel(tokens[i - 2]),
                channel(tokens[i - 1]),
            ) {
                if *token == "RG" {
                    stroke = Some([r, g, b]);
                } else {
                    fill = Some([r, g, b]);
                }
            }
        }
    }
    (stroke, fill)
}

fn style_of(annot: &Annot, kind: AnnotationKind) -> Style {
    if let Some(style) = decode_style(&annot.string(STYLE_KEY)) {
        return style;
    }
    // Written by another program: piece the style together from what can be read.
    let default_color = if kind == AnnotationKind::Highlight {
        [255, 235, 60]
    } else {
        [220, 40, 40]
    };
    let (color, fill, alpha) = match annot.color(false) {
        Some([r, g, b, a]) => (
            [r, g, b],
            annot.color(true).map(|[r, g, b, _]| [r, g, b]),
            Some(a),
        ),
        None => {
            let (stroke, fill) = colors_in_appearance(&annot.appearance());
            let filled = is_markup(kind) && kind == AnnotationKind::Highlight
                || kind == AnnotationKind::Note;
            let main = if filled {
                fill.or(stroke)
            } else {
                stroke.or(fill)
            };
            let shape_fill = if matches!(kind, AnnotationKind::Rectangle | AnnotationKind::Ellipse)
            {
                fill
            } else {
                None
            };
            (main.unwrap_or(default_color), shape_fill, None)
        }
    };
    let opacity = annot
        .number("CA")
        .or(alpha.map(|a| f32::from(a) / 255.0))
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let width = annot.border_width().filter(|w| *w > 0.0).unwrap_or(1.0);
    Style {
        color,
        fill,
        opacity,
        width,
        font_size: 0.0,
        wrap: 0.0,
    }
}

// ---- reading ------------------------------------------------------------------------

fn read(annot: &Annot, geometry: &PageGeometry) -> Option<Annotation> {
    let kind = kind_of(annot)?;
    let mut id = annot.string("NM");
    if id.is_empty() {
        // Give it a name so it can be found again. This alone does not count as a change.
        id = new_id();
        annot.set_string("NM", &id);
    }
    let style = style_of(annot, kind);
    let quads = if is_markup(kind) {
        annot
            .quads()
            .iter()
            .map(|q| geometry.rect_to_view(q))
            .collect()
    } else {
        Vec::new()
    };
    let strokes = if kind == AnnotationKind::Ink {
        annot
            .ink_strokes()
            .iter()
            .map(|stroke| {
                stroke
                    .iter()
                    .flat_map(|&(x, y)| {
                        let (vx, vy) = geometry.to_view(x, y);
                        [vx, vy]
                    })
                    .collect()
            })
            .collect()
    } else {
        Vec::new()
    };
    let rect = geometry.rect_to_view(&annot.rect());
    Some(Annotation {
        id,
        bounds: rect,
        modified: annot.string("M"),
        draft: AnnotationDraft {
            kind,
            quads,
            strokes,
            rect: match kind {
                AnnotationKind::Note | AnnotationKind::Rectangle | AnnotationKind::Ellipse => {
                    Some(rect)
                }
                // A text box remembers its wrapping width rather than its drawn width.
                AnnotationKind::Text => Some(Rect {
                    w: style.wrap,
                    ..rect
                }),
                _ => None,
            },
            color: format_color(style.color),
            fill: style.fill.map(format_color),
            opacity: style.opacity,
            width: style.width,
            font_size: if kind == AnnotationKind::Text {
                style.font_size
            } else {
                12.0
            },
            contents: annot.string("Contents"),
            author: annot.string("T"),
        },
    })
}

pub fn list(page: &Page, geometry: &PageGeometry) -> Vec<Annotation> {
    (0..page.annotation_count())
        .filter_map(|i| page.annotation(i))
        .filter_map(|a| read(&a, geometry))
        .collect()
}

fn index_of(page: &Page, id: &str) -> Option<u32> {
    (0..page.annotation_count()).find(|&i| {
        page.annotation(i)
            .is_some_and(|a| kind_of(&a).is_some() && a.string("NM") == id)
    })
}

pub fn get(page: &Page, geometry: &PageGeometry, id: &str) -> Result<Annotation> {
    index_of(page, id)
        .and_then(|i| page.annotation(i))
        .and_then(|a| read(&a, geometry))
        .ok_or_else(|| bad("that annotation no longer exists"))
}

// ---- writing ------------------------------------------------------------------------

fn finite(values: impl IntoIterator<Item = f32>) -> bool {
    values.into_iter().all(f32::is_finite)
}

fn union(rects: impl IntoIterator<Item = UserRect>) -> Option<UserRect> {
    rects.into_iter().reduce(|a, b| UserRect {
        left: a.left.min(b.left),
        right: a.right.max(b.right),
        bottom: a.bottom.min(b.bottom),
        top: a.top.max(b.top),
    })
}

fn grow(r: UserRect, by: f32) -> UserRect {
    UserRect {
        left: r.left - by,
        right: r.right + by,
        bottom: r.bottom - by,
        top: r.top + by,
    }
}

/// Breaks text into lines no wider than `limit` points (no limit if zero or less).
fn wrap_text(text: &str, limit: f32, measure: &dyn Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim_end_matches('\r');
        if limit <= 0.0 || measure(paragraph) <= limit {
            lines.push(paragraph.to_owned());
            continue;
        }
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if measure(&candidate) <= limit {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A single word wider than the box is broken wherever it has to be.
            for ch in word.chars() {
                let mut longer = line.clone();
                longer.push(ch);
                if !line.is_empty() && measure(&longer) > limit {
                    lines.push(std::mem::replace(&mut line, ch.to_string()));
                } else {
                    line = longer;
                }
            }
        }
        lines.push(line);
    }
    lines
}

/// Adds an annotation and returns it as stored.
pub fn add(
    doc: &Document,
    page: &Page,
    geometry: &PageGeometry,
    draft: &AnnotationDraft,
    id: &str,
) -> Result<Annotation> {
    let color = parse_color(&draft.color).ok_or_else(|| bad("colour must look like #rrggbb"))?;
    let fill = match &draft.fill {
        Some(text) => {
            Some(parse_color(text).ok_or_else(|| bad("fill colour must look like #rrggbb"))?)
        }
        None => None,
    };
    if !(draft.opacity.is_finite() && draft.width.is_finite()) {
        return Err(bad("opacity and width must be numbers"));
    }
    if !draft.font_size.is_finite() {
        return Err(bad("text size must be a number"));
    }
    let is_text = draft.kind == AnnotationKind::Text;
    let mut style = Style {
        color,
        fill,
        opacity: draft.opacity.clamp(0.05, 1.0),
        width: draft.width.clamp(0.25, 24.0),
        font_size: if is_text {
            draft.font_size.clamp(4.0, 144.0)
        } else {
            0.0
        },
        wrap: 0.0,
    };
    let alpha = (style.opacity * 255.0).round() as u8;

    // Work out the geometry before touching the document, so bad input changes nothing.
    enum Shape {
        Quads(Vec<[(f32, f32); 4]>),
        Strokes(Vec<Vec<(f32, f32)>>),
        Box,
        /// Lines of text, each with the view-space point where its baseline starts.
        Lines(Vec<(String, f32, f32)>),
    }
    let (shape, bounds) = match draft.kind {
        k if is_markup(k) => {
            if draft.quads.is_empty() || draft.quads.len() > 5_000 {
                return Err(bad("text markup needs at least one line"));
            }
            if !finite(draft.quads.iter().flat_map(|q| [q.x, q.y, q.w, q.h]))
                || draft.quads.iter().any(|q| q.w <= 0.0 || q.h <= 0.0)
            {
                return Err(bad("text markup has an invalid rectangle"));
            }
            // Corners in reading order as seen on screen: top-left, top-right,
            // bottom-left, bottom-right. This keeps markup upright on rotated pages.
            let quads: Vec<[(f32, f32); 4]> = draft
                .quads
                .iter()
                .map(|q| {
                    [
                        geometry.to_user(q.x, q.y),
                        geometry.to_user(q.x + q.w, q.y),
                        geometry.to_user(q.x, q.y + q.h),
                        geometry.to_user(q.x + q.w, q.y + q.h),
                    ]
                })
                .collect();
            let bounds = union(draft.quads.iter().map(|q| geometry.rect_to_user(q))).unwrap();
            (Shape::Quads(quads), bounds)
        }
        AnnotationKind::Ink => {
            let total: usize = draft.strokes.iter().map(Vec::len).sum();
            if draft.strokes.is_empty()
                || total > 400_000
                || draft
                    .strokes
                    .iter()
                    .any(|s| s.len() < 4 || s.len() % 2 != 0)
            {
                return Err(bad("a drawing needs at least one stroke of two points"));
            }
            if !finite(draft.strokes.iter().flatten().copied()) {
                return Err(bad("a drawing has an invalid point"));
            }
            let strokes: Vec<Vec<(f32, f32)>> = draft
                .strokes
                .iter()
                .map(|s| {
                    s.chunks_exact(2)
                        .map(|p| geometry.to_user(p[0], p[1]))
                        .collect()
                })
                .collect();
            let points = strokes.iter().flatten();
            let bounds = union(points.map(|&(x, y)| UserRect {
                left: x,
                right: x,
                bottom: y,
                top: y,
            }))
            .unwrap();
            (
                Shape::Strokes(strokes),
                grow(bounds, style.width / 2.0 + 1.0),
            )
        }
        AnnotationKind::Note => {
            let at = draft.rect.ok_or_else(|| bad("a note needs a position"))?;
            if !finite([at.x, at.y]) {
                return Err(bad("a note needs a valid position"));
            }
            (
                Shape::Box,
                geometry.rect_to_user(&Rect {
                    x: at.x,
                    y: at.y,
                    w: NOTE_SIZE,
                    h: NOTE_SIZE,
                }),
            )
        }
        AnnotationKind::Text => {
            let at = draft.rect.ok_or_else(|| bad("text needs a position"))?;
            if !finite([at.x, at.y, at.w]) {
                return Err(bad("text needs a valid position"));
            }
            if draft.contents.trim().is_empty() || draft.contents.chars().count() > 20_000 {
                return Err(bad("a text box needs some text"));
            }
            let size = style.font_size;
            style.wrap = at.w.max(0.0);
            let measure = |text: &str| doc.new_text(size, text).map_or(0.0, |t| t.width());
            let lines = wrap_text(&draft.contents, style.wrap, &measure);
            let line_height = size * 1.2;
            let widest = lines.iter().map(|l| measure(l)).fold(0.0, f32::max);
            let bounds = Rect {
                x: at.x,
                y: at.y,
                w: widest.max(style.wrap).max(1.0) + 2.0,
                h: lines.len() as f32 * line_height + size * 0.25,
            };
            // The first baseline sits one type size below the top of the box.
            let placed = lines
                .into_iter()
                .enumerate()
                .map(|(i, text)| (text, at.x + 1.0, at.y + size + i as f32 * line_height))
                .collect();
            (Shape::Lines(placed), geometry.rect_to_user(&bounds))
        }
        _ => {
            let rect = draft.rect.ok_or_else(|| bad("a shape needs a box"))?;
            if !finite([rect.x, rect.y, rect.w, rect.h]) || rect.w <= 0.0 || rect.h <= 0.0 {
                return Err(bad("a shape needs a valid box"));
            }
            (Shape::Box, geometry.rect_to_user(&rect))
        }
    };

    let annot = page
        .create_annotation(subtype_of(draft.kind))
        .ok_or_else(|| failed("create the annotation"))?;
    let mut ok = annot.set_rect(bounds);
    match &shape {
        Shape::Quads(quads) => ok &= quads.iter().all(|q| annot.add_quad(*q)),
        Shape::Strokes(strokes) => ok &= strokes.iter().all(|s| annot.add_ink_stroke(s)),
        Shape::Box => {}
        Shape::Lines(lines) => {
            for (text, x, baseline) in lines {
                if text.is_empty() {
                    continue;
                }
                let Some(object) = doc.new_text(style.font_size, text) else {
                    ok = false;
                    break;
                };
                ok &= object.set_fill([color[0], color[1], color[2], alpha]);
                object.transform(geometry.text_matrix(*x, *baseline));
                ok &= annot.append(object);
            }
            // Adding text can move the box; put it back where it was worked out to be.
            ok &= annot.set_rect(bounds);
        }
    }
    if !is_text {
        ok &= annot.set_color(false, [color[0], color[1], color[2], alpha]);
    }
    if let Some(fill) = fill.filter(|_| {
        matches!(
            draft.kind,
            AnnotationKind::Rectangle | AnnotationKind::Ellipse
        )
    }) {
        ok &= annot.set_color(true, [fill[0], fill[1], fill[2], alpha]);
    }
    if matches!(
        draft.kind,
        AnnotationKind::Ink | AnnotationKind::Rectangle | AnnotationKind::Ellipse
    ) {
        ok &= annot.set_border_width(style.width);
    }
    if draft.kind == AnnotationKind::Note {
        // PDFium draws every note as the same yellow square; this one shows its colour.
        ok &= annot.set_appearance(&note_icon(bounds, color));
    }
    ok &= annot.set_string("NM", id);
    ok &= annot.set_string("M", &pdf_date_now());
    ok &= annot.set_string(STYLE_KEY, &encode_style(&style));
    ok &= annot.set_string("Contents", &draft.contents);
    if !draft.author.is_empty() {
        ok &= annot.set_string("T", &draft.author);
    }
    ok &= annot.set_printable();
    drop(annot);
    if !ok {
        if let Some(index) = index_of(page, id) {
            page.remove_annotation(index);
        }
        return Err(failed("write the annotation"));
    }
    // Drawing the page makes PDFium build the annotation's appearance, which other
    // readers rely on. One pixel is enough.
    page.render(1, 1, 0.01, 0.0, 0.0);
    get(page, geometry, id)
}

/// Drawing instructions for a note's icon: a small sheet in the note's colour with a
/// darker edge and three lines of "writing".
fn note_icon(at: pdfium::UserRect, color: [u8; 3]) -> String {
    let (x, y, w, h) = (at.left, at.bottom, at.right - at.left, at.top - at.bottom);
    let part = |v: u8, k: f32| f32::from(v) / 255.0 * k;
    let [r, g, b] = color;
    let dark = 0.55;
    let light = (u16::from(r) * 3 + u16::from(g) * 6 + u16::from(b)) / 10 > 150;
    let ink = if light { 0.15 } else { 1.0 };
    let mut out = format!(
        "q {:.3} {:.3} {:.3} rg {:.3} {:.3} {:.3} RG {:.2} w {:.2} {:.2} {:.2} {:.2} re B ",
        part(r, 1.0), part(g, 1.0), part(b, 1.0), part(r, dark), part(g, dark), part(b, dark),
        w * 0.06, x + w * 0.08, y + h * 0.08, w * 0.84, h * 0.84,
    );
    out += &format!("{ink:.2} G {:.2} w ", h * 0.07);
    for (line, reach) in [(0.68, 0.76), (0.5, 0.76), (0.32, 0.56)] {
        out += &format!("{:.2} {:.2} m {:.2} {:.2} l S ", x + w * 0.24, y + h * line, x + w * reach, y + h * line);
    }
    out + "Q"
}

pub fn remove(page: &Page, id: &str) -> Result<()> {
    let index = index_of(page, id).ok_or_else(|| bad("that annotation no longer exists"))?;
    if page.remove_annotation(index) {
        Ok(())
    } else {
        Err(failed("remove the annotation"))
    }
}

/// Changes only the comment text, which needs no redraw.
pub fn set_contents(
    page: &Page,
    geometry: &PageGeometry,
    id: &str,
    contents: &str,
) -> Result<Annotation> {
    let index = index_of(page, id).ok_or_else(|| bad("that annotation no longer exists"))?;
    let annot = page
        .annotation(index)
        .ok_or_else(|| failed("read the annotation"))?;
    if !(annot.set_string("Contents", contents) && annot.set_string("M", &pdf_date_now())) {
        return Err(failed("change the comment"));
    }
    drop(annot);
    get(page, geometry, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_the_way_pdf_expects() {
        assert_eq!(pdf_date(0), "D:19700101000000Z");
        assert_eq!(pdf_date(951_782_400), "D:20000229000000Z");
        assert_eq!(pdf_date(1_798_117_445), "D:20261224130405Z");
    }

    #[test]
    fn styles_survive_a_round_trip() {
        let style = Style {
            color: [1, 2, 255],
            fill: Some([9, 8, 7]),
            opacity: 0.4,
            width: 2.5,
            font_size: 14.0,
            wrap: 120.0,
        };
        let back = decode_style(&encode_style(&style)).unwrap();
        assert_eq!(
            (back.color, back.fill, back.opacity, back.width),
            ([1, 2, 255], Some([9, 8, 7]), 0.4, 2.5)
        );
        assert_eq!((back.font_size, back.wrap), (14.0, 120.0));
        let plain = decode_style(&encode_style(&Style {
            color: [0, 0, 0],
            fill: None,
            opacity: 1.0,
            width: 1.0,
            font_size: 0.0,
            wrap: 0.0,
        }))
        .unwrap();
        assert_eq!(plain.fill, None);
        // Styles written before text boxes existed still read.
        assert_eq!(decode_style("1;#000000;;1;2").unwrap().font_size, 0.0);
        assert!(decode_style("garbage").is_none());
    }

    #[test]
    fn finds_colours_in_someone_elses_appearance() {
        let (stroke, fill) = colors_in_appearance("q 1 0 0 RG 2 w 0 0.5 1 rg 10 10 m 20 20 l S Q");
        assert_eq!(stroke, Some([255, 0, 0]));
        assert_eq!(fill, Some([0, 128, 255]));
        assert_eq!(colors_in_appearance("BT /F1 12 Tf ET"), (None, None));
    }

    #[test]
    fn wraps_text_at_words_and_breaks_overlong_words() {
        // Every character is one unit wide.
        let measure = |s: &str| s.chars().count() as f32;
        assert_eq!(
            wrap_text("one two three", 7.0, &measure),
            ["one two", "three"]
        );
        assert_eq!(wrap_text("a\n\nb", 7.0, &measure), ["a", "", "b"]);
        assert_eq!(
            wrap_text("abcdefghij kl", 4.0, &measure),
            ["abcd", "efgh", "ij", "kl"]
        );
        assert_eq!(
            wrap_text("no limit at all", 0.0, &measure),
            ["no limit at all"]
        );
    }

    #[test]
    fn ids_are_unique() {
        assert_ne!(new_id(), new_id());
    }
}
