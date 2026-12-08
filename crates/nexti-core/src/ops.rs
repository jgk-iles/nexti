//! Core operations. Agent writes are proposals by default: a diff the user
//! accepts, edits or rejects. Auto mode lets a trusted actor apply directly.

use serde::{Deserialize, Serialize};

use crate::model::*;

/// A single write against the collection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// A new deck. Its parent (the name up to the last `::`) must already
    /// exist or be created earlier in the same change.
    CreateDeck {
        deck: Deck,
    },
    /// A new note type (fields, templates and CSS), such as a stock type a
    /// fresh collection does not have yet.
    CreateNoteType {
        note_type: NoteType,
    },
    /// Change a note type: its name, fields, card templates or CSS. The
    /// kind (standard or cloze) and id stay. Notes of this type are remapped
    /// to the new fields and cards to the new templates; templates that now
    /// have content get cards. A template that still has cards cannot be
    /// removed.
    UpdateNoteType {
        note_type: NoteType,
        /// One entry per field of the new note type: the index of the old
        /// field whose values it keeps, or none for a new, empty field.
        field_map: Vec<Option<u32>>,
        /// One entry per template of the new note type: the index (card
        /// ordinal) of the old template it continues, or none for a new one.
        template_map: Vec<Option<u32>>,
    },
    AddNote {
        deck: DeckId,
        note: Note,
    },
    UpdateNoteFields {
        note: NoteId,
        fields: Vec<String>,
    },
    SetTags {
        note: NoteId,
        tags: Vec<String>,
    },
    MoveCards {
        cards: Vec<CardId>,
        deck: DeckId,
    },
    Suspend {
        cards: Vec<CardId>,
    },
    Unsuspend {
        cards: Vec<CardId>,
    },
    /// Create or replace a study options preset (limits, steps, desired
    /// retention, FSRS parameters).
    SetDeckConfig {
        config: DeckConfig,
    },
    /// A whole package brought in from another app. The rows it created are
    /// written in the same transaction; this op records that it happened, by
    /// whom, and what it added, so history shows one entry per import.
    Import(ImportSummary),
    /// A card was answered during study: FSRS rescheduled it and a review
    /// was appended to the log.
    Answer {
        card: CardId,
        rating: Rating,
        review: ReviewId,
    },
    /// Put back what an earlier applied change altered. Refused when a
    /// later applied change touched the same notes, cards, decks or presets
    /// (undo that one first). Undoing several changes is one change set
    /// with the newest first.
    Undo {
        change: ChangeId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    /// Where it came from, e.g. "anki:Japanese.apkg".
    pub source: String,
    pub decks: u32,
    pub note_types: u32,
    pub notes: u32,
    pub cards: u32,
    pub reviews: u32,
    pub media: u32,
}

/// How a batch of ops should be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteMode {
    /// Validate and return the diff, change nothing.
    DryRun,
    /// Store as a pending proposal for the user to review (agent default).
    Propose,
    /// Apply now (users, and agents or tokens with Auto mode enabled).
    Apply,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeSet {
    pub id: ChangeId,
    pub actor: Actor,
    pub ops: Vec<Op>,
    /// Client-supplied key so retried bulk writes are applied once.
    pub idempotency_key: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum OpError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("not permitted for this actor")]
    Forbidden,
}

/// Decide the effective write mode for an actor. Users always apply; agents
/// and tokens propose unless Auto mode is on for them.
pub fn effective_mode(actor: &Actor, requested: WriteMode, auto_mode: bool) -> WriteMode {
    match (actor, requested) {
        (_, WriteMode::DryRun) => WriteMode::DryRun,
        (Actor::User, m) => m,
        (_, WriteMode::Apply) if !auto_mode => WriteMode::Propose,
        (_, m) => m,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_propose_unless_auto() {
        let agent = Actor::Agent {
            name: "claude".into(),
            via: AgentChannel::Acp,
        };
        assert_eq!(
            effective_mode(&agent, WriteMode::Apply, false),
            WriteMode::Propose
        );
        assert_eq!(
            effective_mode(&agent, WriteMode::Apply, true),
            WriteMode::Apply
        );
        assert_eq!(
            effective_mode(&Actor::User, WriteMode::Apply, false),
            WriteMode::Apply
        );
    }
}
