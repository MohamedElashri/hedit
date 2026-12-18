//! Metadata from the repository and optional worker bytes from the editor build.
use serde::Deserialize;
use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/bundled_pdf.rs"));

#[derive(Deserialize)]
pub(in crate::app::extensions) struct Entry {
    pub(in crate::app::extensions) id: String,
    pub(in crate::app::extensions) title: String,
    pub(in crate::app::extensions) description: String,
}

pub(in crate::app::extensions) fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/extensions/catalog.json"
        )))
        .expect("valid first-party extension catalog")
    })
}
