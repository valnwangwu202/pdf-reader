//! The PDF engine behind the app: opening documents, drawing pages, extracting text,
//! searching and reading bookmarks. It has no dependency on the user interface.

mod annotations;
pub mod convert;
pub mod ocr;
mod engine;
mod error;
mod fonts;
mod geometry;
mod pdfium;
mod search;
mod lock;
mod spacing;
mod textedit;
mod types;

pub use engine::{CancelToken, Engine, Priority, MAX_TILE_EDGE};
pub use error::{Error, Result};
pub use types::*;
