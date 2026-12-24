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
