//! The PDF engine behind the app: opening documents, drawing pages, extracting text,
//! searching and reading bookmarks. It has no dependency on the user interface.

mod engine;
mod error;
mod geometry;
mod search;
mod types;

pub use engine::{CancelToken, Engine, Priority, MAX_TILE_EDGE};
pub use error::{Error, Result};
pub use types::*;
