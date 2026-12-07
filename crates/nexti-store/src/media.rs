//! Adding media files and the image occlusion note type, for editors that
//! create notes (desktop, and later REST and MCP).

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::{Actor, ChangeId, NoteType, occlusion};
use sha1::{Digest, Sha1};
use time::OffsetDateTime;

use crate::{AgentResult, Collection, Result, Submitted};

impl Collection {
    /// Put a file in the collection's media folder and return the name to
    /// reference it by. The same bytes under the same name are reused; a
    /// different file with a taken name gets a short content hash appended.
    pub fn add_media(&self, name: &str, bytes: &[u8]) -> Result<String> {
        let name = clean_media_name(name);
        std::fs::create_dir_all(self.media_dir())?;
        let path = self.media_dir().join(&name);
        let chosen = match std::fs::read(&path) {
            Ok(existing) if existing == bytes => return Ok(name),
            Ok(_) => {
                let hash = hex::encode(Sha1::digest(bytes));
                let (stem, ext) = match name.rsplit_once('.') {
                    Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
                    _ => (name.as_str(), String::new()),
                };
                format!("{stem}-{}{ext}", &hash[..8])
            }
            Err(_) => name,
        };
        std::fs::write(self.media_dir().join(&chosen), bytes)?;
        Ok(chosen)
    }

    /// The collection's image occlusion note type, if it has one.
    pub fn occlusion_note_type(&self) -> Result<Option<NoteType>> {
        Ok(self
            .store
            .note_types()?
            .into_iter()
            .find(occlusion::is_occlusion_type))
    }

    /// Add Anki's stock image occlusion note type through a change by
    /// `actor` (applied for the user, proposed for agents without Auto mode).
    pub fn add_occlusion_note_type(
        &mut self,
        actor: Actor,
        now: OffsetDateTime,
    ) -> AgentResult<Submitted> {
        let change = ChangeSet {
            id: ChangeId::new(),
            actor,
            ops: vec![Op::CreateNoteType {
                note_type: occlusion::stock_note_type(),
            }],
            idempotency_key: None,
        };
        self.submit(change, WriteMode::Apply, now)
    }
}

/// A flat, safe file name: no folders, no leading dots, nothing empty.
fn clean_media_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || ":*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.');
    if cleaned.is_empty() {
        "image".into()
    } else {
        cleaned.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_names_are_flat_and_unique() {
        assert_eq!(clean_media_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_media_name("C:\\pics\\heart.png"), "heart.png");
        assert_eq!(clean_media_name(".hidden"), "hidden");
        assert_eq!(clean_media_name(""), "image");

        let dir = std::env::temp_dir().join(format!("nexti-media-{}", ChangeId::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let col = Collection::open(&dir.join("c.nexti")).unwrap();
        assert_eq!(col.add_media("heart.png", b"one").unwrap(), "heart.png");
        assert_eq!(col.add_media("heart.png", b"one").unwrap(), "heart.png");
        let other = col.add_media("heart.png", b"two").unwrap();
        assert!(
            other.starts_with("heart-") && other.ends_with(".png"),
            "{other}"
        );
        assert_eq!(std::fs::read(col.media_dir().join(&other)).unwrap(), b"two");
    }

    #[test]
    fn occlusion_note_type_is_added_once() {
        let dir = std::env::temp_dir().join(format!("nexti-io-{}", ChangeId::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut col = Collection::open(&dir.join("c.nexti")).unwrap();
        assert!(col.occlusion_note_type().unwrap().is_none());
        let now = OffsetDateTime::now_utc();
        assert_eq!(
            col.add_occlusion_note_type(Actor::User, now)
                .unwrap()
                .status,
            "applied"
        );
        assert!(col.occlusion_note_type().unwrap().is_some());
        assert!(col.add_occlusion_note_type(Actor::User, now).is_err());
        // And it can be undone like any other change.
        let last = col.last_undoable(1).unwrap();
        let undo = col.undo_change_set(&last, Actor::User).unwrap();
        col.submit(undo, nexti_core::ops::WriteMode::Apply, now)
            .unwrap();
        assert!(col.occlusion_note_type().unwrap().is_none());
    }
}
