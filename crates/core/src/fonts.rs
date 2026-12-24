//! Finding fonts on this computer: the list offered when editing text, and the
//! closest match for a font a PDF names but does not carry in full.

use std::sync::OnceLock;

use fontdb::{Database, Family, Query, Stretch, Style, Weight, ID};

/// What kind of letterforms a font has, used when its own family is not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Sans,
    Serif,
    Mono,
}

/// A font wanted for some text.
#[derive(Debug, Clone)]
pub struct Wanted<'a> {
    /// Everyday family name, such as "Times New Roman".
    pub family: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub class: Class,
    /// The characters it must be able to draw.
    pub text: &'a str,
}

/// A font file chosen for the text.
pub struct Found {
    pub id: ID,
    pub family: String,
    pub data: Vec<u8>,
    /// Whether the file itself is a bold or a slanted cut. When it is not and bold or
    /// italic was wanted, the look has to be made by thickening or slanting the letters.
    pub bold: bool,
    pub italic: bool,
}

fn found(db: &Database, id: ID, fallback: &str, data: Vec<u8>) -> Found {
    let face = db.face(id);
    Found {
        id,
        family: face.and_then(|f| f.families.first().map(|(name, _)| name.clone())).unwrap_or_else(|| fallback.to_owned()),
        data,
        bold: face.is_some_and(|f| f.weight.0 >= 600),
        italic: face.is_some_and(|f| f.style != Style::Normal),
    }
}

fn database() -> &'static Database {
    static DB: OnceLock<Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        db
    })
}

/// The installed family a PDF's font name refers to, spelled the way the computer
/// lists it ("CascadiaMono" in a file is "Cascadia Mono" in the font list).
pub fn installed_family(name: &str) -> Option<String> {
    static NAMES: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    let squeeze = |n: &str| n.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let names = NAMES.get_or_init(|| {
        let mut names = std::collections::HashMap::new();
        for face in database().faces() {
            let Some((family, _)) = face.families.first() else { continue };
            names.entry(squeeze(family)).or_insert_with(|| family.clone());
            names.entry(squeeze(&face.post_script_name)).or_insert_with(|| family.clone());
        }
        names
    });
    names.get(&squeeze(name)).cloned()
}

/// Families that are drawn to the same measurements, so one can stand in for another
/// without the text changing width.
const TWINS: &[&[&str]] = &[
    &["Arial", "Helvetica", "Liberation Sans", "Arimo", "Nimbus Sans"],
    &["Times New Roman", "Times", "Liberation Serif", "Tinos", "Nimbus Roman"],
    &["Courier New", "Courier", "Liberation Mono", "Cousine", "Nimbus Mono PS"],
    &["Calibri", "Carlito"],
    &["Cambria", "Caladea"],
];

const SANS: &[&str] = &["Segoe UI", "Arial", "Liberation Sans", "Helvetica", "Noto Sans", "DejaVu Sans", "Verdana"];
const SERIF: &[&str] = &["Times New Roman", "Georgia", "Liberation Serif", "Cambria", "Noto Serif", "DejaVu Serif"];
const MONO: &[&str] = &["Consolas", "Courier New", "Liberation Mono", "Cascadia Mono", "DejaVu Sans Mono"];

/// Guesses the kind of letterforms from a font's name, for when the file does not say.
pub fn class_of(name: &str, fixed_pitch: bool, serif_flag: bool) -> Class {
    let lower = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if fixed_pitch || has(&["courier", "mono", "consolas", "typewriter"]) {
        Class::Mono
    } else if has(&["arial", "helvetica", "sans", "calibri", "verdana", "tahoma", "segoe", "carlito", "roboto", "lato", "gothic", "futura", "myriad", "frutiger", "univers"]) {
        Class::Sans
    } else if serif_flag || has(&["times", "serif", "georgia", "garamond", "cambria", "caladea", "palatino", "book", "minion", "roman", "baskerville", "century", "didot", "bodoni"]) {
        Class::Serif
    } else {
        Class::Sans
    }
}

/// The families to try, best first: the one asked for, fonts with the same
/// measurements, then others of the same kind.
pub fn candidates(family: &str, class: Class) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if !name.is_empty() && !out.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            out.push(name.to_owned());
        }
    };
    push(family);
    for group in TWINS {
        if group.iter().any(|n| n.eq_ignore_ascii_case(family)) {
            group.iter().for_each(|n| push(n));
        }
    }
    let same_kind = match class {
        Class::Sans => SANS,
        Class::Serif => SERIF,
        Class::Mono => MONO,
    };
    same_kind.iter().for_each(|n| push(n));
    // Last resort: anything that can draw the letters.
    SANS.iter().for_each(|n| push(n));
    out
}

