//! A Word document that keeps every page as it was laid out.
//!
//! The flowing conversion in `layout` suits letters and reports. A manual set in
//! columns, with tables, drawings and notes in the margin, comes apart when it is made
//! to flow. Here each PDF page becomes one Word page instead: every block of text is a
//! text box standing where it stood, with its lines joined back into paragraphs so it
//! can be edited, and everything that is not text (photos, drawings, ruled lines,
//! shaded bands) lies behind as pictures cut from a drawing of the page without its words.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Seek, Write};

use super::docx::{self, emu, twips};
use super::{Align, Flow, Glyph, PageInput, Paragraph, Run};
use crate::Rect;

/// A run of words on one line with no wide gap in it.
#[derive(Debug, Clone)]
struct Piece {
    x0: f32,
    x1: f32,
    top: f32,
    bottom: f32,
    baseline: f32,
    size: f32,
    runs: Vec<Run>,
}

impl Piece {
    fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

/// A block of text that becomes one text box.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    /// Where the box stands on the page, in points from the top-left corner.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Distance from one line to the next, in points.
    pub pitch: f32,
    pub paragraphs: Vec<Paragraph>,
}

/// A piece of the page that is not text, as a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub png: Vec<u8>,
}

/// One page, ready to be written.
#[derive(Debug, Clone, Default)]
pub struct ExactPage {
    pub width: f32,
    pub height: f32,
    pub boxes: Vec<TextBox>,
    pub pictures: Vec<Backdrop>,
    /// The comments behind sticky notes and other annotations.
    pub comments: Vec<Comment>,
}

/// A comment someone left on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub author: String,
    pub text: String,
}

/// What a page's annotations become in Word. Text typed onto the page is a text box
/// again; a comment behind a note, a highlight or a drawing is a Word comment. The
/// marks themselves (the highlight, the drawing, the note's icon) are in the picture
/// of the page.
pub fn from_annotations(notes: &[crate::Annotation]) -> (Vec<TextBox>, Vec<Comment>) {
    let mut boxes = Vec::new();
    let mut comments = Vec::new();
    for note in notes {
        let draft = &note.draft;
        if draft.contents.trim().is_empty() {
            continue;
        }
        if draft.kind != crate::AnnotationKind::Text {
            comments.push(Comment { author: draft.author.clone(), text: draft.contents.clone() });
            continue;
        }
        let size = draft.font_size.max(1.0);
        let pitch = size * 1.2;
        let color = crate::annotations::parse_color(&draft.color).unwrap_or([0, 0, 0]);
        let paragraphs: Vec<Paragraph> = draft
            .contents
            .lines()
            .map(|line| Paragraph {
                runs: vec![Run { text: line.to_owned(), size, bold: false, italic: false, font: "Helvetica".into(), color }],
                line_height: pitch,
                ..Paragraph::default()
            })
            .collect();
        // The box as it was drawn: its first line stands one type size below its top.
        let b = note.bounds;
        boxes.push(TextBox { x: b.x + 1.0, y: b.y + size - (pitch - size * 0.22), w: b.w + size, h: b.h.max(pitch), pitch, paragraphs });
    }
    (boxes, comments)
}

