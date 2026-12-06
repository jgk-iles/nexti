//! Reading Anki packages (M1.1).
//!
//! An `.apkg` (decks) or `.colpkg` (whole-collection backup) is a zip holding:
//!
//! - a SQLite collection, newest format first:
//!   - `collection.anki21b`: zstd-compressed, schema 18 (Anki 2.1.50+ default)
//!   - `collection.anki21`: plain SQLite, schema 11 (Anki 2.1 "legacy" export)
//!   - `collection.anki2`: plain SQLite, schema 11 (Anki 2.0). Modern packages
//!     also carry a tiny placeholder `collection.anki2` telling old clients to
//!     update, so it is only used when nothing newer is present.
//! - `meta`: protobuf [`PackageMetadata`] (absent in Anki 2.0 packages)
//! - `media`: a map from zip member to filename. JSON (`{"0": "cat.jpg"}`) in
//!   legacy packages, zstd-compressed protobuf [`MediaEntries`] in modern ones,
//!   where the media files themselves are zstd-compressed too.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use prost::Message;
use tempfile::NamedTempFile;

use crate::proto::{MediaEntries, PackageMetadata, package_version};

/// Which collection file a package carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionFormat {
    Anki21b,
    Anki21,
    Anki2,
}

impl CollectionFormat {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Anki21b => "collection.anki21b",
            Self::Anki21 => "collection.anki21",
            Self::Anki2 => "collection.anki2",
        }
    }

    fn zstd(self) -> bool {
        self == Self::Anki21b
    }
}

const CANDIDATES: [CollectionFormat; 3] = [
    CollectionFormat::Anki21b,
    CollectionFormat::Anki21,
    CollectionFormat::Anki2,
];

/// Inspect a package and report which collection format it contains.
pub fn detect_format<R: Read + Seek>(reader: R) -> Result<CollectionFormat> {
    let archive = zip::ZipArchive::new(reader).context("not a zip archive")?;
    pick_format(&archive)
}

fn pick_format<R: Read + Seek>(archive: &zip::ZipArchive<R>) -> Result<CollectionFormat> {
    CANDIDATES
        .into_iter()
        .find(|f| archive.index_for_name(f.file_name()).is_some())
        .context("no Anki collection found in package")
}

/// One media file in a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMedia {
    /// Name of the zip member holding the bytes ("0", "1", ...).
    pub member: String,
    /// Filename notes refer to it by.
    pub name: String,
    /// Expected size and SHA-1, when the package records them (modern only).
    pub size: Option<u32>,
    pub sha1: Option<[u8; 20]>,
}

/// An opened package: the collection extracted to a temporary SQLite file,
/// plus the media manifest. Media bytes are read lazily with [`Package::read_media`].
pub struct Package {
    pub format: CollectionFormat,
    /// Package version from `meta` (see [`package_version`]).
    pub version: i32,
    pub media: Vec<PackageMedia>,
    collection: NamedTempFile,
    archive: zip::ZipArchive<File>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut archive = zip::ZipArchive::new(file)
            .with_context(|| format!("{} is not a zip archive", path.display()))?;
        let format = pick_format(&archive)?;

        let version = match read_member(&mut archive, "meta")? {
            Some(bytes) => {
                PackageMetadata::decode(bytes.as_slice())
                    .context("reading package meta")?
                    .version
            }
            None => package_version::LEGACY_1,
        };
        if version > package_version::LATEST {
            bail!("package version {version} is newer than this importer understands");
        }

        let mut collection = NamedTempFile::new().context("creating temporary file")?;
        {
            let mut member = archive
                .by_name(format.file_name())
                .context("reading collection")?;
            if format.zstd() {
                zstd::stream::copy_decode(&mut member, collection.as_file_mut())
                    .context("decompressing collection.anki21b")?;
            } else {
                std::io::copy(&mut member, collection.as_file_mut())
                    .context("extracting collection")?;
            }
        }
        collection.as_file_mut().flush()?;

        let media = match read_member(&mut archive, "media")? {
            None => Vec::new(),
            Some(bytes) => parse_media_manifest(&bytes, version)?,
        };