/// Whether PDFium can take this font file: a single TrueType font (not a collection,
/// not PostScript-flavoured OpenType), able to draw every character asked for.
fn usable(data: &[u8], index: u32, text: &str) -> bool {
    if index != 0 || data.len() < 4 {
        return false;
    }
    let magic = &data[..4];
    if magic != [0, 1, 0, 0] && magic != b"true" {
        return false;
    }
    let Ok(face) = ttf_parser::Face::parse(data, index) else { return false };
    text.chars().filter(|c| !c.is_whitespace()).all(|c| face.glyph_index(c).is_some())
}

/// The installed font closest to the one wanted, leaving out those in `skip`, or None
/// if no other font can draw the text.
pub fn closest(wanted: &Wanted, skip: &[ID]) -> Option<Found> {
    let db = database();
    let weight = if wanted.bold { Weight::BOLD } else { Weight::NORMAL };
    let style = if wanted.italic { Style::Italic } else { Style::Normal };
    for family in candidates(wanted.family, wanted.class) {
        let query = Query { families: &[Family::Name(&family)], weight, stretch: Stretch::Normal, style };
        let Some(id) = db.query(&query).filter(|id| !skip.contains(id)) else { continue };
        let data = db.with_face_data(id, |data, index| usable(data, index, wanted.text).then(|| data.to_vec())).flatten();
        if let Some(data) = data {
            return Some(found(db, id, &family, data));
        }
    }
    // Unusual characters (arrows, other alphabets): any font at all that has them.
    let text = wanted.text;
    for face in db.faces().filter(|face| !skip.contains(&face.id)) {
        if let Some(Some(data)) = db.with_face_data(face.id, |data, index| usable(data, index, text).then(|| data.to_vec())) {
            return Some(found(db, face.id, "", data));
        }
    }
    None
}

/// Every font family on this computer that text can be set in, in alphabetical order.
pub fn families() -> Vec<String> {
    let db = database();
    let mut names: Vec<String> = db
        .faces()
        .filter(|face| face.index == 0)
        // A font that cannot draw plain letters (symbols, ornaments) is no use for words.
        .filter(|face| db.with_face_data(face.id, |data, index| usable(data, index, "Aa1")).unwrap_or(false))
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        // Fonts whose names start with a dot or @ are system internals.
        .filter(|name| !name.starts_with(['.', '@']))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_the_named_family_then_its_twins_then_the_same_kind() {
        let list = candidates("Times New Roman", Class::Serif);
        assert_eq!(list[0], "Times New Roman");
        assert!(list.iter().position(|n| n == "Liberation Serif").unwrap() < list.iter().position(|n| n == "Georgia").unwrap());
        assert!(list.contains(&"Arial".to_owned()), "any font is better than none");
        // No family is listed twice.
        let mut sorted = list.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), list.len());

        let unknown = candidates("Some Corporate Font", Class::Mono);
        assert_eq!(unknown[0], "Some Corporate Font");
        assert_eq!(unknown[1], "Consolas");
    }

    #[test]
    fn tells_kinds_of_font_apart_by_name() {
        assert_eq!(class_of("Courier-Bold", false, false), Class::Mono);
        assert_eq!(class_of("ABCDEF+Calibri", false, false), Class::Sans);
        assert_eq!(class_of("Garamond-Italic", false, false), Class::Serif);
        assert_eq!(class_of("Mystery", false, true), Class::Serif);
        assert_eq!(class_of("Mystery", true, false), Class::Mono);
        assert_eq!(class_of("Mystery", false, false), Class::Sans);
        // "PT Sans" is not a serif font just because the flag says so in a sloppy file.
        assert_eq!(class_of("PTSans-Regular", false, true), Class::Sans);
    }

    #[test]
    fn spells_a_files_font_name_the_way_the_computer_does() {
        for family in families().into_iter().take(40) {
            let squeezed: String = family.chars().filter(|c| !c.is_whitespace()).collect();
            assert_eq!(installed_family(&squeezed).as_deref(), Some(family.as_str()));
        }
        assert_eq!(installed_family("No Such Font Anywhere"), None);
    }

    #[test]
    fn finds_an_installed_font_that_can_draw_the_text() {
        // Whatever this machine has, something can draw plain Latin text.
        let found = closest(&Wanted { family: "Arial", bold: false, italic: false, class: Class::Sans, text: "Hello, world" }, &[]);
        if families().is_empty() {
            assert!(found.is_none());
            return;
        }
        let found = found.expect("an installed font");
        let other = closest(&Wanted { family: "Arial", bold: false, italic: false, class: Class::Sans, text: "Hello, world" }, &[found.id]);
        assert!(other.is_none_or(|o| o.id != found.id), "a font that was passed over is not offered again");
        assert!(!found.data.is_empty());
        assert!(families().iter().any(|f| *f == found.family), "{} is in the list offered", found.family);
    }
}
