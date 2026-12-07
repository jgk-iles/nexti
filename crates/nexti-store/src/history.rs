//! The change log: every applied, proposed, rejected or undone change, who
//! made it, and undo.
//!
//! When a change is applied, [`crate::agent::apply_ops`] captures what each
//! op is about to overwrite as [`UndoStep`]s, stored with the change. Undo is
//! itself an op ([`Op::Undo`]), so it goes through `submit` like any other
//! write: the user's undo applies at once, an agent's is proposed.
//!
//! An undo is refused when a later applied change touched the same note,
//! cards, deck or preset, so it never silently throws away later work.
//! Undo that later change first (or undo both together, newest first).

use std::collections::HashSet;

use nexti_core::ops::{ChangeSet, Op};
use nexti_core::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::collection::{AnswerUndo, CARD_COLUMNS};
use crate::{
    AgentResult, ChangeStatus, Collection, Result, StoreError, Tx, card_from_row, from_ms,
    parse_uuid,
};

/// What undoing one op restores.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub(crate) enum UndoStep {
    /// The op created this deck.
    DeleteDeck { deck: DeckId },
    /// The op created this note (and its cards).
    DeleteNote { note: NoteId },
    /// The op created this note type.
    DeleteNoteType { note_type: NoteTypeId },
    /// The op edited this note; `fields` and `tags` are the stored JSON
    /// from before. `remove_cards` were added by the edit.
    RestoreNote {
        note: NoteId,
        fields: String,
        tags: String,
        modified_ms: i64,
        #[serde(default)]
        remove_cards: Vec<CardId>,
    },
    /// The op edited this note type. `notes` were its notes then; `before`
    /// holds their fields when the edit remapped them; `ordinals` are cards
    /// renumbered (with their old ordinal); `remove_cards` were added.
    RestoreNoteType {
        note_type: Box<NoteType>,
        notes: Vec<NoteId>,
        before: Vec<NoteBefore>,
        ordinals: Vec<(CardId, u16)>,
        remove_cards: Vec<CardId>,
    },
    /// The op moved, suspended or unsuspended these cards.
    RestoreCards { cards: Vec<Card> },
    /// The op created (`previous` is none) or replaced this preset.
    RestoreConfig {
        id: DeckConfigId,
        previous: Option<DeckConfig>,
    },
}

/// A note's stored fields before a note type edit remapped them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NoteBefore {
    pub note: NoteId,
    pub fields: String,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct UndoSteps {
    pub steps: Vec<UndoStep>,
}