        Ok(Self {
            format,
            version,
            media,
            collection,
            archive,
        })
    }

    /// Path of the extracted SQLite collection. Valid while `self` lives.
    pub fn collection_path(&self) -> &Path {
        self.collection.path()
    }

    /// True when media members are zstd-compressed.
    fn media_compressed(&self) -> bool {
        self.version >= package_version::LATEST
    }

    /// Read (and if needed decompress) one media file.
    pub fn read_media(&mut self, media: &PackageMedia) -> Result<Vec<u8>> {
        let compressed = self.media_compressed();
        let bytes = read_member(&mut self.archive, &media.member)?
            .with_context(|| format!("media member {} is missing", media.member))?;
        if compressed {
            zstd::stream::decode_all(bytes.as_slice())
                .with_context(|| format!("decompressing media {}", media.name))
        } else {
            Ok(bytes)
        }
    }
}

fn read_member(archive: &mut zip::ZipArchive<File>, name: &str) -> Result<Option<Vec<u8>>> {
    let mut member = match archive.by_name(name) {
        Ok(m) => m,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {name}")),
    };
    let mut bytes = Vec::with_capacity(member.size() as usize);
    member.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn parse_media_manifest(bytes: &[u8], version: i32) -> Result<Vec<PackageMedia>> {
    if version >= package_version::LATEST {
        let raw = zstd::stream::decode_all(bytes).context("decompressing media manifest")?;
        let entries = MediaEntries::decode(raw.as_slice()).context("reading media manifest")?;
        Ok(entries
            .entries
            .into_iter()
            .enumerate()
            .map(|(i, e)| PackageMedia {
                member: e.legacy_zip_filename.unwrap_or(i as u32).to_string(),
                name: e.name,
                size: Some(e.size),
                sha1: e.sha1.as_slice().try_into().ok(),
            })
            .collect())
    } else {
        let map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(bytes).context("reading legacy media manifest")?;
        let mut media: Vec<_> = map
            .into_iter()
            .map(|(member, name)| PackageMedia {
                member,
                name,
                size: None,
                sha1: None,
            })
            .collect();
        // Numeric order, so imports are deterministic and match Anki's.
        media.sort_by_key(|m| {
            (
                m.member.parse::<u64>().unwrap_or(u64::MAX),
                m.member.clone(),
            )
        });
        Ok(media)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

    #[test]
    fn detects_every_format() {
        for (name, format) in [
            ("sample-modern.apkg", CollectionFormat::Anki21b),
            ("sample-modern.colpkg", CollectionFormat::Anki21b),
            ("sample-legacy.apkg", CollectionFormat::Anki21),
            ("sample-anki2.apkg", CollectionFormat::Anki2),
        ] {
            let file = File::open(fixture(name)).unwrap();
            assert_eq!(detect_format(file).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn opens_collection_and_media() {
        for name in [
            "sample-modern.apkg",
            "sample-modern.colpkg",
            "sample-legacy.apkg",
            "sample-anki2.apkg",
        ] {
            let mut pkg = Package::open(&fixture(name)).unwrap();
            let conn = rusqlite::Connection::open(pkg.collection_path()).unwrap();
            let notes: i64 = conn
                .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
                .unwrap();
            assert_eq!(notes, 8, "{name}");

            let mut names: Vec<_> = pkg.media.iter().map(|m| m.name.clone()).collect();
            names.sort();
            assert_eq!(names, ["neko.mp3", "neko.png", "日本 語.png"], "{name}");
            for media in pkg.media.clone() {
                let bytes = pkg.read_media(&media).unwrap();
                if let Some(size) = media.size {
                    assert_eq!(bytes.len() as u32, size, "{name} {}", media.name);
                }
                if media.name.ends_with(".png") {
                    assert!(bytes.starts_with(b"\x89PNG"), "{name} {}", media.name);
                }
            }
        }
    }

    #[test]
    fn rejects_non_packages() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(b"not a zip").unwrap();
        assert!(Package::open(tmp.path()).is_err());
    }
}