/// The font's name without the six-letter tag a cut-down copy carries ("ABCDEF+Arial").
pub fn plain_font_name(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// Fonts whose characters are little pictures (a logo, a warning sign, a number in a
/// circle) and not letters. Word has no such font to show them in, so what they draw
/// is left in the picture of the page.
pub fn picture_fonts(pages: &[PageInput]) -> Vec<String> {
    #[derive(Default)]
    struct Seen {
        glyphs: usize,
        odd: usize,
        runs: usize,
    }
    let mut seen: HashMap<&str, Seen> = HashMap::new();
    for page in pages {
        let mut last: Option<&str> = None;
        for g in &page.glyphs {
            if g.generated || g.ch.is_whitespace() {
                last = None;
                continue;
            }
            let name = plain_font_name(&g.font);
            let entry = seen.entry(name).or_default();
            entry.glyphs += 1;
            if g.ch.is_control() || g.ch == '\u{FFFD}' || ('\u{E000}'..='\u{F8FF}').contains(&g.ch) {
                entry.odd += 1;
            }
            if last != Some(name) {
                entry.runs += 1;
            }
            last = Some(name);
        }
    }
    let hints = ["logo", "symbol", "dingbat", "wingding", "webding", "pikto", "picto", "icon", "awesome", "glyph", "emoji"];
    let mut out: Vec<String> = seen
        .into_iter()
        .filter(|(name, s)| {
            let lower = name.to_ascii_lowercase();
            hints.iter().any(|h| lower.contains(h))
                || s.odd * 2 >= s.glyphs
                // A font nobody knows, never used for more than a character or two at a time.
                || (!docx::known_family(name) && s.glyphs as f32 <= s.runs as f32 * 2.5)
        })
        .map(|(name, _)| name.to_owned())
        .collect();
    out.sort();
    out
}

fn same_style(run: &Run, g: &Glyph) -> bool {
    run.bold == g.bold && run.italic == g.italic && (run.size - g.size).abs() < 0.3 && run.font == g.font && run.color == g.color
}

/// The size most of the text is set in.
fn usual_size(runs: &[Run]) -> f32 {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for run in runs {
        *counts.entry((run.size * 2.0).round() as i32).or_default() += run.text.chars().count();
    }
    counts.into_iter().max_by_key(|(size, n)| (*n, *size)).map_or(0.0, |(size, _)| size as f32 / 2.0)
}

/// Groups characters into pieces of lines. A wide gap ends a piece, so the columns of a
/// table and the two halves of a page each stand on their own.
fn pieces_of(glyphs: &[Glyph], skip: &[String]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut current: Option<Piece> = None;
    let mut last: Option<(f32, f32)> = None;
    let mut pending_space = false;
    let finish = |piece: Option<Piece>, out: &mut Vec<Piece>| {
        if let Some(mut piece) = piece {
            if let Some(last) = piece.runs.last_mut() {
                last.text.truncate(last.text.trim_end().len());
            }
            piece.runs.retain(|r| !r.text.is_empty());
            if !piece.runs.is_empty() {
                piece.size = usual_size(&piece.runs);
                out.push(piece);
            }
        }
    };
    for g in glyphs {
        if g.generated || g.ch.is_whitespace() || g.w <= 0.0 {
            if g.ch == '\n' || g.ch == '\r' {
                finish(current.take(), &mut out);
                last = None;
                pending_space = false;
            } else if current.is_some() {
                pending_space = true;
            }
            continue;
        }
        let pictured = skip.iter().any(|name| name == plain_font_name(&g.font));
        if pictured || g.ch == '\u{FFFD}' || g.ch.is_control() {
            // What stays in the picture still takes up room on the line.
            if pictured {
                finish(current.take(), &mut out);
                last = None;
                pending_space = false;
            }
            continue;
        }
        let breaks = match (&current, last) {
            (Some(piece), Some((end, size))) => {
                let tall = size.max(g.size);
                // The number of a list item stands apart from its words, so that each
                // keeps its place.
                let marker = g.x - end > tall * 0.6 && piece.text().chars().count() <= 4 && super::layout::list_marker(&format!("{} x", piece.text())).is_some();
                (g.baseline - piece.baseline).abs() > tall * 0.45 || g.x < end - tall * 1.5 || g.x - end > tall || marker
            }
            _ => false,
        };
        if breaks {
            finish(current.take(), &mut out);
            last = None;
            pending_space = false;
        }
        let piece = current.get_or_insert_with(|| Piece {
            x0: g.x,
            x1: g.x + g.w,
            top: g.top,
            bottom: g.bottom,
            baseline: g.baseline,
            size: g.size,
            runs: Vec::new(),
        });
        // A small figure set high (the 2 of mm²) keeps its meaning as the raised character.
        let raised = g.size < piece.size * 0.8 && g.baseline < piece.baseline - piece.size * 0.15;
        let ch = match g.ch {
            '1' if raised => '¹',
            '2' if raised => '²',
            '3' if raised => '³',
            other => other,
        };
        let raised = raised && ch != g.ch;
        let mut joiner = "";
        if let Some((end, size)) = last {
            if pending_space || g.x - end > size.max(g.size) * 0.28 {
                joiner = " ";
            }
        }
        pending_space = false;
        match piece.runs.last_mut() {
            Some(run) if raised || same_style(run, g) => {
                run.text.push_str(joiner);
                run.text.push(ch);
            }
            _ => {
                if let Some(run) = piece.runs.last_mut() {
                    run.text.push_str(joiner);
                }
                piece.runs.push(Run { text: ch.to_string(), size: g.size, bold: g.bold, italic: g.italic, font: g.font.clone(), color: g.color });
            }
        }
        if g.size > piece.size + 0.3 {
            // A small bullet or raised figure does not say where the line stands.
            piece.size = g.size;
            piece.baseline = g.baseline;
        }
        piece.x0 = piece.x0.min(g.x);
        piece.x1 = piece.x1.max(g.x + g.w);
        piece.top = piece.top.min(g.top);
        piece.bottom = piece.bottom.max(g.bottom);
        last = Some((g.x + g.w, g.size));
    }
    finish(current.take(), &mut out);
    out
}

fn middle(p: &Piece) -> f32 {
    (p.x0 + p.x1) / 2.0
}

/// Whether `next` is the line under the last line of `block`, in the same block of text.
fn follows(block: &[Piece], next: &Piece, rules: &[Rect]) -> bool {
    let prev = block.last().unwrap();
    let size = prev.size.max(next.size);
    if (prev.size - next.size).abs() > 0.6 {
        return false;
    }
    let step = next.baseline - prev.baseline;
    if step <= size * 0.5 || step > size * 1.75 {
        return false;
    }
    // Lines are never closer than the block's own line spacing.
    let pitch = pitch_of(block);
    if block.len() >= 2 && step < pitch - size * 0.2 {
        return false;
    }
    // The two share a stretch of the page's width.
    let shared = prev.x1.min(next.x1) - prev.x0.max(next.x0);
    if shared <= 0.0 {
        return false;
    }
    // A ruled line between them keeps them apart: the rows of a table.
    let ruled = rules.iter().any(|r| {
        r.w > r.h * 3.0 && r.y + r.h / 2.0 > prev.baseline && r.y + r.h / 2.0 < next.top + size * 0.3 && r.x < next.x1.max(prev.x1) && r.x + r.w > next.x0.min(prev.x0)
    });
    if ruled {
        return false;
    }
    let centred = (middle(prev) - middle(next)).abs() < size * 0.5 && block.iter().all(|p| (middle(p) - middle(next)).abs() < size * 0.5);
    let flush_right = (prev.x1 - next.x1).abs() < 1.0 && block.iter().all(|p| (p.x1 - next.x1).abs() < 1.0);
    if centred || flush_right {
        return true;
    }
    if block.len() >= 2 {
        // Lines after the first share a left edge; a new first line may be set in or out.
        let body = block[1..].iter().map(|p| p.x0).fold(f32::MAX, f32::min);
        (next.x0 - body).abs() <= size * 4.0
    } else {
        (next.x0 - prev.x0).abs() <= size * 4.0
    }
}

/// The distance from one line of a block to the next: the smallest there is, since
/// the wider steps are gaps between paragraphs.
fn pitch_of(block: &[Piece]) -> f32 {
    block.windows(2).map(|w| w[1].baseline - w[0].baseline).fold(f32::MAX, f32::min)
}

/// Sorts the pieces of a page into blocks of lines one under the other.
fn blocks_of(mut pieces: Vec<Piece>, rules: &[Rect]) -> Vec<Vec<Piece>> {
    pieces.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x0.total_cmp(&b.x0)));
    let mut blocks: Vec<Vec<Piece>> = Vec::new();
    for piece in pieces {
        let home = blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| follows(block, &piece, rules))
            .min_by(|a, b| (a.1.last().unwrap().x0 - piece.x0).abs().total_cmp(&(b.1.last().unwrap().x0 - piece.x0).abs()))
            .map(|(i, _)| i);
        match home {
            Some(i) => blocks[i].push(piece),
            None => blocks.push(vec![piece]),
        }
    }
    blocks
}

