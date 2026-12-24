use serde::Serialize;

#[derive(Debug, thiserror::Error, Serialize, Clone, PartialEq)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum Error {
    #[error("could not load the PDF engine: {0}")]
    EngineUnavailable(String),
    #[error("file not found or unreadable: {0}")]
    Io(String),
    /// The document could not be written where it was asked to go; the text says why.
    #[error("{0}")]
    CannotSave(String),
    #[error("this file needs a password")]
    PasswordRequired,
    #[error("this file is not a valid PDF or is too damaged to open")]
    InvalidPdf,
    #[error("this file uses a security method that is not supported")]
    UnsupportedSecurity,
    #[error("the document is no longer open")]
    UnknownDocument,
    #[error("page {0} does not exist")]
    PageOutOfRange(u32),
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("the request was cancelled")]
    Cancelled,
    #[error("PDF engine error: {0}")]
    Engine(String),
}

pub type Result<T> = std::result::Result<T, Error>;
