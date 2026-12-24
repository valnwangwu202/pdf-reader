//! Editing the page's own text: grouping what PDFium reports into lines a person
//! would recognise, and working out which characters each stored font can draw.

use std::collections::{HashMap, HashSet};

use crate::convert::docx::font_family;
use crate::geometry::PageGeometry;
use crate::pdfium::{Document, TextPiece};
use crate::types::{Rect, TextLine};

/// For each font stored in the file (told apart by name and size of its font program),
/// the characters it is known to draw.
pub type FontChars = HashMap<(String, usize), HashSet<char>>;

/// A line offered for editing, and the pieces of text it is made of (indexes into the
/// list it was built from).
pub struct Line {
    pub line: TextLine,
    /// The text with the spaces at its ends, which keep it apart from its neighbours.
    pub raw: String,
    pub pieces: Vec<usize>,
    /// The pieces after it on the same visual line.
    pub followers: Vec<usize>,
    /// The pieces of a bullet mark that opens this visual line, when this is the text
    /// right after it: deleting the text takes the bullet with it.
    pub bullet: Vec<usize>,
}

/// How a line is set on the page, which decides the edge that stays put when its words change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// Begins at a fixed place; the usual case.
    Left,
    /// Centred: both ends move.
    Middle,
    /// Ends at a fixed place, like an address block at the right of a letter.
    Right,
}

/// Works out how line `target` is set, from the other lines on its page (`page_w` is
/// the page's width). Only a line with clear evidence is called anything but `Left`.
pub fn setting(lines: &[Line], target: usize, page_w: f32) -> Setting {
    const NEAR: f32 = 1.5;
    let near = |a: f32, b: f32| (a - b).abs() < NEAR;
    let t = &lines[target].line;
    let (left, middle, right) = (t.rect.x, t.rect.x + t.rect.w / 2.0, t.rect.x + t.rect.w);
    let mut others = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if i == target || l.line.text.trim().is_empty() {
            continue;
        }
        // Something else on the same row: the line is part of a table or columns.
        if (l.line.baseline - t.baseline).abs() < t.size.max(l.line.size) * 0.5 {
            return Setting::Left;
        }
        // A line of the very same width shares every edge and so says nothing.
        if !(near(l.line.rect.x, left) && near(l.line.rect.x + l.line.rect.w, right)) {
            others.push(&l.line.rect);
        }
    }
    if others.iter().any(|r| near(r.x, left)) {
        return Setting::Left;
    }
    if near(middle, page_w / 2.0) || others.iter().any(|r| near(r.x + r.w / 2.0, middle)) {
        return Setting::Middle;
    }
    // A first line set in from the margin also ends where its paragraph does, but it
    // is nearly as wide as the page's widest line; a line set to the right is short.
    let widest = others.iter().map(|r| r.w).fold(0.0, f32::max);
    if t.rect.w < widest * 0.6 && others.iter().any(|r| near(r.x + r.w, right)) {
        return Setting::Right;
    }
    Setting::Left
}

/// Fonts stored in a PDF usually hold only the letters the document uses. Setting a
/// letter the font lacks draws a blank or, worse, a different letter, so the safe set
/// is exactly the characters already drawn in that font somewhere in the document.
pub fn font_chars(document: &Document, page_count: u32) -> FontChars {
    let mut all = FontChars::new();
    // Plenty for any font to show its letters, without stalling on a huge file.
    for index in 0..page_count.min(300) {
        let Some(page) = document.load_page(index) else { continue };
        for piece in page.text_pieces() {
            all.entry((piece.font.clone(), piece.font_bytes)).or_default().extend(piece.drawn.chars());
        }
    }
    all
}

/// Typed text made safe to set: one line, no control characters.
pub fn clean(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' || c == '\u{A0}' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    flat.trim().to_owned()
}

/// The everyday name of a font as the file names it, matched to an installed font's
/// spelling where there is one.
fn family_of(pdf_name: &str) -> String {
    let guess = font_family(pdf_name);
    let bare = pdf_name.split_once('+').map_or(pdf_name, |(_, rest)| rest);
    crate::fonts::installed_family(bare).or_else(|| crate::fonts::installed_family(&guess)).unwrap_or(guess)
}

