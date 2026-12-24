//! Plain data types shared between the engine and its callers.
//!
//! All page geometry leaving the engine is in "view space": points (1/72 inch),
//! origin at the top-left corner of the page as displayed (after the page's own
//! rotation), x to the right and y downwards. Callers never see raw PDF user space.

use serde::{Deserialize, Serialize};

pub type DocId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageSize {
    /// Displayed width in points (already accounts for page rotation).
    pub w: f32,
    /// Displayed height in points.
    pub h: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocInfo {
    pub id: DocId,
    pub path: String,
    pub page_count: u32,
    pub pages: Vec<PageSize>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    pub can_copy: bool,
    pub can_print: bool,
    pub has_outline: bool,
    /// True when the document has a form that can be filled in.
    pub has_form: bool,
    /// True when the file is protected, with or without a password to open it.
    pub locked: bool,
}

/// A change to a document's password, made as it is saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "password")]
pub enum Security {
    /// Take the protection off; the saved file opens without a password.
    Remove,
    /// Protect the saved file with this password, in place of any it had.
    Set(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineItem {
    pub title: String,
    /// Zero-based target page, if the item points inside this document.
    pub page: Option<u32>,
    /// Vertical position on the target page in view space, if known.
    pub y: Option<f32>,
    pub uri: Option<String>,
    pub children: Vec<OutlineItem>,
}

/// The text of one page with a box per character.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageText {
    /// One Unicode scalar per entry in `boxes`.
    pub text: String,
    /// Flat `[x, y, w, h]` per character, in view space.
    pub boxes: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub page: u32,
    /// One rectangle per line the match spans, in view space.
    pub rects: Vec<Rect>,
    /// A short excerpt around the match, for the results list.
    pub snippet: String,
    /// Byte offsets of the match within `snippet`.
    pub snippet_match: (u32, u32),
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    #[serde(default)]
    pub match_case: bool,
    #[serde(default)]
    pub whole_word: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    pub rect: Rect,
    pub page: Option<u32>,
    pub y: Option<f32>,
    pub uri: Option<String>,
}

/// A region of a page to rasterise.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TileRequest {
    pub doc: DocId,
    pub page: u32,
    /// Device pixels per point.
    pub scale: f32,
    /// Tile origin in device pixels, relative to the page's top-left corner.
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Tightly packed RGBA8 pixels, `w * h * 4` bytes.
#[derive(Debug, Clone)]
pub struct Tile {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// The kinds of annotation the app understands. Anything else in a file is still drawn
/// on the page but is not listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnnotationKind {
    Highlight,
    Underline,
    Strikeout,
    Squiggly,
    /// A sticky note: an icon on the page with a comment behind it.
    Note,
    /// Freehand drawing; also used for straight lines and arrows.
    Ink,
    Rectangle,
    Ellipse,
    /// Text typed straight onto the page.
    Text,
}

/// What is needed to create an annotation. All geometry is in view space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationDraft {
    pub kind: AnnotationKind,
    /// Text markup: one rectangle per line of text covered.
    #[serde(default)]
    pub quads: Vec<Rect>,
    /// Ink: each stroke as a flat list of x, y pairs.
    #[serde(default)]
    pub strokes: Vec<Vec<f32>>,
    /// Notes, shapes and text boxes: the box the annotation occupies. For a note only
    /// the top-left corner matters; for a text box the width is where lines wrap (zero
    /// for no wrapping) and the height follows the text. Ignored for markup and ink,
    /// whose box follows their geometry.
    #[serde(default)]
    pub rect: Option<Rect>,
    /// Main colour as "#rrggbb".
    pub color: String,
    /// Fill colour for shapes, if any.
    #[serde(default)]
    pub fill: Option<String>,
    /// 0 (invisible) to 1 (solid).
    #[serde(default = "one")]
    pub opacity: f32,
    /// Line width in points for ink and shapes.
    #[serde(default = "one")]
    pub width: f32,
    /// Text boxes: the size of the type in points.
    #[serde(default = "twelve")]
    pub font_size: f32,
    /// The comment attached to the annotation; for a text box, the text itself.
    #[serde(default)]
    pub contents: String,
    #[serde(default)]
    pub author: String,
}

fn one() -> f32 {
    1.0
}

fn twelve() -> f32 {
    12.0
}

/// An annotation as it exists in the document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    /// Stable for as long as the annotation exists, including across saves.
    pub id: String,
    /// Bounding box in view space.
    pub bounds: Rect,
    /// When it was last changed, as written in the file (for example "D:20260131120000Z").
    pub modified: String,
    #[serde(flatten)]
    pub draft: AnnotationDraft,
}