/// Adds the words of the next line to a paragraph, mending a word split by a hyphen.
fn join_runs(runs: &mut Vec<Run>, more: &[Run]) {
    if let (Some(last), Some(first)) = (runs.last_mut(), more.first()) {
        let next_lower = first.text.chars().next().is_some_and(char::is_lowercase);
        let before_hyphen = last.text.chars().rev().nth(1);
        if last.text.ends_with('-') && next_lower && before_hyphen.is_some_and(char::is_lowercase) {
            // A soft hyphen: Word breaks the word here as the page did, and shows no
            // hyphen once the words are edited and the break moves.
            last.text.pop();
            last.text.push('\u{AD}');
        } else if !last.text.ends_with(' ') {
            last.text.push(' ');
        }
    }
    for run in more {
        match runs.last_mut() {
            Some(last) if last.bold == run.bold && last.italic == run.italic && (last.size - run.size).abs() < 0.3 && last.font == run.font && last.color == run.color => {
                last.text.push_str(&run.text)
            }
            _ => runs.push(run.clone()),
        }
    }
}

/// Whether a line is set in a typewriter font: commands and code, where each line is
/// its own and must never run into the next.
fn typewriter(piece: &Piece) -> bool {
    piece.runs.iter().all(|r| {
        let name = r.font.to_ascii_lowercase();
        ["courier", "mono", "consolas", "menlo", "typewriter"].iter().any(|k| name.contains(k))
    })
}

