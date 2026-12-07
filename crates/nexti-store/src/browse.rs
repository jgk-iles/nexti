//! The card browser: one row per card matching a search, with what a table
//! needs (sort field, deck, due, interval, difficulty, tags), and ops for
//! the browser's bulk actions. Every surface that lists cards for people
//! uses this.

use std::collections::{BTreeSet, HashMap};

use nexti_core::ops::Op;
use nexti_core::render::strip_html;
use nexti_core::*;
use serde::Serialize;
use time::OffsetDateTime;

use crate::{AgentResult, Collection, Result};

/// One card in the browser.
#[derive(Debug, Clone, Serialize)]
pub struct BrowseRow {
    pub card: CardId,
    pub note: NoteId,
    /// The note's sort field as plain text (cut to 200 characters).
    pub sort_field: String,
    /// The card template's name, or "Cloze N".
    pub card_name: String,
    pub note_type: String,
    pub deck: String,
    /// new, learning, review or relearning.
    pub state: String,
    /// active, suspended, buried_sibling or buried_manual.
    pub queue: String,
    #[serde(with = "time::serde::rfc3339::option")]
    pub due: Option<OffsetDateTime>,
    pub interval_days: u32,
    /// FSRS difficulty, 1 to 10.
    pub difficulty: Option<f32>,
    pub reps: u32,
    pub lapses: u32,
    pub tags: Vec<String>,
}

/// Search results, with how many matched in all.
#[derive(Debug, Clone, Serialize)]
pub struct Browse {
    pub rows: Vec<BrowseRow>,
    pub total: usize,
}

fn snake<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl Collection {
    /// Cards matching `query` (Anki search syntax), up to `limit` rows,
    /// in the order the collection stores them.
    pub fn browse(&self, query: &str, limit: usize) -> Result<Browse> {
        let cards = self.search_cards(query, OffsetDateTime::now_utc())?;
        let note_types: HashMap<NoteTypeId, NoteType> = self
            .store
            .note_types()?
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let decks: HashMap<DeckId, String> = self
            .store
            .decks()?
            .into_iter()
            .map(|d| (d.id, d.name))
            .collect();
        let wanted: BTreeSet<NoteId> = cards.iter().take(limit).map(|c| c.note).collect();
        let notes: HashMap<NoteId, Note> = self
            .store
            .notes()?
            .into_iter()
            .filter(|n| wanted.contains(&n.id))
            .map(|n| (n.id, n))
            .collect();
        let total = cards.len();
        let rows = cards
            .into_iter()
            .take(limit)
            .filter_map(|c| {
                let note = notes.get(&c.note)?;
                let nt = note_types.get(&note.note_type)?;
                let sort = note
                    .fields
                    .get(nt.sort_field as usize)
                    .or(note.fields.first())
                    .map(|f| strip_html(f))
                    .unwrap_or_default();
                let card_name = match nt.kind {
                    NoteTypeKind::Cloze => format!("Cloze {}", c.ordinal + 1),
                    NoteTypeKind::Standard => nt
                        .templates
                        .get(c.ordinal as usize)
                        .map(|t| t.name.clone())
                        .unwrap_or_else(|| format!("Card {}", c.ordinal + 1)),
                };
                Some(BrowseRow {
                    card: c.id,
                    note: c.note,
                    sort_field: sort.trim().chars().take(200).collect(),
                    card_name,
                    note_type: nt.name.clone(),
                    deck: decks.get(&c.deck).cloned().unwrap_or_default(),
                    state: snake(&c.state),
                    queue: snake(&c.queue),
                    due: c.due,
                    interval_days: c.interval_days,
                    difficulty: c.memory.map(|m| m.difficulty),
                    reps: c.reps,
                    lapses: c.lapses,
                    tags: note.tags.clone(),
                })
            })
            .collect();
        Ok(Browse { rows, total })
    }

    /// Ops that add `add` and remove `remove` tags on these notes (case is
    /// ignored when matching, as in Anki). Notes whose tags would not change
    /// are left out.
    pub fn change_tags_ops(
        &self,
        notes: &[NoteId],
        add: &[String],
        remove: &[String],
    ) -> AgentResult<Vec<Op>> {
        let clean = |tags: &[String]| -> Vec<String> {
            tags.iter()
                .flat_map(|t| t.split_whitespace())
                .map(str::to_owned)
                .collect()
        };
        let (add, remove) = (clean(add), clean(remove));
        let wanted: BTreeSet<NoteId> = notes.iter().copied().collect();
        let mut ops = Vec::new();
        for note in self.store.notes()? {
            if !wanted.contains(&note.id) {
                continue;
            }
            let mut tags: Vec<String> = note
                .tags
                .iter()
                .filter(|t| !remove.iter().any(|r| r.eq_ignore_ascii_case(t)))
                .cloned()
                .collect();
            for a in &add {
                if !tags.iter().any(|t| t.eq_ignore_ascii_case(a)) {
                    tags.push(a.clone());
                }
            }
            if tags != note.tags {
                ops.push(Op::SetTags {
                    note: note.id,
                    tags,
                });
            }
        }
        Ok(ops)
    }
}
