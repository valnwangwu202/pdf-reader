//! Writing a `Flow` as a Word document (.docx): a zip of a few XML files.

use std::fmt::Write as _;
use std::io::{self, Seek, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{Align, Block, Flow, Paragraph, Picture, Run};

/// Twentieths of a point, Word's unit for page sizes, margins and spacing.
pub(super) fn twips(points: f32) -> i32 {
    (points * 20.0).round() as i32
}

/// English Metric Units, Word's unit for picture sizes.
pub(super) fn emu(points: f32) -> i64 {
    (f64::from(points) * 12700.0).round() as i64
}

pub(super) fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Characters XML cannot carry at all.
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

/// The everyday name of a font, from the name stored in a PDF ("ABCDEF+TimesNewRomanPS-BoldMT").
const KNOWN: [(&str, &str); 29] = [
    ("timesnewroman", "Times New Roman"),
    ("times", "Times New Roman"),
    ("helvetica", "Arial"),
    ("arial", "Arial"),
    ("couriernew", "Courier New"),
    ("courier", "Courier New"),
    ("calibri", "Calibri"),
    ("cambria", "Cambria"),
    ("georgia", "Georgia"),
    ("verdana", "Verdana"),
    ("tahoma", "Tahoma"),
    ("segoeui", "Segoe UI"),
    ("garamond", "Garamond"),
    ("palatino", "Palatino Linotype"),
    ("bookantiqua", "Book Antiqua"),
    ("centuryschoolbook", "Century Schoolbook"),
    ("comicsans", "Comic Sans MS"),
    ("trebuchet", "Trebuchet MS"),
    ("consolas", "Consolas"),
    ("liberationsans", "Liberation Sans"),
    ("liberationserif", "Liberation Serif"),
    ("liberationmono", "Liberation Mono"),
    ("dejavusansmono", "DejaVu Sans Mono"),
    ("dejavusans", "DejaVu Sans"),
    ("dejavuserif", "DejaVu Serif"),
    ("opensans", "Open Sans"),
    ("roboto", "Roboto"),
    ("lato", "Lato"),
    ("cmr", "Cambria"),
];

/// Whether a PDF's font is one of the families Word is sure to know.
pub(super) fn known_family(pdf_name: &str) -> bool {
    let family = font_family(pdf_name);
    KNOWN.iter().any(|(_, known)| *known == family)
}

/// Styles for a document that has no headings of its own: the usual font and size only.
pub(super) fn plain_styles_xml(flow: &Flow) -> String {
    let mut font = String::new();
    escape(&font_family(&flow.body_font), &mut font);
    let size = (flow.body_size * 2.0).round().max(2.0) as i32;
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:cs="{font}"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style></w:styles>"#
    )
}

pub fn font_family(pdf_name: &str) -> String {
    let name = match pdf_name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest,
        _ => pdf_name,
    };
    let base = name.split(['-', ',']).next().unwrap_or(name).trim();
    let lower = base.to_ascii_lowercase();
    let squashed: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if let Some((_, family)) = KNOWN.iter().find(|(key, _)| squashed.starts_with(key)) {
        return (*family).to_owned();
    }
    // Unknown: tidy the PDF's own name ("MyriadPro" stays, "PSMT" and "MT" tails go).
    let tidy = base
        .trim_end_matches("PSMT")
        .trim_end_matches("MT")
        .trim_end_matches("PS")
        .trim();
    if tidy.is_empty() {
        "Arial".to_owned()
    } else {
        tidy.to_owned()
    }
}

pub(super) fn run_xml(run: &Run, flow: &Flow, heading: bool, out: &mut String) {
    run_xml_with(run, flow, heading, false, out)
}

