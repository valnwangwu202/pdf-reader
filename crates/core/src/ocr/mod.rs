//! Reading the words off scanned pages (OCR), so they can be searched, selected,
//! copied and converted. The reading itself is done by the text reader built into
//! Windows; elsewhere by the Tesseract program if it is installed. Either way the
//! page never leaves the computer.

#[cfg(not(windows))]
mod tesseract;
#[cfg(windows)]
mod windows;

use crate::{CancelToken, DocId, Engine, Error, Result};

/// A page as a grey picture, one byte per pixel, rows from the top.
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A word found in a picture; the box is in pixels from the top left.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The words of one line of text, left to right.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line {
    pub words: Vec<Word>,
}

/// A line of words to set invisibly on a page; places are in view space (points).
#[derive(Debug, Clone, PartialEq)]
pub struct HiddenLine {
    /// Height of the line the letters stand on.
    pub baseline: f32,
    pub size: f32,
    /// Each word with its left edge and width.
    pub words: Vec<(String, f32, f32)>,
}

/// What a run of reading did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Pages that were pictures of text and are now readable.
    pub pages_read: u32,
    pub words: u32,
}

/// Says in plain words why pages cannot be read on this computer, if they cannot.
pub fn unavailable() -> Option<String> {
    #[cfg(windows)]
    return windows::unavailable();
    #[cfg(not(windows))]
    return tesseract::unavailable();
}

/// Finds the words in a picture of a page.
pub fn recognise(image: &GrayImage) -> Result<Vec<Line>> {
    #[cfg(windows)]
    return windows::recognise(image);
    #[cfg(not(windows))]
    return tesseract::recognise(image);
}

/// Turns what was found in the picture into lines to set on the page. `scale` is
/// pixels per point.
pub fn to_hidden(lines: &[Line], scale: f32) -> Vec<HiddenLine> {
    lines
        .iter()
        .filter(|line| !line.words.is_empty())
        .map(|line| {
            let top = line.words.iter().map(|w| w.y).fold(f32::MAX, f32::min);
            let bottom = line.words.iter().map(|w| w.y + w.h).fold(f32::MIN, f32::max);
            // A line's box runs from the top of its tall letters to the bottom of its
            // tails, which is about the size of the type.
            let size = ((bottom - top) / scale).clamp(3.0, 144.0);
            HiddenLine {
                baseline: bottom / scale - size * 0.22,
                size,
                words: line.words.iter().map(|w| (w.text.clone(), w.x / scale, w.w / scale)).collect(),
            }
        })
        .collect()
}

/// Reads every scanned page of a document and sets its words on it, invisibly.
/// Pages that already have text are left alone. Nothing is written until `save`.
pub fn run(engine: &Engine, doc: DocId, page_count: u32, cancel: &CancelToken, mut progress: impl FnMut(u32)) -> Result<Summary> {
    if let Some(why) = unavailable() {
        return Err(Error::BadRequest(why));
    }
    let mut summary = Summary::default();
    for page in 0..page_count {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some((image, scale)) = engine.scan_picture(doc, page)? {
            let lines = recognise(&image)?;
            let hidden = to_hidden(&lines, scale);
            let words = engine.add_hidden_text(doc, page, hidden)?;
            if words > 0 {
                summary.pages_read += 1;
                summary.words += words;
            }
        }
        progress(page + 1);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_found_in_a_picture_become_lines_on_the_page() {
        let word = |text: &str, x: f32, y: f32, w: f32, h: f32| Word { text: text.into(), x, y, w, h };
        let lines = vec![Line { words: vec![word("Hello", 300.0, 600.0, 150.0, 40.0), word("pig", 480.0, 612.0, 90.0, 40.0)] }, Line::default()];
        // 300 pixels to the inch is 300/72 pixels to the point.
        let hidden = to_hidden(&lines, 300.0 / 72.0);
        assert_eq!(hidden.len(), 1, "an empty line sets nothing");
        let line = &hidden[0];
        assert!((line.size - 52.0 * 72.0 / 300.0).abs() < 0.01, "the type is as tall as the line: {}", line.size);
        let bottom = 652.0 * 72.0 / 300.0;
        assert!(line.baseline < bottom && line.baseline > bottom - line.size * 0.3, "tails hang below the baseline");
        assert_eq!(line.words[0], ("Hello".to_owned(), 72.0, 36.0));
        assert_eq!(line.words[1].0, "pig");
    }
}
