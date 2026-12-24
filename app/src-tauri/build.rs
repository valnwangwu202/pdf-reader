use std::path::{Path, PathBuf};

fn main() {
    copy_pdfium_beside_the_executable();
    tauri_build::build()
}

/// Puts the PDFium library next to the built executable so the app finds it when run
/// straight from the build folder. Installers bundle it separately as a resource.
fn copy_pdfium_beside_the_executable() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let arch = if target_arch == "aarch64" {
        "arm64"
    } else {
        "x64"
    };
    let (platform, sub, file) = match target_os.as_str() {
        "windows" => (format!("win-{arch}"), "bin", "pdfium.dll"),
        "macos" => (format!("mac-{arch}"), "lib", "libpdfium.dylib"),
        _ => (format!("linux-{arch}"), "lib", "libpdfium.so"),
    };
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let source = manifest
        .join("../../vendor/pdfium")
        .join(platform)
        .join(sub)
        .join(file);
    println!("cargo:rerun-if-changed={}", source.display());
    if !source.is_file() {
        println!(
            "cargo:warning=PDFium was not found at {}. Run `node scripts/fetch-pdfium.mjs` first.",
            source.display()
        );
        return;
    }
    // OUT_DIR is <target>/<profile>/build/<crate>-<hash>/out; the executable lands in <target>/<profile>.
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if let Some(profile_dir) = out_dir.ancestors().nth(3) {
        let dest: &Path = &profile_dir.join(file);
        // Run again if the copy goes missing, not only when the source changes.
        println!("cargo:rerun-if-changed={}", dest.display());
        if let Err(e) = std::fs::copy(&source, dest) {
            println!(
                "cargo:warning=could not copy PDFium to {}: {e}",
                dest.display()
            );
        }
    }
}