/// Writes a run of text. With `fitted`, the text is made to take up the width it had:
/// Word only sets type in half points, so the size is rounded down and the little that
/// is lost is given back as space between the letters.
pub(super) fn run_xml_with(run: &Run, flow: &Flow, heading: bool, fitted: bool, out: &mut String) {
    if run.text.is_empty() {
        return;
    }
    let half = if fitted { (run.size * 2.0 + 0.05).floor().max(2.0) } else { (run.size * 2.0).round().max(2.0) } as i32;
    out.push_str("<w:r><w:rPr>");
    let family = font_family(&run.font);
    if family != font_family(&flow.body_font) {
        let mut name = String::new();
        escape(&family, &mut name);
        let _ = write!(
            out,
            r#"<w:rFonts w:ascii="{name}" w:hAnsi="{name}" w:cs="{name}"/>"#
        );
    }
    // A heading style is bold already; say so either way, so the text looks as it did.
    if run.bold {
        out.push_str("<w:b/>");
    } else if heading {
        out.push_str(r#"<w:b w:val="0"/>"#);
    }
    if run.italic {
        out.push_str("<w:i/>");
    }
    if run.color != [0, 0, 0] {
        let [r, g, b] = run.color;
        let _ = write!(out, r#"<w:color w:val="{r:02X}{g:02X}{b:02X}"/>"#);
    }
    if fitted {
        // A letter is about half as wide as the type is tall; in a typewriter font, six tenths.
        let lower = run.font.to_ascii_lowercase();
        let share = if ["courier", "mono", "consolas"].iter().any(|k| lower.contains(k)) { 0.6 } else { 0.45 };
        let lost = (run.size - half as f32 / 2.0).max(0.0);
        let twentieths = (lost * share * 20.0).round() as i32;
        if twentieths > 0 {
            let _ = write!(out, r#"<w:spacing w:val="{twentieths}"/>"#);
        }
    }
    if heading || fitted || (run.size - flow.body_size).abs() >= 0.25 {
        let _ = write!(out, r#"<w:sz w:val="{half}"/><w:szCs w:val="{half}"/>"#);
    }
    out.push_str("</w:rPr>");
    for (i, piece) in run.text.split('\t').enumerate() {
        if i > 0 {
            out.push_str("<w:tab/>");
        }
        // A soft hyphen has its own mark in Word; written as a character it would show
        // as a plain hyphen in the middle of a line.
        for (j, part) in piece.split('\u{AD}').enumerate() {
            if j > 0 {
                out.push_str("<w:softHyphen/>");
            }
            if !part.is_empty() {
                out.push_str(r#"<w:t xml:space="preserve">"#);
                escape(part, out);
                out.push_str("</w:t>");
            }
        }
    }
    out.push_str("</w:r>");
}

fn paragraph_xml(p: &Paragraph, flow: &Flow, out: &mut String) {
    out.push_str("<w:p><w:pPr>");
    if p.heading > 0 {
        let _ = write!(out, r#"<w:pStyle w:val="Heading{}"/>"#, p.heading.min(3));
    }
    if p.page_break_before {
        out.push_str("<w:pageBreakBefore/>");
    }
    if !p.tabs.is_empty() {
        out.push_str("<w:tabs>");
        for stop in &p.tabs {
            let _ = write!(out, r#"<w:tab w:val="left" w:pos="{}"/>"#, twips(*stop));
        }
        out.push_str("</w:tabs>");
    }
    let _ = write!(
        out,
        r#"<w:spacing w:before="{}" w:after="0""#,
        twips(p.space_before)
    );
    if p.line_height > 0.0 {
        // "At least" keeps the look without cutting off taller letters if a font differs.
        let _ = write!(
            out,
            r#" w:line="{}" w:lineRule="atLeast""#,
            twips(p.line_height)
        );
    }
    out.push_str("/>");
    if p.indent != 0.0 || p.first_line != 0.0 {
        let _ = write!(out, r#"<w:ind w:left="{}""#, twips(p.indent));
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
        run_xml(run, flow, p.heading > 0, out);
    }
    out.push_str("</w:p>");
}

fn table_xml(table: &super::Table, flow: &Flow, out: &mut String) {
    if table.page_break_before {
        // A table cannot itself ask for a new page; a hairline paragraph before it does.
        out.push_str(r#"<w:p><w:pPr><w:pageBreakBefore/><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/></w:pPr></w:p>"#);
    }
    let total: i32 = table.columns.iter().map(|w| twips(*w)).sum();
    let _ = write!(
        out,
        r#"<w:tbl><w:tblPr><w:tblW w:w="{total}" w:type="dxa"/><w:tblInd w:w="{}" w:type="dxa"/><w:tblBorders>"#,
        twips(table.indent.max(0.0))
    );
    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
        let _ = write!(out, r#"<w:{side} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#);
    }
    out.push_str(r#"</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:left w:w="70" w:type="dxa"/><w:right w:w="70" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid>"#);
    for width in &table.columns {
        let _ = write!(out, r#"<w:gridCol w:w="{}"/>"#, twips(*width));
    }
    out.push_str("</w:tblGrid>");
    for (index, row) in table.rows.iter().enumerate() {
        out.push_str("<w:tr>");
        // Rows are at least as tall as they were ruled; more text makes them grow.
        if let Some(height) = table.row_heights.get(index).filter(|h| **h > 0.0) {
            let _ = write!(out, r#"<w:trPr><w:trHeight w:val="{}" w:hRule="atLeast"/></w:trPr>"#, twips(*height));
        }
        let mut column = 0;
        for cell in row {
            let span = cell.span.max(1);
            let width: f32 = table.columns.iter().skip(column).take(span).sum();
            column += span;
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#, twips(width));
            if span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{span}"/>"#);
            }
            out.push_str(r#"<w:vAlign w:val="center"/></w:tcPr>"#);
            for paragraph in &cell.paragraphs {
                paragraph_xml(paragraph, flow, out);
            }
            // Word insists on a paragraph in every cell, even an empty one.
            if cell.paragraphs.is_empty() {
                out.push_str("<w:p/>");
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
}

fn picture_xml(picture: &Picture, number: usize, page_break: bool, flow: &Flow, out: &mut String) {
    // Never wider than the text area, or Word would push it off the page.
    let room = (flow.page_width - flow.margin_left - flow.margin_right).max(72.0);
    let scale = (room / picture.w.max(1.0)).min(1.0);
    let (cx, cy) = (emu(picture.w * scale), emu(picture.h * scale));
    let indent = if scale < 1.0 {
        0.0
    } else {
        (picture.x - flow.margin_left).clamp(0.0, room - picture.w)
    };
    out.push_str("<w:p><w:pPr>");
    if page_break {
        out.push_str("<w:pageBreakBefore/>");
    }
    let _ = write!(
        out,
        r#"<w:spacing w:before="120" w:after="120"/><w:ind w:left="{}"/></w:pPr><w:r><w:drawing>"#,
        twips(indent)
    );
    let _ = write!(
        out,
        r#"<wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{number}" name="Picture {number}"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="{number}" name="image{number}.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImage{number}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline>"#
    );
    out.push_str("</w:drawing></w:r></w:p>");
}

fn document_xml(flow: &Flow) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body>"#,
    );
    let mut pictures = 0;
    for (index, block) in flow.blocks.iter().enumerate() {
        match block {
            Block::Table(table) => {
                table_xml(table, flow, &mut out);
                // Two tables in a row would run together, and a document cannot end on
                // a table: a hairline paragraph keeps them apart.
                if !matches!(flow.blocks.get(index + 1), Some(Block::Paragraph(_) | Block::Picture { .. })) {
                    out.push_str(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/></w:pPr></w:p>"#);
                }
            }
            Block::Paragraph(p) => paragraph_xml(p, flow, &mut out),
            Block::Picture {
                picture,
                page_break_before,
            } => {
                pictures += 1;
                picture_xml(picture, pictures, *page_break_before, flow, &mut out);
            }
        }
    }
    if flow.blocks.is_empty() {
        out.push_str("<w:p/>");
    }
    let (w, h) = (twips(flow.page_width), twips(flow.page_height));
    let orient = if w > h {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:sectPr><w:pgSz w:w="{w}" w:h="{h}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr></w:body></w:document>"#,
        twips(flow.margin_top),
        twips(flow.margin_right),
        twips(flow.margin_bottom),
        twips(flow.margin_left),
    );
    out
}

fn styles_xml(flow: &Flow) -> String {
    let mut font = String::new();
    escape(&font_family(&flow.body_font), &mut font);
    let size = (flow.body_size * 2.0).round().max(2.0) as i32;
    let heading = |level: u8, half: i32| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:sz w:val="{half}"/><w:szCs w:val="{half}"/></w:rPr></w:style>"#,
            level - 1
        )
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:cs="{font}"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>{}{}{}</w:styles>"#,
        heading(1, size + 16),
        heading(2, size + 8),
        heading(3, size + 4),
    )
}

/// Writes the document as a .docx file.
pub fn write<W: Write + Seek>(flow: &Flow, title: &str, out: W) -> io::Result<()> {
    let pictures: Vec<&[u8]> = flow
        .blocks
        .iter()
        .filter_map(|b| if let Block::Picture { picture, .. } = b { Some(picture.png.as_slice()) } else { None })
        .collect();
    write_package(&document_xml(flow), &styles_xml(flow), &pictures, None, title, out)
}

/// Puts the parts of a Word file together: the document itself, its styles and its
/// pictures, which the document names rIdImage1, rIdImage2 and so on.
pub(super) fn write_package<W: Write + Seek>(document: &str, styles: &str, pictures: &[&[u8]], comments: Option<&str>, title: &str, out: W) -> io::Result<()> {
    let mut zip = ZipWriter::new(out);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let err = |e: zip::result::ZipError| io::Error::other(e);
    let put = |zip: &mut ZipWriter<W>, name: &str, body: &str| -> io::Result<()> {
        zip.start_file(name, options).map_err(err)?;
        zip.write_all(body.as_bytes())
    };

    let png = if pictures.is_empty() {
        ""
    } else {
        r#"<Default Extension="png" ContentType="image/png"/>"#
    };
    let noted = if comments.is_some() {
        r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#
    } else {
        ""
    };
    put(
        &mut zip,
        "[Content_Types].xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{png}<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>{noted}</Types>"#
        ),
    )?;
    put(
        &mut zip,
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#,
    )?;
    let mut safe_title = String::new();
    escape(title, &mut safe_title);
    put(
        &mut zip,
        "docProps/core.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{safe_title}</dc:title></cp:coreProperties>"#
        ),
    )?;
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
    );
    for n in 1..=pictures.len() {
        let _ = write!(
            rels,
            r#"<Relationship Id="rIdImage{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{n}.png"/>"#
        );
    }
    if let Some(comments) = comments {
        rels.push_str(r#"<Relationship Id="rIdComments" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#);
        put(&mut zip, "word/comments.xml", comments)?;
    }
    rels.push_str("</Relationships>");
    put(&mut zip, "word/_rels/document.xml.rels", &rels)?;
    put(&mut zip, "word/styles.xml", styles)?;
    put(&mut zip, "word/document.xml", document)?;
    for (i, picture) in pictures.iter().enumerate() {
        // PNG is compressed already.
        zip.start_file(format!("word/media/image{}.png", i + 1), stored)
            .map_err(err)?;
        zip.write_all(picture)?;
    }
    zip.finish().map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Run {
        Run {
            text: text.into(),
            size: 11.0,
            bold: false,
            italic: false,
            font: "Helvetica".into(),
            color: [0, 0, 0],
        }
    }

    fn flow(blocks: Vec<Block>) -> Flow {
        Flow {
            page_width: 595.0,
            page_height: 842.0,
            margin_left: 72.0,
            margin_right: 72.0,
            margin_top: 72.0,
            margin_bottom: 72.0,
            body_size: 11.0,
            body_font: "Helvetica".into(),
            blocks,
        }
    }

    #[test]
    fn names_fonts_the_way_word_does() {
        assert_eq!(
            font_family("ABCDEF+TimesNewRomanPS-BoldMT"),
            "Times New Roman"
        );
        assert_eq!(font_family("Helvetica-Oblique"), "Arial");
        assert_eq!(font_family("Courier"), "Courier New");
        assert_eq!(font_family("Calibri,Bold"), "Calibri");
        assert_eq!(font_family("XYZABC+MyriadPro-Regular"), "MyriadPro");
        assert_eq!(font_family(""), "Arial");
        // A plus sign that is not a subset tag is left alone.
        assert_eq!(font_family("A+B"), "A+B");
    }

    #[test]
    fn writes_runs_with_their_formatting() {
        let mut bold = run("Bold & <italic>");
        bold.bold = true;
        bold.italic = true;
        bold.color = [255, 0, 16];
        bold.size = 14.0;
        let p = Paragraph {
            runs: vec![run("Plain\ttabbed "), bold],
            align: Align::Center,
            indent: 10.0,
            first_line: -10.0,
            ..Default::default()
        };
        let xml = document_xml(&flow(vec![Block::Paragraph(p)]));
        assert!(xml.contains(r#"<w:t xml:space="preserve">Plain</w:t><w:tab/><w:t xml:space="preserve">tabbed </w:t>"#), "{xml}");
        assert!(
            xml.contains(r#"<w:b/><w:i/><w:color w:val="FF0010"/><w:sz w:val="28"/>"#),
            "{xml}"
        );
        assert!(xml.contains("Bold &amp; &lt;italic&gt;"));
        assert!(xml.contains(r#"<w:jc w:val="center"/>"#));
        assert!(xml.contains(r#"<w:ind w:left="200" w:hanging="200"/>"#));
        assert!(xml.contains(r#"<w:pgSz w:w="11900" w:h="16840"/>"#));
    }

    #[test]
    fn headings_and_page_breaks_are_marked() {
        let h = Paragraph {
            runs: vec![run("Title")],
            heading: 2,
            page_break_before: true,
            ..Default::default()
        };
        let xml = document_xml(&flow(vec![Block::Paragraph(h)]));
        assert!(
            xml.contains(r#"<w:pStyle w:val="Heading2"/><w:pageBreakBefore/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<w:b w:val="0"/>"#),
            "a heading that was not bold stays that way"
        );
    }

    #[test]
    fn makes_a_zip_with_the_parts_word_needs() {
        let picture = Picture {
            png: vec![0x89, b'P', b'N', b'G'],
            x: 72.0,
            y: 100.0,
            w: 900.0,
            h: 450.0,
        };
        let blocks = vec![
            Block::Paragraph(Paragraph {
                runs: vec![run("Hello")],
                ..Default::default()
            }),
            Block::Picture {
                picture,
                page_break_before: false,
            },
        ];
        let mut bytes = std::io::Cursor::new(Vec::new());
        write(&flow(blocks), "A \"title\"", &mut bytes).unwrap();
        let mut zip = zip::ZipArchive::new(bytes).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        for part in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/styles.xml",
            "word/_rels/document.xml.rels",
            "word/media/image1.png",
            "docProps/core.xml",
        ] {
            assert!(names.iter().any(|n| n == part), "missing {part}");
        }
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml)
            .unwrap();
        // 900pt wide is scaled down to the 451pt text area, keeping its shape.
        assert!(
            xml.contains(r#"<wp:extent cx="5727700" cy="2863850"/>"#),
            "{xml}"
        );
    }

    #[test]
    fn a_table_is_written_with_borders_and_a_paragraph_in_every_cell() {
        use crate::convert::Cell;
        let cell = |text: &str| Cell { paragraphs: vec![Paragraph { runs: vec![run(text)], ..Default::default() }], span: 1 };
        let table = crate::convert::Table {
            indent: 12.0,
            columns: vec![100.0, 50.0],
            rows: vec![vec![Cell { span: 2, ..cell("Rent") }], vec![cell("Month"), cell("Paid")], vec![cell("January"), Cell { paragraphs: Vec::new(), span: 1 }]],
            row_heights: vec![20.0, 15.0, 15.0],
            page_break_before: false,
        };
        let xml = document_xml(&flow(vec![Block::Table(table.clone()), Block::Table(table)]));
        assert_eq!(xml.matches("<w:tbl>").count(), 2);
        assert_eq!(xml.matches("<w:tr>").count(), 6);
        assert_eq!(xml.matches("<w:tc>").count(), 10);
        assert!(xml.contains(r#"<w:tr><w:trPr><w:trHeight w:val="400" w:hRule="atLeast"/></w:trPr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:gridSpan w:val="2"/>"#), "the heading reaches across both columns");
        assert!(xml.contains(r#"<w:tblW w:w="3000" w:type="dxa"/><w:tblInd w:w="240" w:type="dxa"/>"#));
        assert!(xml.contains(r#"<w:gridCol w:w="2000"/><w:gridCol w:w="1000"/>"#));
        assert!(xml.contains(r#"<w:insideV w:val="single""#));
        assert!(xml.contains(r#"<w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/><w:vAlign w:val="center"/></w:tcPr><w:p/></w:tc>"#), "an empty cell still holds a paragraph");
        // Something stands between the two tables, and after the last one.
        assert_eq!(xml.matches("</w:tbl><w:p>").count(), 2);
    }
}