/// Turns a block of lines into a text box holding paragraphs.
fn text_box(block: &[Piece]) -> TextBox {
    let first = &block[0];
    let size = first.size.max(1.0);
    let left = block.iter().map(|p| p.x0).fold(f32::MAX, f32::min);
    let right = block.iter().map(|p| p.x1).fold(f32::MIN, f32::max);
    let pitch = if block.len() >= 2 { pitch_of(block) } else { size * 1.2 };
    let ragged_left = block.iter().any(|p| (p.x0 - first.x0).abs() > size * 0.5);
    let centred = block.len() >= 2 && ragged_left && block.iter().all(|p| (middle(p) - middle(first)).abs() < size * 0.5);
    let flush_right = block.len() >= 2 && ragged_left && !centred && block.iter().all(|p| (p.x1 - first.x1).abs() < 1.0);

    // Lines into paragraphs: a line that stops short ended its paragraph, and so did a
    // line before one that starts further in or out.
    let mut groups: Vec<Vec<&Piece>> = Vec::new();
    for piece in block {
        let joins = match groups.last() {
            None => false,
            // A wider step down is a gap between paragraphs.
            Some(group) if piece.baseline - group.last().unwrap().baseline > pitch + size * 0.15 => false,
            Some(_) if super::layout::list_marker(&piece.text()).is_some() => false,
            Some(group) => {
                let prev = group.last().unwrap();
                let first_word = piece.text().split(' ').next().map_or(0.0, |w| w.chars().count() as f32) * size * 0.5;
                let short = prev.x1 + first_word + size * 0.3 < right;
                let body = if group.len() >= 2 { group[1].x0 } else { piece.x0 };
                let moved = (piece.x0 - body).abs() > size * 0.5;
                if centred || flush_right || typewriter(piece) || typewriter(prev) {
                    // Lines set to the middle or the right each keep their own line:
                    // they are as often the cells of a table as a sentence.
                    false
                } else {
                    // One word on a line of its own proves nothing by reaching the edge:
                    // it is as likely an entry in a column of a table.
                    let text = prev.text();
                    let lone = !text.contains(' ') && !text.ends_with('-');
                    !short && !moved && !lone
                }
            }
        };
        if joins {
            groups.last_mut().unwrap().push(piece);
        } else {
            groups.push(vec![piece]);
        }
    }
    let mut above: Option<f32> = None;
    let paragraphs = groups
        .iter()
        .map(|lines| {
            let space_before = above.map_or(0.0, |b| (lines[0].baseline - b - pitch).max(0.0));
            above = Some(lines.last().unwrap().baseline);
            let mut runs = Vec::new();
            for line in lines {
                join_runs(&mut runs, &line.runs);
            }

            let body = if lines.len() >= 2 { lines[1..].iter().map(|p| p.x0).fold(f32::MAX, f32::min) } else { lines[0].x0 };
            let justified = lines.len() >= 3 && lines[..lines.len() - 1].iter().all(|p| right - p.x1 < 1.5);
            let (align, indent, first_line) = if centred {
                (Align::Center, 0.0, 0.0)
            } else if flush_right {
                (Align::Right, 0.0, 0.0)
            } else {
                let tidy = |v: f32| if v.abs() < 1.0 { 0.0 } else { v };
                (if justified { Align::Justify } else { Align::Left }, tidy(body - left), tidy(lines[0].x0 - body))
            };
            Paragraph { runs, align, indent, first_line, space_before, line_height: pitch, ..Paragraph::default() }
        })
        .collect();

    // A little room to spare, so a font a hair wider in Word does not push a word down;
    // where lines wrap, less than the narrowest word needs, so none is pulled up either.
    let width = right - left;
    let spare = if block.len() == 1 { width * 0.12 + size } else { size * 0.5 };
    let (x, w) = if centred {
        (left - spare, width + spare * 2.0)
    } else if flush_right {
        (left - spare, width + spare)
    } else {
        (left, width + spare)
    };
    // Word sets a line of fixed height with the letters' feet near its bottom.
    let y = first.baseline - (pitch - size * 0.22);
    TextBox { x, y, w, h: block.last().unwrap().baseline - first.baseline + pitch, pitch, paragraphs }
}

/// The text boxes of a page. Characters in the fonts named in `skip` are left out.
pub fn boxes_of(page: &PageInput, skip: &[String]) -> Vec<TextBox> {
    blocks_of(pieces_of(&page.glyphs, skip), &page.rules).iter().map(|b| text_box(b)).collect()
}

/// Paints out the words of a scanned page, so they are not seen twice: once in the
/// picture and once as text.
pub fn blank_text(width: u32, rgba: &mut [u8], scale: f32, boxes: &[TextBox]) {
    let height = rgba.len() as u32 / 4 / width.max(1);
    for b in boxes {
        let x0 = ((b.x * scale).floor().max(0.0) as u32).min(width);
        let x1 = (((b.x + b.w) * scale).ceil().max(0.0) as u32).min(width);
        let y0 = ((b.y * scale).floor().max(0.0) as u32).min(height);
        let y1 = (((b.y + b.h + b.pitch * 0.25) * scale).ceil().max(0.0) as u32).min(height);
        for y in y0..y1 {
            let row = (y * width) as usize * 4;
            rgba[row + x0 as usize * 4..row + x1 as usize * 4].fill(255);
        }
    }
}