/// A change to the pages of a document. Page numbers are zero-based and refer to the
/// document as it is before the change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum PageEdit {
    /// Turns pages by a number of clockwise quarter turns (negative for anticlockwise).
    Rotate {
        pages: Vec<u32>,
        turns: i32,
    },
    Delete {
        pages: Vec<u32>,
    },
    /// Moves pages so they sit together, in the order given, starting at position `to`
    /// of the document as it will be afterwards.
    Move {
        pages: Vec<u32>,
        to: u32,
    },
    /// Inserts every page of another PDF before page `at` (use the page count to append).
    Insert {
        path: String,
        password: Option<String>,
        at: u32,
    },
}

/// What sort of control a form field is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldKind {
    Text,
    Checkbox,
    Radio,
    Dropdown,
    List,
    /// A push button; it can be seen but does nothing here.
    Button,
    /// A place for a digital signature; it can be seen but not signed here.
    Signature,
}

/// One choice of a drop-down or list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldOption {
    pub label: String,
    pub selected: bool,
}

/// One control of a fillable form, placed in view space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormField {
    /// Identifies the control on its page; stable until the pages change.
    pub index: u32,
    pub kind: FieldKind,
    pub name: String,
    /// A fuller description from the form's author, when there is one.
    pub label: String,
    pub rect: Rect,
    /// The words in a text box, or the chosen item of a drop-down.
    pub value: String,
    /// For tick boxes and option buttons.
    pub checked: bool,
    pub options: Vec<FieldOption>,
    pub read_only: bool,
    pub multiline: bool,
    pub password: bool,
    /// A drop-down that also lets the reader type their own answer.
    pub editable: bool,
    /// A list that allows several choices at once.
    pub multi_select: bool,
}

/// A new answer for a form field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum FieldChange {
    Text(String),
    Checked(bool),
    /// The choices to pick, by position in the field's options.
    Select(Vec<u32>),
}

/// One line of the page's own text, as offered for editing. Positions are in view space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextLine {
    pub rect: Rect,
    /// Height of the line the letters stand on.
    pub baseline: f32,
    pub text: String,
    /// Everyday name of the font family, such as "Times New Roman".
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    /// Colour as "#rrggbb".
    pub color: String,
    /// False for text that cannot be changed here (set at an angle, hidden, or nested).
    pub editable: bool,
}

/// A change to one line of text. The line is named by the box it had when listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    pub rect: Rect,
    /// The new words; empty deletes the line.
    pub text: String,
    /// A font family chosen by the user; None keeps the line's own font.
    #[serde(default)]
    pub font: Option<String>,
    #[serde(default)]
    pub size: Option<f32>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub bold: Option<bool>,
    #[serde(default)]
    pub italic: Option<bool>,
}

/// New text to set on the page, starting at a point on its baseline (view space).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewText {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub font: String,
    pub size: f32,
    pub color: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
}

/// What an edit did, besides changing the words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEditResult {
    pub lines: Vec<TextLine>,
    /// The font the text was set in, when the line's own font could not be used.
    pub substituted: Option<String>,
}

/// What undoing or redoing a text edit did: the page it was on and its text now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextUndone {
    pub page: u32,
    pub lines: Vec<TextLine>,
}

/// What blacking out parts of a page took away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Redacted {
    /// Characters of text removed from the page.
    pub characters: u32,
    /// Pictures that were painted over in their own pixels, or removed.
    pub pictures: u32,
    /// Notes, highlights and other annotations removed with what they were on.
    pub annotations: u32,
    /// True if the page could not be changed piece by piece without risk, and was
    /// instead turned into one picture with the areas painted black. Its words can
    /// then no longer be selected or searched until the page's text is read again.
    pub as_picture: bool,
}