pub fn is_bold(piece: &TextPiece) -> bool {
    let name = piece.font.to_ascii_lowercase();
    (600..=900).contains(&piece.weight) || piece.flags & 0x40000 != 0 || name.contains("bold") || name.contains("black") || name.contains("heavy") || piece.stroke > piece.nominal * 0.015
}

/// How far the letters lean: 0 for upright, about 0.2 for a slant made by leaning them.
pub fn lean(matrix: &[f32; 6]) -> f32 {
    let [a, b, c, d, ..] = *matrix;
    let along = a * a + b * b;
    let up = (a * d - b * c).abs();
    if along > 0.0 && up > 0.0 { (a * c + b * d) / up } else { 0.0 }
}

/// The matrix with its letters leaning by `lean` (0 stands them upright).
pub fn with_lean(matrix: [f32; 6], lean_to: f32) -> [f32; 6] {
    let [a, b, c, d, e, f] = matrix;
    let along = a * a + b * b;
    if along <= 0.0 {
        return matrix;
    }
    // Take out whatever lean there is, then add the one asked for.
    let k = (a * c + b * d) / along;
    let (uc, ud) = (c - a * k, d - b * k);
    let up = (a * ud - b * uc).abs() / along;
    [a, b, uc + a * lean_to * up, ud + b * lean_to * up, e, f]
}

pub fn is_italic(piece: &TextPiece) -> bool {
    let name = piece.font.to_ascii_lowercase();
    piece.flags & 0x40 != 0 || name.contains("italic") || name.contains("oblique") || lean(&piece.matrix) > 0.1
}

/// How far along its own writing direction a piece reaches, in user space.
pub fn reach(piece: &TextPiece) -> f32 {
    let (dx, dy) = direction(piece);
    let r = &piece.rect;
    [(r.left, r.bottom), (r.left, r.top), (r.right, r.bottom), (r.right, r.top)].iter().map(|(x, y)| x * dx + y * dy).fold(f32::MIN, f32::max)
}

/// The direction the piece's text runs in, in user space, as a unit vector.
pub fn direction(piece: &TextPiece) -> (f32, f32) {
    let (a, b) = (piece.matrix[0], piece.matrix[1]);
    let len = (a * a + b * b).sqrt();
    if len > 0.0 { (a / len, b / len) } else { (1.0, 0.0) }
}