/// Cuts a drawing of a page into the pictures that lie behind its text: one for each
/// patch of ink, with the white paper between them left out.
pub fn backdrops(width: u32, height: u32, rgba: &[u8], scale: f32) -> Vec<Backdrop> {
    const CELL: u32 = 8;
    let (cols, rows) = (width.div_ceil(CELL) as usize, height.div_ceil(CELL) as usize);
    if cols == 0 || rows == 0 || rgba.len() < (width * height * 4) as usize {
        return Vec::new();
    }
    let mut ink = vec![false; cols * rows];
    for y in 0..height {
        let row = &rgba[(y * width * 4) as usize..((y + 1) * width * 4) as usize];
        for (x, p) in row.chunks_exact(4).enumerate() {
            if p[0] < 248 || p[1] < 248 || p[2] < 248 {
                ink[(y / CELL) as usize * cols + x / CELL as usize] = true;
            }
        }
    }
    // Patches of touching cells, each as the box around it (in cells, right and bottom
    // edges not included).
    let mut seen = vec![false; cols * rows];
    let mut boxes: Vec<[usize; 4]> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..cols * rows {
        if !ink[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut b = [usize::MAX, usize::MAX, 0, 0];
        while let Some(cell) = stack.pop() {
            let (cx, cy) = (cell % cols, cell / cols);
            b = [b[0].min(cx), b[1].min(cy), b[2].max(cx + 1), b[3].max(cy + 1)];
            for ny in cy.saturating_sub(1)..(cy + 2).min(rows) {
                for nx in cx.saturating_sub(1)..(cx + 2).min(cols) {
                    let n = ny * cols + nx;
                    if ink[n] && !seen[n] {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        boxes.push(b);
    }
    // Boxes that overlap are made one, or the white of one would cover the other.
    loop {
        let mut merged = false;
        let mut i = 0;
        while i < boxes.len() {
            let mut j = i + 1;
            while j < boxes.len() {
                let (a, b) = (boxes[i], boxes[j]);
                if a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3] {
                    boxes[i] = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
                    boxes.swap_remove(j);
                    merged = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !merged {
            break;
        }
    }
    // A page dotted with a great many specks is better kept as one picture.
    if boxes.len() > 80 {
        let all = boxes.iter().fold([usize::MAX, usize::MAX, 0, 0], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        boxes = vec![all];
    }
    boxes.sort_by_key(|b| (b[1], b[0]));
    boxes
        .into_iter()
        .filter_map(|b| {
            let (x0, y0) = (b[0] as u32 * CELL, b[1] as u32 * CELL);
            let (x1, y1) = ((b[2] as u32 * CELL).min(width), (b[3] as u32 * CELL).min(height));
            let (w, h) = (x1 - x0, y1 - y0);
            let mut crop = Vec::with_capacity((w * h * 4) as usize);
            for y in y0..y1 {
                let from = ((y * width + x0) * 4) as usize;
                crop.extend_from_slice(&rgba[from..from + (w * 4) as usize]);
            }
            let png = super::encode_png(w, h, &crop)?;
            Some(Backdrop { x: x0 as f32 / scale, y: y0 as f32 / scale, w: w as f32 / scale, h: h as f32 / scale, png })
        })
        .collect()
}

/// Whether a document is better kept page for page than made to flow: when a good part
/// of its pages have text set side by side (columns, tables, notes beside drawings).
pub fn suits(pages: &[PageInput]) -> bool {
    if pages.iter().any(|p| p.scan) {
        return false;
    }
    let busy = pages
        .iter()
        .filter(|page| {
            let mut pieces = pieces_of(&page.glyphs, &[]);
            pieces.sort_by(|a, b| a.baseline.total_cmp(&b.baseline));
            // Lines that have a neighbour on the same height.
            let shared = pieces.windows(2).filter(|w| (w[0].baseline - w[1].baseline).abs() < 1.0).count();
            shared >= 5
        })
        .count();
    busy >= 1 && busy * 6 >= pages.len()
}

fn paragraph_xml(p: &Paragraph, flow: &Flow, out: &mut String) {
    let _ = write!(out, r#"<w:p><w:pPr><w:spacing w:before="{}" w:after="0" w:line="{}" w:lineRule="exact"/>"#, twips(p.space_before), twips(p.line_height).max(20));
    if p.indent != 0.0 || p.first_line != 0.0 {
        let _ = write!(out, r#"<w:ind w:left="{}""#, twips(p.indent.max(0.0)));
        if p.first_line > 0.0 {
            let _ = write!(out, r#" w:firstLine="{}""#, twips(p.first_line));
        } else if p.first_line < 0.0 {
            let _ = write!(out, r#" w:hanging="{}""#, twips(-p.first_line));
        }
        out.push_str("/>");
    }
    match p.align {
        Align::Left => {}
        Align::Center => out.push_str(r#"<w:jc w:val="center"/>"#),
        Align::Right => out.push_str(r#"<w:jc w:val="right"/>"#),
        Align::Justify => out.push_str(r#"<w:jc w:val="both"/>"#),
    }
    out.push_str("</w:pPr>");
    for run in &p.runs {
        docx::run_xml_with(run, flow, false, true, out);
    }
    out.push_str("</w:p>");
}

const ANCHOR: &str = r#"<wp:simplePos x="0" y="0"/>"#;

fn place(x: f32, y: f32, w: f32, h: f32, out: &mut String) {
    let _ = write!(
        out,
        r#"{ANCHOR}<wp:positionH relativeFrom="page"><wp:posOffset>{}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{}</wp:posOffset></wp:positionV><wp:extent cx="{}" cy="{}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/>"#,
        emu(x),
        emu(y),
        emu(w).max(1),
        emu(h).max(1)
    );
}

fn document_xml(pages: &[ExactPage], flow: &Flow) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>"#,
    );
    let section = |page: &ExactPage| {
        let (w, h) = (twips(page.width), twips(page.height));
        let orient = if w > h { r#" w:orient="landscape""# } else { "" };
        format!(r#"<w:sectPr><w:pgSz w:w="{w}" w:h="{h}"{orient}/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr>"#)
    };
    let (mut id, mut image, mut comment) = (0u32, 0usize, 0usize);
    for (index, page) in pages.iter().enumerate() {
        // Everything on a page hangs from one hairline paragraph at its top.
        out.push_str(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/>"#);
        if index + 1 < pages.len() {
            out.push_str(&section(page));
        }
        out.push_str("</w:pPr>");
        for _ in &page.comments {
            let _ = write!(out, r#"<w:commentRangeStart w:id="{comment}"/><w:r><w:t xml:space="preserve"> </w:t></w:r><w:commentRangeEnd w:id="{comment}"/><w:r><w:commentReference w:id="{comment}"/></w:r>"#);
            comment += 1;
        }
        for picture in &page.pictures {
            id += 1;
            image += 1;
            let _ = write!(out, r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="{id}" behindDoc="1" locked="0" layoutInCell="1" allowOverlap="1">"#);
            place(picture.x, picture.y, picture.w, picture.h, &mut out);
            let (cx, cy) = (emu(picture.w).max(1), emu(picture.h).max(1));
            let _ = write!(
                out,
                r#"<wp:docPr id="{id}" name="Picture {image}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="image{image}.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImage{image}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
            );
        }
        for text in &page.boxes {
            id += 1;
            let _ = write!(out, r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="{}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">"#, 100_000 + id);
            place(text.x, text.y, text.w, text.h, &mut out);
            let (cx, cy) = (emu(text.w).max(1), emu(text.h).max(1));
            let _ = write!(
                out,
                r#"<wp:docPr id="{id}" name="Text {id}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></wps:spPr><wps:txbx><w:txbxContent>"#
            );
            for p in &text.paragraphs {
                paragraph_xml(p, flow, &mut out);
            }
            out.push_str(r#"</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t" anchorCtr="0"><a:spAutoFit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#);
        }
        out.push_str("</w:p>");
    }
    if pages.is_empty() {
        out.push_str("<w:p/>");
    }
    let last = pages.last().map_or_else(|| section(&ExactPage { width: 595.0, height: 842.0, ..ExactPage::default() }), section);
    out.push_str(&last);
    out.push_str("</w:body></w:document>");
    out
}

/// Writes the pages as a .docx file.
pub fn write<W: Write + Seek>(pages: &[ExactPage], title: &str, out: W) -> io::Result<()> {
    // The font and size used most become the document's own, which keeps the file small.
    let mut counts: HashMap<(String, i32), usize> = HashMap::new();
    for run in pages.iter().flat_map(|p| &p.boxes).flat_map(|b| &b.paragraphs).flat_map(|p| &p.runs) {
        *counts.entry((docx::font_family(&run.font), (run.size * 2.0).round() as i32)).or_default() += run.text.len();
    }
    let (body_font, body_size) = counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0))).map_or(("Arial".to_owned(), 11.0), |((font, half), _)| (font, half as f32 / 2.0));
    let flow = Flow { body_size, body_font, ..Flow::default() };
    let pictures: Vec<&[u8]> = pages.iter().flat_map(|p| &p.pictures).map(|p| p.png.as_slice()).collect();
    let mut comments = String::new();
    for (id, c) in pages.iter().flat_map(|p| &p.comments).enumerate() {
        let mut author = String::new();
        docx::escape(if c.author.trim().is_empty() { "Inkwell" } else { c.author.trim() }, &mut author);
        let _ = write!(comments, r#"<w:comment w:id="{id}" w:author="{author}">"#);
        for line in c.text.lines() {
            comments.push_str(r#"<w:p><w:r><w:t xml:space="preserve">"#);
            docx::escape(line, &mut comments);
            comments.push_str("</w:t></w:r></w:p>");
        }
        comments.push_str("</w:comment>");
    }
    let comments = (!comments.is_empty()).then(|| format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{comments}</w:comments>"#));
    docx::write_package(&document_xml(pages, &flow), &docx::plain_styles_xml(&flow), &pictures, comments.as_deref(), title, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, baseline: f32, size: f32) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut at = x;
        for ch in text.chars() {
            let w = size * 0.5;
            out.push(Glyph {
                ch,
                x: at,
                w: if ch == ' ' { 0.0 } else { w },
                top: baseline - size * 0.8,
                bottom: baseline + size * 0.2,
                baseline,
                size,
                bold: false,
                italic: false,
                font: "Helvetica".into(),
                color: [0, 0, 0],
                generated: ch == ' ',
            });
            at += w;
        }
        out.push(Glyph { ch: '\n', generated: true, w: 0.0, ..out[0].clone() });
        out
    }

    fn page(lines: Vec<Vec<Glyph>>) -> PageInput {
        PageInput { width: 595.0, height: 842.0, glyphs: lines.into_iter().flatten().collect(), ..PageInput::default() }
    }

    fn texts(boxes: &[TextBox]) -> Vec<Vec<String>> {
        boxes.iter().map(|b| b.paragraphs.iter().map(Paragraph::text).collect()).collect()
    }

    #[test]
    fn two_columns_become_two_boxes_read_down_each() {
        // The file gives the lines across the page: left, right, left, right.
        let p = page(vec![
            line("The boiler stands on the wall and is", 50.0, 100.0, 10.0),
            line("Check the lead and the plug of the", 320.0, 100.0, 10.0),
            line("fitted with a burner.", 50.0, 112.0, 10.0),
            line("sensor before anything else.", 320.0, 112.0, 10.0),
        ]);
        assert_eq!(
            texts(&boxes_of(&p, &[])),
            vec![vec!["The boiler stands on the wall and is fitted with a burner.".to_owned()], vec!["Check the lead and the plug of the sensor before anything else.".to_owned()]]
        );
    }

    #[test]
    fn a_box_stands_where_its_lines_stood() {
        let p = page(vec![line("One line of words that fills it up", 50.0, 100.0, 10.0), line("and a second line.", 50.0, 112.0, 10.0)]);
        let boxes = boxes_of(&p, &[]);
        assert_eq!(boxes.len(), 1);
        let b = &boxes[0];
        assert_eq!(b.x, 50.0);
        assert!((b.pitch - 12.0).abs() < 0.01);
        assert!((b.h - 24.0).abs() < 0.01);
        // The first line's letters stand on 100: the line is 12 tall, with their feet 2.2 above its bottom.
        assert!((b.y - 90.2).abs() < 0.01, "{}", b.y);
        assert!(b.w >= 170.0 && b.w < 176.0, "{}", b.w);
    }

    #[test]
    fn a_split_word_is_mended_and_a_short_line_ends_its_paragraph() {
        let p = page(vec![
            line("The type plate holds extensive prod-", 50.0, 100.0, 10.0),
            line("uct information for you.", 50.0, 112.0, 10.0),
            line("Stick the label where it is easily", 50.0, 124.0, 10.0),
            line("found again for later use, please.", 50.0, 136.0, 10.0),
        ]);
        assert_eq!(
            texts(&boxes_of(&p, &[])),
            vec![vec!["The type plate holds extensive prod\u{AD}uct information for you.".to_owned(), "Stick the label where it is easily found again for later use, please.".to_owned()]]
        );
    }

    #[test]
    fn single_words_under_each_other_stay_apart() {
        let p = page(vec![line("A", 50.0, 100.0, 10.0), line("A", 50.0, 112.0, 10.0), line("bar", 50.0, 124.0, 10.0)]);
        assert_eq!(texts(&boxes_of(&p, &[])), vec![vec!["A".to_owned(), "A".to_owned(), "bar".to_owned()]]);
    }

    #[test]
    fn lines_of_code_each_keep_their_own_line() {
        let mut lines = vec![line("uv run python -m app.cli create-user --email YOU", 50.0, 100.0, 9.3), line("--name Valentine --role admin and then some more", 50.0, 111.0, 9.3)];
        lines.iter_mut().flatten().for_each(|g| g.font = "Courier".into());
        let boxes = boxes_of(&page(lines), &[]);
        assert_eq!(texts(&boxes), vec![vec!["uv run python -m app.cli create-user --email YOU".to_owned(), "--name Valentine --role admin and then some more".to_owned()]]);
        let mut xml = String::new();
        paragraph_xml(&boxes[0].paragraphs[0], &Flow { body_size: 10.0, body_font: "Arial".into(), ..Flow::default() }, &mut xml);
        // 9.3 point type is set at 9 points, with the lost width given back between letters.
        assert!(xml.contains(r#"<w:spacing w:val="4"/><w:sz w:val="18"/>"#), "{xml}");
    }

    #[test]
    fn the_cells_of_a_table_row_stand_apart() {
        let mut p = page(vec![line("130", 50.0, 100.0, 10.0), line("Stop temperature", 120.0, 100.0, 10.0), line("20 to 200", 50.0, 114.0, 10.0), line("Adjustable", 120.0, 114.0, 10.0)]);
        // Glyphs of one row come without a line break between the cells.
        p.glyphs.retain(|g| g.ch != '\n');
        p.rules = vec![Rect { x: 40.0, y: 104.0, w: 300.0, h: 0.5 }];
        let mut got = texts(&boxes_of(&p, &[]));
        got.sort();
        assert_eq!(got, vec![vec!["130".to_owned()], vec!["20 to 200".to_owned()], vec!["Adjustable".to_owned()], vec!["Stop temperature".to_owned()]]);
    }

    #[test]
    fn little_picture_fonts_are_left_to_the_picture() {
        let mut sign = line("A", 30.0, 100.0, 10.0);
        sign[0].font = "ABCDEF+KreisBuchNormal".into();
        let mut logo = line("VIESSMANN", 300.0, 40.0, 20.0);
        logo.iter_mut().for_each(|g| g.font = "ABCDEF+HouseLogo".into());
        let p = page(vec![logo, sign, line("Type plate with the code", 50.0, 100.0, 10.0)]);
        let skip = picture_fonts(std::slice::from_ref(&p));
        assert_eq!(skip, vec!["HouseLogo".to_owned(), "KreisBuchNormal".to_owned()]);
        assert_eq!(texts(&boxes_of(&p, &skip)), vec![vec!["Type plate with the code".to_owned()]]);
    }

    #[test]
    fn ink_is_cut_into_separate_pictures() {
        let (w, h) = (200u32, 120u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].fill(0);
                }
            }
        };
        fill(10, 10, 50, 40);
        fill(120, 60, 180, 100);
        let got = backdrops(w, h, &rgba, 2.0);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].x, got[0].y, got[0].w, got[0].h), (4.0, 4.0, 24.0, 16.0));
        assert_eq!((got[1].x, got[1].y, got[1].w, got[1].h), (60.0, 28.0, 32.0, 24.0));
        assert!(backdrops(w, h, &vec![255u8; (w * h * 4) as usize], 2.0).is_empty());
    }

    #[test]
    fn writes_boxes_and_pictures_onto_their_pages() {
        let p = page(vec![line("Hello there", 50.0, 100.0, 10.0)]);
        let png = super::super::encode_png(1, 1, &[0, 0, 0, 255]).unwrap();
        let pages = vec![
            ExactPage { width: 595.0, height: 842.0, boxes: boxes_of(&p, &[]), pictures: vec![Backdrop { x: 10.0, y: 20.0, w: 30.0, h: 40.0, png }], comments: vec![Comment { author: String::new(), text: "Check this".into() }] },
            ExactPage { width: 842.0, height: 595.0, ..ExactPage::default() },
        ];
        let xml = document_xml(&pages, &Flow { body_size: 10.0, body_font: "Arial".into(), ..Flow::default() });
        assert!(xml.contains("Hello there"));
        let mut soft = String::new();
        docx::run_xml(&Run { text: "prod\u{AD}uct".into(), size: 10.0, bold: false, italic: false, font: "Arial".into(), color: [0, 0, 0] }, &Flow { body_size: 10.0, body_font: "Arial".into(), ..Flow::default() }, false, &mut soft);
        assert!(soft.contains(r#"prod</w:t><w:softHyphen/><w:t xml:space="preserve">uct"#), "{soft}");
        assert!(xml.contains(r#"<wp:posOffset>635000</wp:posOffset>"#), "the box is 50 points in");
        assert!(xml.contains(r#"behindDoc="1""#));
        assert_eq!(xml.matches("<w:sectPr>").count(), 2);
        assert!(xml.contains(r#"w:orient="landscape""#));
        let mut file = io::Cursor::new(Vec::new());
        write(&pages, "T", &mut file).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        assert!(zip.by_name("word/media/image1.png").is_ok());
        assert!(xml.contains(r#"<w:commentReference w:id="0"/>"#));
        let mut comments = String::new();
        io::Read::read_to_string(&mut zip.by_name("word/comments.xml").unwrap(), &mut comments).unwrap();
        assert!(comments.contains(r#"w:author="Inkwell""#) && comments.contains("Check this"), "{comments}");
    }
}
