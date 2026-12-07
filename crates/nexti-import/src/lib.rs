//! Anki package import and export. Import fidelity is the project's top risk,
//! so this crate is milestone M1 and is tested against real collections.

//!
//! Entry point: [`import_package`], which returns an [`ImportReport`].

pub mod anki;
mod export;
mod import;
pub mod media;
pub mod package;
mod proto;
pub mod report;

pub use export::{ExportOptions, ExportSummary, export_apkg, export_full};
pub use import::{ImportOptions, import_package};
pub use package::{CollectionFormat, Package, PackageMedia, detect_format};
pub use report::{Counts, ImportReport, Issue, Tally};

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;

    /// Path of a committed public fixture (see `fixtures/public/README.md`).
    pub fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/public")
            .join(name)
    }
}
