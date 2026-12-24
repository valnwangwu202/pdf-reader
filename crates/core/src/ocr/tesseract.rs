//! Reading by way of the Tesseract program, where it is installed.

use std::process::Command;

use super::{GrayImage, Line, Word};
use crate::{Error, Result};

pub fn unavailable() -> Option<String> {
    match Command::new("tesseract").arg("--version").output() {
        Ok(out) if out.status.success() => None,
        _ => Some("reading scanned pages needs the free Tesseract program, which is not installed on this computer".into()),
    }
}

pub fn recognise(image: &GrayImage) -> Result<Vec<Line>> {
    let io = |e: std::io::Error| Error::Io(format!("reading the page: {e}"));
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = std::env::temp_dir().join(format!("pdf-reader-ocr-{}-{n}.pgm", std::process::id()));
    // PGM: a header line, then the grey bytes as they are.
    let mut data = format!("P5\n{} {}\n255\n", image.width, image.height).into_bytes();
    data.extend_from_slice(&image.pixels);
    std::fs::write(&file, data).map_err(io)?;
    let out = Command::new("tesseract").arg(&file).arg("stdout").args(["--psm", "3", "tsv"]).output();
    let _ = std::fs::remove_file(&file);
    let out = out.map_err(io)?;
    if !out.status.success() {
        return Err(Error::Engine(format!("the page could not be read: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(parse_tsv(&String::from_utf8_lossy(&out.stdout)))
}

/// Tesseract's table: one row per block, paragraph, line and word; words are level 5.
fn parse_tsv(tsv: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut current: Option<(u32, u32, u32)> = None;
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.splitn(12, '\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let num = |i: usize| cols[i].parse::<f32>().unwrap_or(0.0);
        let text = cols[11].trim();
        // Low confidence is mostly specks and bits of pictures taken for letters.
        if text.is_empty() || num(10) < 30.0 {
            continue;
        }
        let key = (num(2) as u32, num(3) as u32, num(4) as u32);
        if current != Some(key) {
            current = Some(key);
            lines.push(Line::default());
        }
        lines.last_mut().unwrap().words.push(Word { text: text.to_owned(), x: num(6), y: num(7), w: num(8), h: num(9) });
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tesseracts_table_into_lines_of_words() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   1\t1\t0\t0\t0\t0\t0\t0\t1700\t2200\t-1\t\n\
                   4\t1\t1\t1\t1\t0\t100\t200\t500\t40\t-1\t\n\
                   5\t1\t1\t1\t1\t1\t100\t200\t120\t40\t96.5\tTenancy\n\
                   5\t1\t1\t1\t1\t2\t240\t200\t160\t40\t91.0\tAgreement\n\
                   5\t1\t1\t1\t1\t3\t420\t205\t30\t30\t12.0\t~~\n\
                   5\t1\t1\t1\t2\t1\t100\t260\t80\t38\t88.0\tMade\n\
                   5\t1\t2\t1\t1\t1\t100\t400\t60\t38\t90.0\ta\tb\n";
        let lines = parse_tsv(tsv);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["Tenancy", "Agreement"], "the speck is dropped");
        assert_eq!(lines[0].words[1], Word { text: "Agreement".into(), x: 240.0, y: 200.0, w: 160.0, h: 40.0 });
        assert_eq!(lines[1].words[0].text, "Made");
        assert_eq!(lines[2].words[0].text, "a\tb", "text is the last column, whatever it holds");
    }
}