/// Groups the page's text objects into the stretches offered for editing: neighbours
/// on one baseline in one font, size and colour, with no wide gap between them. A
/// change of font (a bold word, a bullet) or a wide gap (columns, a table) starts a
/// new stretch, so each keeps its look and can be edited without disturbing the rest.
pub fn lines(pieces: &[TextPiece], geometry: &PageGeometry) -> Vec<Line> {
    struct Open {
        pieces: Vec<usize>,
        rect: Rect,
        baseline: f32,
        text: String,
        editable: bool,
        bullet: Vec<usize>,
    }
    let mut out: Vec<Line> = Vec::new();
    let mut open: Option<Open> = None;

    let close = |open: Option<Open>, out: &mut Vec<Line>| {
        let Some(o) = open else { return };
        if o.text.trim().is_empty() {
            return;
        }
        let first = &pieces[o.pieces[0]];
        let [r, g, b] = first.color;
        // Symbol fonts keep their shapes in a private range; such text cannot be typed.
        let symbols = o.text.chars().all(|c| c.is_whitespace() || ('\u{E000}'..='\u{F8FF}').contains(&c));
        // Text the file gives no readable letters for would only show as nonsense.
        let garbled = o.text.chars().any(|c| c.is_control() || c == '\u{FFFD}');
        out.push(Line {
            line: TextLine {
                rect: o.rect,
                baseline: o.baseline,
                text: o.text.trim().to_owned(),
                font: family_of(&first.font),
                size: (first.size * 10.0).round() / 10.0,
                bold: is_bold(first),
                italic: is_italic(first),
                color: format!("#{r:02x}{g:02x}{b:02x}"),
                editable: o.editable && !symbols && !garbled,
            },
            raw: o.text,
            pieces: o.pieces,
            followers: Vec::new(),
            bullet: o.bullet,
        });
    };

    // Where the current visual line began in `out`, and its last piece's place.
    let mut row_start = 0;
    let mut row_end: Option<(f32, f32)> = None;
    for (index, piece) in pieces.iter().enumerate() {
        if piece.text.trim().is_empty() || piece.rect.right <= piece.rect.left {
            continue;
        }
        let rect = geometry.rect_to_view(&piece.rect);
        // Upright on the page as shown: the text direction, turned with the page, runs to the right.
        let (ax, baseline) = geometry.to_view(piece.origin.0, piece.origin.1);
        let (bx, by) = geometry.to_view(piece.origin.0 + piece.matrix[0], piece.origin.1 + piece.matrix[1]);
        let upright = bx > ax && (by - baseline).abs() < (bx - ax) * 0.02;
        let editable = piece.top_level && !piece.invisible && upright && piece.size > 0.5;

        let near = |right: f32, base: f32| {
            let gap = rect.x - right;
            (baseline - base).abs() < piece.size * 0.3 && gap > -piece.size * 0.5 && gap < piece.size * 2.5
        };
        let same_row = row_end.is_some_and(|(right, base)| near(right, base));
        let joins = same_row
            && open.as_ref().is_some_and(|o| {
                let first = &pieces[o.pieces[0]];
                first.font == piece.font && first.font_bytes == piece.font_bytes && (first.size - piece.size).abs() < 0.05 && first.color == piece.color
            });
        if !joins {
            close(open.take(), &mut out);
        }
        if !same_row {
            row_start = out.len();
        }
        let after_bullet = open.is_none() && same_row && out.len() == row_start + 1 && !out[row_start].line.editable && out[row_start].line.text.chars().count() <= 2;
        let bullet = if after_bullet { out[row_start].pieces.clone() } else { Vec::new() };
        // Everything earlier on this visual line moves along when its words change length.
        for earlier in &mut out[row_start..] {
            earlier.followers.push(index);
        }
        row_end = Some((rect.x + rect.w, baseline));
        match &mut open {
            Some(o) => {
                let gap = rect.x - (o.rect.x + o.rect.w);
                if gap > piece.size * 0.2 && !o.text.ends_with(' ') && !piece.text.starts_with(' ') {
                    o.text.push(' ');
                }
                o.text.push_str(&piece.text);
                let right = (o.rect.x + o.rect.w).max(rect.x + rect.w);
                let bottom = (o.rect.y + o.rect.h).max(rect.y + rect.h);
                o.rect.x = o.rect.x.min(rect.x);
                o.rect.y = o.rect.y.min(rect.y);
                o.rect.w = right - o.rect.x;
                o.rect.h = bottom - o.rect.y;
                o.editable &= editable;
                o.pieces.push(index);
            }
            None => open = Some(Open { pieces: vec![index], rect, baseline, text: piece.text.clone(), editable, bullet }),
        }
    }
    close(open.take(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_can_be_leaned_and_stood_up_again() {
        let upright = [12.0, 0.0, 0.0, 12.0, 50.0, 700.0];
        assert_eq!(lean(&upright), 0.0);
        let leaning = with_lean(upright, 0.2);
        assert!((lean(&leaning) - 0.2).abs() < 1e-5);
        assert_eq!((leaning[0], leaning[1], leaning[4], leaning[5]), (12.0, 0.0, 50.0, 700.0), "the baseline does not move");
        let back = with_lean(leaning, 0.0);
        assert!((back[2]).abs() < 1e-5 && (back[3] - 12.0).abs() < 1e-5);
        // The same on a page turned a quarter: text running up the sheet.
        let turned = [0.0, 10.0, -10.0, 0.0, 300.0, 40.0];
        assert!(lean(&turned).abs() < 1e-6);
        assert!((lean(&with_lean(turned, 0.2)) - 0.2).abs() < 1e-5);
    }

    #[test]
    fn typed_text_is_flattened_to_one_clean_line() {
        assert_eq!(clean("two\nlines\tand a tab  "), "two lines and a tab");
        assert_eq!(clean("bell\u{7}gone"), "bellgone");
        assert_eq!(clean("   "), "");
        assert_eq!(clean("  padded "), "padded");
    }
}