impl UndoStep {
    pub(crate) fn restore_note(tx: &Tx<'_>, note: NoteId) -> Result<Self> {
        let (fields, tags, modified_ms) = tx.tx.query_row(
            "SELECT fields, tags, modified_ms FROM notes WHERE id = ?1",
            [note.0.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(Self::RestoreNote {
            note,
            fields,
            tags,
            modified_ms,
            remove_cards: Vec::new(),
        })
    }

    pub(crate) fn restore_cards(tx: &Tx<'_>, cards: &[CardId]) -> Result<Self> {
        let mut stmt = tx
            .tx
            .prepare_cached(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE id = ?1"))?;
        let mut out = Vec::with_capacity(cards.len());
        for id in cards {
            let mut rows = stmt.query([id.0.to_string()])?;
            if let Some(r) = rows.next()? {
                out.push(card_from_row(r)?);
            }
        }
        Ok(Self::RestoreCards { cards: out })
    }

    pub(crate) fn restore_config(tx: &Tx<'_>, id: DeckConfigId) -> Result<Self> {
        let previous: Option<String> = tx
            .tx
            .query_row(
                "SELECT config FROM deck_configs WHERE id = ?1",
                [id.0.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Self::RestoreConfig {
            id,
            previous: previous.map(|p| serde_json::from_str(&p)).transpose()?,
        })
    }

    fn apply(&self, tx: &Tx<'_>) -> Result<()> {
        match self {
            Self::DeleteDeck { deck } => {
                let id = deck.0.to_string();
                let (name, cards): (String, i64) = tx.tx.query_row(
                    "SELECT name, (SELECT COUNT(*) FROM cards WHERE deck = ?1) FROM decks WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if cards > 0 {
                    return Err(StoreError::Undo(format!(
                        "deck {name:?} has cards in it now"
                    )));
                }
                let children: i64 = tx.tx.query_row(
                    "SELECT COUNT(*) FROM decks WHERE lower(name) LIKE lower(?1) || '::%'",
                    [&name],
                    |r| r.get(0),
                )?;
                if children > 0 {
                    return Err(StoreError::Undo(format!(
                        "deck {name:?} has decks inside it now"
                    )));
                }
                tx.tx.execute("DELETE FROM decks WHERE id = ?1", [&id])?;
            }
            Self::DeleteNoteType { note_type } => {
                let id = note_type.0.to_string();
                let notes: i64 = tx.tx.query_row(
                    "SELECT COUNT(*) FROM notes WHERE note_type = ?1",
                    [&id],
                    |r| r.get(0),
                )?;
                if notes > 0 {
                    return Err(StoreError::Undo(
                        "the note type has notes using it now".into(),
                    ));
                }
                tx.tx
                    .execute("DELETE FROM note_types WHERE id = ?1", [&id])?;
            }
            Self::DeleteNote { note } => {
                let id = note.0.to_string();
                tx.tx.execute(
                    "DELETE FROM revlog WHERE card IN (SELECT id FROM cards WHERE note = ?1)",
                    [&id],
                )?;
                tx.tx.execute("DELETE FROM cards WHERE note = ?1", [&id])?;
                tx.tx.execute("DELETE FROM notes WHERE id = ?1", [&id])?;
            }
            Self::RestoreNote {
                note,
                fields,
                tags,
                modified_ms,
                remove_cards,
            } => {
                for c in remove_cards {
                    let c = c.0.to_string();
                    tx.tx.execute("DELETE FROM revlog WHERE card = ?1", [&c])?;
                    tx.tx.execute("DELETE FROM cards WHERE id = ?1", [&c])?;
                }
                tx.tx.execute(
                    "UPDATE notes SET fields = ?2, tags = ?3, modified_ms = ?4 WHERE id = ?1",
                    params![note.0.to_string(), fields, tags, modified_ms],
                )?;
            }
            Self::RestoreNoteType {
                note_type,
                notes,
                before,
                ordinals,
                remove_cards,
            } => {
                let current = crate::agent::note_type_for(tx, note_type.id)?;
                let only_text = current.fields.len() == note_type.fields.len()
                    && current.templates.len() == note_type.templates.len()
                    && before.is_empty()
                    && ordinals.is_empty()
                    && remove_cards.is_empty();
                if !only_text {
                    let mut stmt = tx.tx.prepare("SELECT id FROM notes WHERE note_type = ?1")?;
                    let now: Vec<String> = stmt
                        .query_map([note_type.id.0.to_string()], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    let then: HashSet<String> = notes.iter().map(|n| n.0.to_string()).collect();
                    if now.iter().any(|n| !then.contains(n)) {
                        return Err(StoreError::Undo(
                            "notes of this type were added since; undo or delete them first".into(),
                        ));
                    }
                }
                for c in remove_cards {
                    let c = c.0.to_string();
                    tx.tx.execute("DELETE FROM revlog WHERE card = ?1", [&c])?;
                    tx.tx.execute("DELETE FROM cards WHERE id = ?1", [&c])?;
                }
                for (card, ordinal) in ordinals {
                    tx.tx.execute(
                        "UPDATE cards SET ordinal = ?2 WHERE id = ?1",
                        params![card.0.to_string(), ordinal],
                    )?;
                }
                for b in before {
                    tx.tx.execute(
                        "UPDATE notes SET fields = ?2, modified_ms = ?3 WHERE id = ?1",
                        params![b.note.0.to_string(), b.fields, b.modified_ms],
                    )?;
                }
                tx.update_note_type(note_type)?;
            }
            Self::RestoreCards { cards } => {
                for c in cards {
                    tx.update_card(c)?;
                }
            }
            Self::RestoreConfig { id, previous } => match previous {
                Some(config) => tx.upsert_deck_config(config)?,
                None => {
                    tx.tx.execute(
                        "UPDATE decks SET config = NULL WHERE config = ?1",
                        [id.0.to_string()],
                    )?;
                    tx.tx
                        .execute("DELETE FROM deck_configs WHERE id = ?1", [id.0.to_string()])?;
                }
            },
        }
        Ok(())
    }
}

/// One row of the change log.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub id: ChangeId,
    /// Who made it, for people: "you", "agent Claude (MCP)", "token abc".
    pub actor: String,
    #[serde(skip)]
    pub actor_raw: Actor,
    /// When it was made, or for an accepted proposal, when it was accepted.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// "applied", "proposed", "rejected" or "undone".
    pub status: String,
    /// One line for the whole change.
    pub summary: String,
    /// Whether this kind of change can be undone (it may still be refused
    /// if later changes touched the same things).
    pub undoable: bool,
}

/// How to name an actor in history.
pub fn actor_label(actor: &Actor) -> String {
    match actor {
        Actor::User => "you".into(),
        Actor::Agent { name, via } => {
            format!("agent {name} ({})", format!("{via:?}").to_uppercase())
        }
        Actor::Token { token_id } => format!("token {token_id}"),
    }
}

struct Row {
    id: ChangeId,
    actor: Actor,
    status: String,
    ops: Vec<Op>,
    at_ms: i64,
    undo: Option<String>,
}

fn load(conn: &Connection, id: ChangeId) -> Result<Option<Row>> {
    conn.query_row(
        "SELECT actor, status, ops, created_at_ms, undo FROM changes WHERE id = ?1",
        [id.0.to_string()],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        },
    )
    .optional()?
    .map(|(actor, status, ops, at_ms, undo)| {
        Ok(Row {
            id,
            actor: serde_json::from_str(&actor)?,
            status,
            ops: serde_json::from_str(&ops)?,
            at_ms,
            undo,
        })
    })
    .transpose()
}

fn kind_undoable(row: &Row) -> bool {
    row.undo.is_some()
        && !row.ops.is_empty()
        && !row
            .ops
            .iter()
            .any(|o| matches!(o, Op::Import(_) | Op::Undo { .. }))
}

/// What a change touched, as keys like `card:<id>`; two changes conflict
/// when they share one.
fn touched(conn: &Connection, ops: &[Op], undo: Option<&str>) -> Result<HashSet<String>> {
    let mut keys = HashSet::new();
    let cards_of = |note: &NoteId, keys: &mut HashSet<String>| -> Result<()> {
        let mut stmt = conn.prepare_cached("SELECT id FROM cards WHERE note = ?1")?;
        let mut rows = stmt.query([note.0.to_string()])?;
        while let Some(r) = rows.next()? {
            keys.insert(format!("card:{}", r.get::<_, String>(0)?));
        }
        Ok(())
    };
    for op in ops {
        match op {
            Op::CreateDeck { deck } => {
                keys.insert(format!("deck:{}", deck.id.0));
            }
            Op::AddNote { note, .. } => {
                keys.insert(format!("note:{}", note.id.0));
                cards_of(&note.id, &mut keys)?;
            }
            Op::UpdateNoteFields { note, .. } | Op::SetTags { note, .. } => {
                keys.insert(format!("note:{}", note.0));
            }
            Op::MoveCards { cards, .. } | Op::Suspend { cards } | Op::Unsuspend { cards } => {
                keys.extend(cards.iter().map(|c| format!("card:{}", c.0)));
            }
            Op::Answer { card, .. } => {
                keys.insert(format!("card:{}", card.0));
            }
            Op::SetDeckConfig { config } => {
                keys.insert(format!("config:{}", config.id.0));
            }
            Op::CreateNoteType { note_type } | Op::UpdateNoteType { note_type, .. } => {
                keys.insert(format!("note_type:{}", note_type.id.0));
            }
            Op::Import(_) | Op::Undo { .. } => {}
        }
    }
    // Cards an edit added go away on undo, so later work on them counts.
    if let Some(undo) = undo
        && let Ok(steps) = serde_json::from_str::<UndoSteps>(undo)
    {
        for step in steps.steps {
            match step {
                UndoStep::RestoreNote { remove_cards, .. } => {
                    keys.extend(remove_cards.iter().map(|c| format!("card:{}", c.0)));
                }
                UndoStep::RestoreNoteType {
                    before,
                    ordinals,
                    remove_cards,
                    ..
                } => {
                    keys.extend(before.iter().map(|b| format!("note:{}", b.note.0)));
                    keys.extend(ordinals.iter().map(|(c, _)| format!("card:{}", c.0)));
                    keys.extend(remove_cards.iter().map(|c| format!("card:{}", c.0)));
                }
                _ => {}
            }
        }
    }
    Ok(keys)
}

/// Why `id` cannot be undone now, treating `also_undone` as already undone.
fn check(conn: &Connection, id: ChangeId, also_undone: &[ChangeId]) -> Result<Row> {
    let row = load(conn, id)?.ok_or_else(|| StoreError::Undo("no such change".into()))?;
    if row.status != ChangeStatus::Applied.as_str() {
        return Err(StoreError::Undo(format!("the change is {}", row.status)));
    }
    if !kind_undoable(&row) {
        return Err(StoreError::Undo(
            "this kind of change (an import, or an undo) cannot be undone".into(),
        ));
    }
    let mine = touched(conn, &row.ops, row.undo.as_deref())?;
    let mut stmt = conn.prepare_cached(
        "SELECT id, ops FROM changes
         WHERE status = 'applied' AND (created_at_ms > ?1 OR (created_at_ms = ?1 AND id > ?2))
         ORDER BY created_at_ms, id",
    )?;
    let mut rows = stmt.query(params![row.at_ms, id.0.to_string()])?;
    while let Some(r) = rows.next()? {
        let later = ChangeId(parse_uuid(&r.get::<_, String>(0)?)?);
        if also_undone.contains(&later) {
            continue;
        }
        let ops: Vec<Op> = serde_json::from_str(&r.get::<_, String>(1)?)?;
        if !touched(conn, &ops, None)?.is_disjoint(&mine) {
            return Err(StoreError::Undo(format!(
                "a later change ({}) touched the same notes or cards; undo it first",
                later.0.simple().to_string().get(..8).unwrap_or_default()
            )));
        }
    }
    Ok(row)
}

/// Undo one change inside a transaction (from `apply_ops`).
pub(crate) fn undo_in_tx(tx: &Tx<'_>, id: ChangeId) -> Result<()> {
    let row = check(&tx.tx, id, &[])?;
    let undo = row.undo.as_deref().unwrap_or_default();
    if row.ops.iter().any(|o| matches!(o, Op::Answer { .. })) {
        serde_json::from_str::<AnswerUndo>(undo)?.restore(tx)?;
    } else {
        let steps: UndoSteps = serde_json::from_str(undo)?;
        for step in steps.steps.iter().rev() {
            step.apply(tx)?;
        }
    }
    tx.set_change_status(id, ChangeStatus::Undone)
}

impl Collection {
    /// The change log, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self
            .store
            .conn
            .prepare("SELECT id FROM changes ORDER BY created_at_ms DESC, id DESC LIMIT ?1")?;
        let ids = stmt
            .query_map([limit as i64], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(e) = self.history_entry(ChangeId(parse_uuid(&id)?))? {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// One change from the log.
    pub fn history_entry(&self, id: ChangeId) -> Result<Option<HistoryEntry>> {
        let Some(row) = load(&self.store.conn, id)? else {
            return Ok(None);
        };
        let mut lines = self.describe_all(&row.ops);
        // A note type edit is described against the note type as it was
        // before; once applied, that is only in the undo data.
        if row.status == ChangeStatus::Applied.as_str()
            && let Some(steps) = row
                .undo
                .as_deref()
                .and_then(|u| serde_json::from_str::<UndoSteps>(u).ok())
        {
            for (line, op) in lines.iter_mut().zip(&row.ops) {
                if let Op::UpdateNoteType {
                    note_type,
                    field_map,
                    template_map,
                } = op
                    && let Some(old) = steps.steps.iter().find_map(|s| match s {
                        UndoStep::RestoreNoteType { note_type: old, .. }
                            if old.id == note_type.id =>
                        {
                            Some(old)
                        }
                        _ => None,
                    })
                {
                    *line = crate::note_types::describe_update(
                        Some(old),
                        note_type,
                        field_map,
                        template_map,
                    );
                }
            }
        }
        let summary = match lines.len() {
            0 => "Empty change".to_owned(),
            1 => lines[0].clone(),
            n => format!("{} and {} more", lines[0], n - 1),
        };
        Ok(Some(HistoryEntry {
            id: row.id,
            actor: actor_label(&row.actor),
            undoable: row.status == ChangeStatus::Applied.as_str() && kind_undoable(&row),
            actor_raw: row.actor,
            at: from_ms(row.at_ms)?,
            status: row.status,
            summary,
        }))
    }

    /// Check a change can be undone now; `also_undone` are changes undone
    /// earlier in the same change set.
    pub(crate) fn check_undoable(&self, id: ChangeId, also_undone: &[ChangeId]) -> AgentResult<()> {
        check(&self.store.conn, id, also_undone)?;
        Ok(())
    }

    /// The change set that undoes `ids`, newest first, ready to `submit`.
    pub fn undo_change_set(&self, ids: &[ChangeId], actor: Actor) -> Result<ChangeSet> {
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            let row = load(&self.store.conn, *id)?
                .ok_or_else(|| StoreError::Undo("no such change".into()))?;
            rows.push((row.at_ms, row.id));
        }
        rows.sort_by(|a, b| b.cmp(a));
        rows.dedup();
        Ok(ChangeSet {
            id: ChangeId::new(),
            actor,
            ops: rows
                .into_iter()
                .map(|(_, change)| Op::Undo { change })
                .collect(),
            idempotency_key: None,
        })
    }

    /// The newest `n` applied changes that can be undone, newest first.
    pub fn last_undoable(&self, n: usize) -> Result<Vec<ChangeId>> {
        let mut stmt = self.store.conn.prepare(
            "SELECT id FROM changes WHERE status = 'applied' AND undo IS NOT NULL
             ORDER BY created_at_ms DESC, id DESC",
        )?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for id in ids {
            if out.len() == n {
                break;
            }
            let id = ChangeId(parse_uuid(&id)?);
            if let Some(row) = load(&self.store.conn, id)?
                && kind_undoable(&row)
            {
                out.push(id);
            }
        }
        Ok(out)
    }
}
