//! Turning a PDF into an editable Word document.
//!
//! A PDF only records where each character sits on the page. `layout` works backwards
//! from those positions to lines, paragraphs, headings and lists; `docx` writes the
//! result as a .docx file. Neither part touches PDFium, so both are tested on their own.

pub mod docx;
pub mod exact;
pub mod layout;

/// One character from the page, in view space (points, origin at the top-left corner).
#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    pub ch: char,
    /// Left edge and width of the character's box.
    pub x: f32,
    pub w: f32,
    /// Top and bottom of the character's box.
    pub top: f32,
    pub bottom: f32,
    /// Height of the line the character stands on.
    pub baseline: f32,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub font: String,
    pub color: [u8; 3],
    /// A space or line break PDFium inferred; it has no box.
    pub generated: bool,
}

/// What was read from one page.
#[derive(Debug, Clone, Default)]
pub struct PageInput {
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    pub images: Vec<Picture>,
    /// Straight ruled lines (table borders mostly), each as the thin box it covers.
    pub rules: Vec<crate::Rect>,
    /// A scanned page whose words have been read: a picture with the words set
    /// invisibly over it.
    pub scan: bool,
}

/// A picture on a page, already encoded as PNG.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub png: Vec<u8>,
    /// Where it sits on the page, in view space.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A stretch of text set one way.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub font: String,
    pub color: [u8; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Paragraph {
    pub runs: Vec<Run>,
    /// 1 to 3 for a heading, 0 for ordinary text.
    pub heading: u8,
    pub align: Align,
    /// Distance of the paragraph from the left margin, in points.
    pub indent: f32,
    /// Extra indent of the first line; negative for a hanging first line (lists).
    pub first_line: f32,
    pub space_before: f32,
    /// Distance between baselines, in points; 0 leaves it to Word.
    pub line_height: f32,
    pub page_break_before: bool,
    /// Tab stops, in points from the left margin, for a line set out in columns.
    pub tabs: Vec<f32>,
}

impl Paragraph {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

/// A table: ruled rows and columns with text in the cells.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    /// Distance of its left edge from the left margin, in points.
    pub indent: f32,
    /// Width of each column, in points.
    pub columns: Vec<f32>,
    /// Row by row, the cells from left to right. The spans of a row add up to the
    /// number of columns.
    pub rows: Vec<Vec<Cell>>,
    /// The height of each row as ruled, in points.
    pub row_heights: Vec<f32>,
    pub page_break_before: bool,
}

/// One cell of a table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    pub paragraphs: Vec<Paragraph>,
    /// How many columns it reaches across; 1 for an ordinary cell.
    pub span: usize,
}

