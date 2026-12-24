//! Reading by way of the text reader built into Windows (Windows.Media.Ocr). It works
//! offline, comes with Windows 10 and 11, and reads the languages set up on the PC.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use super::{GrayImage, Line, Word};
use crate::{Error, Result};

fn engine() -> std::result::Result<OcrEngine, String> {
    OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| "Windows has no text reader for the languages set up on this PC; add a language pack with text recognition in Windows Settings, under Time & language".to_owned())
}

pub fn unavailable() -> Option<String> {
    engine().err()
}

pub fn recognise(image: &GrayImage) -> Result<Vec<Line>> {
    let failed = |e: windows::core::Error| Error::Engine(format!("the page could not be read: {e}"));
    let engine = engine().map_err(Error::BadRequest)?;

    // Windows takes pictures up to a limit on each side; a larger one is halved until it fits.
    let limit = OcrEngine::MaxImageDimension().map_err(failed)?.max(64);
    let mut step = 1u32;
    while image.width / step > limit || image.height / step > limit {
        step *= 2;
    }
    let (w, h) = (image.width / step, image.height / step);
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let row = (y * step) as usize * image.width as usize;
        for x in 0..w {
            let v = image.pixels[row + (x * step) as usize];
            bgra.extend_from_slice(&[v, v, v, 255]);
        }
    }

    let writer = DataWriter::new().map_err(failed)?;
    writer.WriteBytes(&bgra).map_err(failed)?;
    let buffer = writer.DetachBuffer().map_err(failed)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w as i32, h as i32).map_err(failed)?;
    let result = engine.RecognizeAsync(&bitmap).map_err(failed)?.get().map_err(failed)?;

    let mut lines = Vec::new();
    for line in result.Lines().map_err(failed)? {
        let mut words = Vec::new();
        for word in line.Words().map_err(failed)? {
            let text = word.Text().map_err(failed)?.to_string_lossy();
            let r = word.BoundingRect().map_err(failed)?;
            if text.trim().is_empty() || r.Width <= 0.0 || r.Height <= 0.0 {
                continue;
            }
            let k = step as f32;
            words.push(Word { text, x: r.X * k, y: r.Y * k, w: r.Width * k, h: r.Height * k });
        }
        if !words.is_empty() {
            lines.push(Line { words });
        }
    }
    Ok(lines)
}
