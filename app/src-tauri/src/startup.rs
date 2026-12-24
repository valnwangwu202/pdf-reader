//! Start-up helpers: locating the PDFium library and reading file arguments.

use std::path::{Path, PathBuf};

use pdfium_name::library_file;
use tauri::{AppHandle, Manager};

mod pdfium_name {
    pub fn library_file() -> &'static str {
        if cfg!(windows) {
            "pdfium.dll"
        } else if cfg!(target_os = "macos") {
            "libpdfium.dylib"
        } else {
            "libpdfium.so"
        }
    }
}

/// Finds the folder holding the PDFium library.
///
/// Installed builds ship it beside the executable. During development it lives in
/// `vendor/pdfium/`, where `scripts/fetch-pdfium.mjs` puts it.
pub fn find_pdfium(app: &AppHandle) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("PDFIUM_DIR") {
        candidates.push(dir.into());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
        }
    }
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.clone());
        candidates.push(dir.join("pdfium"));
    }
    if cfg!(debug_assertions) {
        let (platform, sub) = if cfg!(windows) {
            ("win-x64", "bin")
        } else if cfg!(target_os = "macos") {
            (
                if cfg!(target_arch = "aarch64") {
                    "mac-arm64"
                } else {
                    "mac-x64"
                },
                "lib",
            )
        } else {
            ("linux-x64", "lib")
        };
        candidates.push(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../vendor/pdfium")
                .join(platform)
                .join(sub),
        );
    }
    candidates
        .iter()
        .find(|dir| dir.join(library_file()).is_file())
        .cloned()
        .ok_or_else(|| {
            format!(
                "{} was not found. Looked in: {}",
                library_file(),
                candidates
                    .iter()
                    .map(|c| c.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// Picks the PDF file paths out of a command line, skipping the program name and flags.
pub fn pdf_paths(args: &[String], cwd: Option<&str>) -> Vec<String> {
    args.iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .filter(|a| a.to_ascii_lowercase().ends_with(".pdf"))
        .map(|a| {
            let path = Path::new(a);
            match cwd {
                Some(cwd) if path.is_relative() => Path::new(cwd).join(path).display().to_string(),
                _ => match std::path::absolute(path) {
                    Ok(p) => p.display().to_string(),
                    Err(_) => a.clone(),
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_pdf_arguments() {
        let args: Vec<String> = [
            "app.exe",
            "--flag",
            "/docs/a.pdf",
            "notes.txt",
            "/docs/B.PDF",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(pdf_paths(&args, None), vec!["/docs/a.pdf", "/docs/B.PDF"]);
    }

    #[test]
    fn resolves_relative_paths_against_the_callers_folder() {
        let args: Vec<String> = ["app", "a.pdf"].iter().map(|s| s.to_string()).collect();
        let got = pdf_paths(&args, Some("/somewhere"));
        assert_eq!(got.len(), 1);
        assert!(got[0].starts_with("/somewhere") && got[0].ends_with("a.pdf"));
    }
}
