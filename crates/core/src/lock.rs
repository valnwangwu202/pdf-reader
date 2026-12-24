//! Puts a password on a PDF file.
//!
//! PDFium can read protected files and can write a file without its protection, but
//! it cannot add protection. So a password is added as a last step on the file
//! PDFium wrote: every piece of text and data in it is scrambled with AES-256, the
//! strongest scheme PDF has, and the file can then only be opened with the password.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{Document, EncryptionState, EncryptionVersion, Permissions};

/// The longest password the scheme takes, in bytes; longer ones would be cut short
/// without a word, so they are refused instead.
pub const LONGEST: usize = 127;

/// Reads the unprotected file at `path` and returns it protected with `password`.
pub fn lock(path: &Path, password: &str) -> Result<Vec<u8>, String> {
    if password.is_empty() {
        return Err("the password is empty".into());
    }
    if password.len() > LONGEST {
        return Err("the password is too long".into());
    }
    let mut document = Document::load(path).map_err(|e| e.to_string())?;
    if document.is_encrypted() {
        return Err("the file is already protected".into());
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| e.to_string())?;
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        // One password does everything: whoever can open the file may also change it.
        owner_password: password,
        user_password: password,
        permissions: Permissions::all(),
    })
    .map_err(|e| e.to_string())?;
    document.encrypt(&state).map_err(|e| e.to_string())?;
    // This kind of protection belongs to PDF 2.0; older numbers make some readers refuse it.
    document.version = "2.0".into();
    let mut out = Vec::new();
    document.save_to(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}
