//! Anki package import and export. Import fidelity is the project's top risk,
//! so this crate is milestone M1 and is tested against real collections.
//!
//! An .apkg/.colpkg is a zip holding a SQLite collection (`collection.anki21b`
//! zstd-compressed in recent versions, else `collection.anki21` or
//! `collection.anki2`), a `media` manifest and numbered media files.

use std::io::{Read, Seek};

use anyhow::{Context, Result, bail};

/// Which collection file a package carries, newest format first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionFormat {
    Anki21b,
    Anki21,
    Anki2,
}

const CANDIDATES: [(&str, CollectionFormat); 3] = [
    ("collection.anki21b", CollectionFormat::Anki21b),
    ("collection.anki21", CollectionFormat::Anki21),
    ("collection.anki2", CollectionFormat::Anki2),
];

/// Inspect a package and report which collection format it contains.
pub fn detect_format<R: Read + Seek>(reader: R) -> Result<CollectionFormat> {
    let archive = zip::ZipArchive::new(reader).context("not a zip archive")?;
    for (name, format) in CANDIDATES {
        if archive.index_for_name(name).is_some() {
            return Ok(format);
        }
    }
    bail!("no Anki collection found in package")
}