impl Cell {
    pub fn text(&self) -> String {
        self.paragraphs.iter().map(Paragraph::text).collect::<Vec<_>>().join("|")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Table(Table),
    Paragraph(Paragraph),
    Picture {
        picture: Picture,
        page_break_before: bool,
    },
}

/// A whole document, ready to be written out.
#[derive(Debug, Clone, Default)]
pub struct Flow {
    pub page_width: f32,
    pub page_height: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    pub margin_top: f32,
    pub margin_bottom: f32,
    /// The size and font most of the text is set in.
    pub body_size: f32,
    pub body_font: String,
    pub blocks: Vec<Block>,
}

/// Encodes RGBA pixels as a PNG file.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    // Drop the alpha channel when nothing is see-through: smaller files, and no surprises in Word.
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    encoder.set_depth(png::BitDepth::Eight);
    if opaque {
        encoder.set_color(png::ColorType::Rgb);
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    } else {
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// False when most of the "text" is control codes: the file draws the right shapes but
/// does not say which letters they are. Only reading the page as a picture (OCR) helps then.
pub fn readable(pages: &[PageInput]) -> bool {
    let real = || {
        pages
            .iter()
            .flat_map(|p| &p.glyphs)
            .filter(|g| !g.generated)
    };
    let total = real().count();
    let junk = real()
        .filter(|g| {
            g.ch.is_control() || g.ch == '\u{FFFD}' || ('\u{E000}'..='\u{F8FF}').contains(&g.ch)
        })
        .count();
    total == 0 || junk * 4 < total
}

/// How a Word file is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WordLayout {
    /// Whichever of the two suits the document.
    #[default]
    Auto,
    /// One run of text from start to finish, as if typed in Word: best for letters and reports.
    Flowing,
    /// Every page as it was: text in boxes where it stood, drawings behind. Best for
    /// manuals, forms and anything set in columns.
    Exact,
}

/// Pixels to the point for the pictures behind the text of an exact page (150 to the inch).
const BACKDROP_SCALE: f32 = 150.0 / 72.0;

/// Converts an open document to a Word file at `path`. `progress` is told how many
/// pages are done; conversion stops early if `cancel` is set.
pub fn export_docx(
    engine: &crate::Engine,
    doc: crate::DocId,
    page_count: u32,
    title: &str,
    path: &std::path::Path,
    layout: WordLayout,
    cancel: &crate::CancelToken,
    mut progress: impl FnMut(u32),
) -> crate::Result<()> {
    use crate::Error;
    let stopped = || if cancel.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) };
    let mut pages = Vec::with_capacity(page_count as usize);
    for page in 0..page_count {
        stopped()?;
        pages.push(engine.page_content(doc, page)?);
        if layout == WordLayout::Flowing {
            progress(page + 1);
        }
    }
    if !readable(&pages) {
        return Err(Error::BadRequest(
            "the text in this PDF is stored in a way that cannot be read back as letters, so it cannot be converted yet".into(),
        ));
    }
    enum Made {
        Flow(Flow),
        Exact(Vec<exact::ExactPage>),
    }
    let exact = match layout {
        WordLayout::Auto => exact::suits(&pages),
        WordLayout::Flowing => false,
        WordLayout::Exact => true,
    };
    let made = if exact {
        // The pages are drawn without their words on a copy, so the open document is
        // never changed.
        let skip = exact::picture_fonts(&pages);
        let (copy, file) = engine.scratch_copy(doc)?;
        let drawn = (|| {
            let mut out = Vec::with_capacity(pages.len());
            for (index, page) in pages.iter().enumerate() {
                stopped()?;
                let mut boxes = exact::boxes_of(page, &skip);
                let (w, h, mut rgba, notes) = engine.page_backdrop(copy, index as u32, BACKDROP_SCALE, skip.clone())?;
                if page.scan {
                    exact::blank_text(w, &mut rgba, BACKDROP_SCALE, &boxes);
                }
                let pictures = exact::backdrops(w, h, &rgba, BACKDROP_SCALE);
                let (typed, comments) = exact::from_annotations(&notes);
                boxes.extend(typed);
                out.push(exact::ExactPage { width: page.width, height: page.height, boxes, pictures, comments });
                progress(index as u32 + 1);
            }
            Ok(out)
        })();
        let _ = engine.close(copy);
        let _ = std::fs::remove_file(&file);
        Made::Exact(drawn?)
    } else {
        if layout != WordLayout::Flowing {
            for page in 0..page_count {
                stopped()?;
                progress(page + 1);
            }
        }
        Made::Flow(layout::analyse(&pages))
    };
    drop(pages);
    let io = |e: std::io::Error| Error::Io(format!("{}: {e}", path.display()));
    let name = path
        .file_name()
        .ok_or_else(|| Error::BadRequest("the save location is not a file".into()))?;
    // Written beside the target first, so a failure never leaves half a file behind.
    let temp = path.with_file_name(format!(
        ".{}.{}.saving",
        name.to_string_lossy(),
        std::process::id()
    ));
    let written = std::fs::File::create(&temp).map_err(io).and_then(|file| {
        let mut out = std::io::BufWriter::new(file);
        match &made {
            Made::Flow(flow) => docx::write(flow, title, &mut out),
            Made::Exact(pages) => exact::write(pages, title, &mut out),
        }
        .map_err(io)?;
        std::io::Write::flush(&mut out).map_err(io)
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&temp, path).map_err(io)) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    Ok(())
}
