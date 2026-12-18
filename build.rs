use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HEDIT_BUNDLED_PDF");
    let source = if let Some(directory) = env::var_os("HEDIT_BUNDLED_PDF") {
        let directory = PathBuf::from(directory).canonicalize().unwrap();
        let manifest = directory.join("pdf-viewer.json");
        let worker = directory.join(
            if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
                "hedit-pdf-worker.exe"
            } else {
                "hedit-pdf-worker"
            },
        );
        for path in [&manifest, &worker] {
            println!("cargo:rerun-if-changed={}", path.display());
        }
        format!(
            "pub(super) const PDF: Option<(&str, &[u8])> = Some((include_str!({manifest:?}), include_bytes!({worker:?})));"
        )
    } else {
        "pub(super) const PDF: Option<(&str, &[u8])> = None;".into()
    };
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bundled_pdf.rs"),
        source,
    )
    .unwrap();
}
