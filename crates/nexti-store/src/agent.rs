//! Writes from agents and tokens (M4.4/M5.1 core): validate a ChangeSet,
//! then dry-run it, store it as a proposal for the user, or apply it, per
//! `ops::effective_mode`. Plus the reads agents need: note types, note
//! search, note details and card previews.
//!
//! Every surface (MCP now, REST next) calls these; none writes on its own.

use std::collections::{BTreeMap, HashMap};

use nexti_core::ops::{ChangeSet, Op, OpError, WriteMode, effective_mode};
use nexti_core::render::{CardContext, RenderedCard, card_ordinals, render_card, strip_html};
use nexti_core::*;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use time::OffsetDateTime;

use crate::{ChangeStatus, Collection, Result, StoreError, Tx, from_ms, parse_uuid, to_ms};

/// What happened to a submitted change.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Submitted {
    pub change_id: ChangeId,
    /// "dry_run", "proposed" or "applied".
    pub status: &'static str,
    /// One line per op, as the user will see it.
    pub summary: Vec<String>,
}

/// A change waiting for the user.
#[derive(Debug, Clone, Serialize)]
pub struct Proposal {
    pub change: ChangeSet,
    pub created_at: OffsetDateTime,
    pub summary: Vec<String>,
}

/// A note as agents see it: fields by name.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteView {
    pub id: NoteId,
    pub note_type: String,
    pub decks: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub tags: Vec<String>,
    pub cards: usize,
}

/// Errors an agent can act on (bad names, empty notes), kept apart from
/// storage failures.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error(transparent)]
    Op(#[from] OpError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub type AgentResult<T> = std::result::Result<T, AgentError>;

fn invalid(msg: impl Into<String>) -> AgentError {
    AgentError::Op(OpError::Invalid(msg.into()))
}

impl Collection {
    /// Whether Auto mode (apply without review) is on for an actor.
    pub fn auto_mode(&self, actor: &Actor) -> Result<bool> {
        let key = format!("auto_mode:{}", actor_key(actor));
        let v: Option<String> = self
            .store
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(v.as_deref() == Some("true"))
    }

    pub fn set_auto_mode(&mut self, actor: &Actor, on: bool) -> Result<()> {
        let key = format!("auto_mode:{}", actor_key(actor));
        self.store.conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, if on { "true" } else { "false" }],
        )?;
        Ok(())
    }

    /// Build an `AddNote` op from names, as agents and forms supply them.
    pub fn new_note_op(
        &self,
        deck: &str,
        note_type: &str,
        fields: &BTreeMap<String, String>,
        tags: Vec<String>,
    ) -> AgentResult<Op> {
        let nt = self.note_type_by_name(note_type)?;
        let deck = self
            .store
            .decks()?
            .into_iter()
            .find(|d| d.name == deck)
            .ok_or_else(|| invalid(format!("no deck named {deck:?}; use list_decks")))?;
        let names: Vec<&str> = nt.fields.iter().map(|f| f.name.as_str()).collect();
        if let Some(unknown) = fields.keys().find(|k| !names.contains(&k.as_str())) {
            return Err(invalid(format!(
                "note type {:?} has no field {unknown:?}; its fields are {names:?}",
                nt.name
            )));
        }
        let values: Vec<String> = names
            .iter()
            .map(|n| fields.get(*n).cloned().unwrap_or_default())
            .collect();
        Ok(Op::AddNote {
            deck: deck.id,
            note: Note {
                id: NoteId::new(),
                guid: uuid::Uuid::now_v7().simple().to_string(),
                note_type: nt.id,
                fields: values,
                tags,
                modified: OffsetDateTime::now_utc(),
            },
        })
    }

    /// Validate, then dry-run, propose or apply a change.
    pub fn submit(
        &mut self,
        change: ChangeSet,
        requested: WriteMode,
        now: OffsetDateTime,
    ) -> AgentResult<Submitted> {
        if change.ops.is_empty() {
            return Err(invalid("no changes"));
        }
        if let Some(key) = &change.idempotency_key {
            let existing: Option<String> = self
                .store
                .conn
                .query_row(
                    "SELECT id FROM changes WHERE idempotency_key = ?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(StoreError::from)?;
            if let Some(id) = existing {
                return Err(invalid(format!(
                    "a change with this idempotency key was already submitted ({id})"
                )));
            }
        }
        let summary = change
            .ops
            .iter()
            .map(|op| self.validate(op))
            .collect::<AgentResult<Vec<_>>>()?;
        let auto = self.auto_mode(&change.actor)?;
        let mode = effective_mode(&change.actor, requested, auto);
        let status = match mode {
            WriteMode::DryRun => "dry_run",
            WriteMode::Propose => {
                let tx = self.store.begin()?;
                tx.record_change(&change, ChangeStatus::Proposed)?;
                tx.commit()?;
                "proposed"
            }
            WriteMode::Apply => {
                let tx = self.store.begin()?;
                apply_ops(&tx, &change.ops, now)?;
                tx.record_change(&change, ChangeStatus::Applied)?;
                tx.commit()?;
                "applied"
            }
        };
        Ok(Submitted {
            change_id: change.id,
            status,
            summary,
        })
    }

    /// Changes waiting for the user, oldest first.
    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        let mut stmt = self.store.conn.prepare(
            "SELECT id, actor, ops, idempotency_key, created_at_ms FROM changes
             WHERE status = 'proposed' ORDER BY created_at_ms, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, actor, ops, key, at) = row?;
            let change = ChangeSet {
                id: ChangeId(parse_uuid(&id)?),
                actor: serde_json::from_str(&actor)?,
                ops: serde_json::from_str(&ops)?,
                idempotency_key: key,
            };
            let summary = change.ops.iter().map(|op| self.describe(op)).collect();
            out.push(Proposal {
                change,
                created_at: from_ms(at)?,
                summary,
            });
        }
        Ok(out)
    }

    /// Changes whenever another connection (the MCP server, the CLI) commits
    /// to the file, so an open app knows to refresh.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self
            .store
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    pub fn proposal_count(&self) -> Result<i64> {
        Ok(self.store.conn.query_row(
            "SELECT COUNT(*) FROM changes WHERE status = 'proposed'",
            [],
            |r| r.get(0),
        )?)
    }

    /// Status of a change: "proposed", "applied", "rejected", "undone".
    pub fn change_status(&self, id: ChangeId) -> Result<Option<String>> {
        Ok(self
            .store
            .conn
            .query_row(
                "SELECT status FROM changes WHERE id = ?1",
                [id.0.to_string()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Accept a proposal: apply its ops now (re-validated, since the
    /// collection may have changed since it was proposed).
    pub fn accept(&mut self, id: ChangeId, now: OffsetDateTime) -> AgentResult<()> {
        let proposal = self
            .proposals()?
            .into_iter()
            .find(|p| p.change.id == id)
            .ok_or_else(|| invalid("no such pending proposal"))?;
        for op in &proposal.change.ops {
            self.validate(op)?;
        }
        let tx = self.store.begin()?;
        apply_ops(&tx, &proposal.change.ops, now)?;
        tx.set_change_status(id, ChangeStatus::Applied)?;
        tx.commit()?;
        Ok(())
    }

    pub fn reject(&mut self, id: ChangeId) -> AgentResult<()> {
        if self.change_status(id)?.as_deref() != Some("proposed") {
            return Err(invalid("no such pending proposal"));
        }
        let tx = self.store.begin()?;
        tx.set_change_status(id, ChangeStatus::Rejected)?;
        tx.commit()?;
        Ok(())
    }

    /// Search notes. Space-separated terms, all must match:
    /// `deck:Name` (with subdecks), `tag:name`, `note:Type`, anything else is
    /// a case-insensitive match on field text. The full Anki search syntax
    /// comes with M3.1.
    pub fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteView>> {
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
        let mut note_decks: HashMap<NoteId, (Vec<String>, usize)> = HashMap::new();
        {
            let mut stmt = self.store.conn.prepare("SELECT note, deck FROM cards")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let note = NoteId(parse_uuid(&r.get::<_, String>(0)?)?);
                let deck = DeckId(parse_uuid(&r.get::<_, String>(1)?)?);
                let entry = note_decks.entry(note).or_default();
                entry.1 += 1;
                if let Some(name) = decks.get(&deck)
                    && !entry.0.contains(name)
                {
                    entry.0.push(name.clone());
                }
            }
        }
        let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut out = Vec::new();
        for note in self.store.notes()? {
            let Some(nt) = note_types.get(&note.note_type) else {
                continue;
            };
            let (deck_names, cards) = note_decks.get(&note.id).cloned().unwrap_or_default();
            let text = note
                .fields
                .iter()
                .map(|f| strip_html(f).to_lowercase())
                .collect::<Vec<_>>()
                .join("\u{1f}");
            let matches = terms.iter().all(|t| {
                if let Some(d) = t.strip_prefix("deck:") {
                    deck_names.iter().any(|n| {
                        let n = n.to_lowercase();
                        n == d || n.starts_with(&format!("{d}::"))
                    })
                } else if let Some(tag) = t.strip_prefix("tag:") {
                    note.tags.iter().any(|x| {
                        let x = x.to_lowercase();
                        x == tag || x.starts_with(&format!("{tag}::"))
                    })
                } else if let Some(n) = t.strip_prefix("note:") {
                    nt.name.to_lowercase() == n
                } else {
                    text.contains(t.as_str())
                }
            });
            if !matches {
                continue;
            }
            out.push(note_view(&note, nt, deck_names, cards));
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn note(&self, id: NoteId) -> AgentResult<NoteView> {
        let id_str = id.0.to_string();
        self.search_notes("", usize::MAX)?
            .into_iter()
            .find(|n| n.id.0.to_string() == id_str)
            .ok_or_else(|| invalid("no such note"))
    }

    /// Render the first card a note would produce, without saving anything.
    pub fn preview_note(
        &self,
        note_type: &str,
        fields: &BTreeMap<String, String>,
    ) -> AgentResult<Vec<RenderedCard>> {
        let nt = self.note_type_by_name(note_type)?;
        let values: Vec<String> = nt
            .fields
            .iter()
            .map(|f| fields.get(&f.name).cloned().unwrap_or_default())
            .collect();
        let ords = card_ordinals(&nt, &values);
        if ords.is_empty() {
            return Err(invalid("these fields would not produce any cards"));
        }
        Ok(ords
            .into_iter()
            .map(|ordinal| {
                render_card(&CardContext {
                    note_type: &nt,
                    fields: &values,
                    tags: &[],
                    deck: "",
                    ordinal,
                    flag: 0,
                })
            })
            .collect())
    }

    pub(crate) fn note_type_by_name(&self, name: &str) -> AgentResult<NoteType> {
        let all = self.store.note_types()?;
        let names: Vec<String> = all.iter().map(|n| n.name.clone()).collect();
        all.into_iter()
            .find(|n| n.name == name)
            .ok_or_else(|| invalid(format!("no note type named {name:?}; available: {names:?}")))
    }

    /// Check an op can be applied; returns its one-line description.
    fn validate(&self, op: &Op) -> AgentResult<String> {
        match op {
            Op::AddNote { deck, note } => {
                if !self.store.decks()?.iter().any(|d| d.id == *deck) {
                    return Err(invalid("deck does not exist"));
                }
                let nt = self
                    .store
                    .note_types()?
                    .into_iter()
                    .find(|n| n.id == note.note_type)
                    .ok_or_else(|| invalid("note type does not exist"))?;
                if note.fields.len() != nt.fields.len() {
                    return Err(invalid(format!(
                        "note type {:?} has {} fields, got {}",
                        nt.name,
                        nt.fields.len(),
                        note.fields.len()
                    )));
                }
                if card_ordinals(&nt, &note.fields).is_empty() {
                    return Err(invalid(format!(
                        "this note would make no cards: fill the fields its card fronts use (note type {:?})",
                        nt.name
                    )));
                }
            }
            Op::UpdateNoteFields { note, fields } => {
                let view = self.note(*note)?;
                if view.fields.len() != fields.len() {
                    return Err(invalid(format!(
                        "note has {} fields, got {}",
                        view.fields.len(),
                        fields.len()
                    )));
                }
            }
            Op::SetTags { note, .. } => {
                self.note(*note)?;
            }
            Op::MoveCards { deck, .. } => {
                if !self.store.decks()?.iter().any(|d| d.id == *deck) {
                    return Err(invalid("deck does not exist"));
                }
            }
            Op::Suspend { .. } | Op::Unsuspend { .. } => {}
            Op::Import(_) | Op::Answer { .. } => {
                return Err(invalid("this kind of change cannot be submitted"));
            }
        }
        Ok(self.describe(op))
    }

    /// One line describing an op for the review screen.
    pub fn describe(&self, op: &Op) -> String {
        let deck_name = |id: &DeckId| {
            self.store
                .decks()
                .ok()
                .and_then(|d| d.into_iter().find(|d| d.id == *id).map(|d| d.name))
                .unwrap_or_else(|| "?".into())
        };
        let nt = |id: &NoteTypeId| {
            self.store
                .note_types()
                .ok()
                .and_then(|n| n.into_iter().find(|n| n.id == *id))
        };
        let short = |s: &str| {
            let t = strip_html(s);
            let t = t.trim();
            if t.chars().count() > 60 {
                format!("{}…", t.chars().take(60).collect::<String>())
            } else {
                t.to_owned()
            }
        };
        match op {
            Op::AddNote { deck, note } => {
                let fields = match nt(&note.note_type) {
                    Some(nt) => nt
                        .fields
                        .iter()
                        .zip(&note.fields)
                        .filter(|(_, v)| !v.is_empty())
                        .map(|(f, v)| format!("{}: {}", f.name, short(v)))
                        .collect::<Vec<_>>()
                        .join(" · "),
                    None => String::new(),
                };
                let tags = if note.tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", note.tags.join(" "))
                };
                format!("Add to {}: {fields}{tags}", deck_name(deck))
            }
            Op::UpdateNoteFields { note, fields } => {
                let first = fields.first().map(|f| short(f)).unwrap_or_default();
                format!("Edit note {}: {first}", short_id(&note.0))
            }
            Op::SetTags { note, tags } => {
                format!("Set tags on note {}: {}", short_id(&note.0), tags.join(" "))
            }
            Op::MoveCards { cards, deck } => {
                format!("Move {} cards to {}", cards.len(), deck_name(deck))
            }
            Op::Suspend { cards } => format!("Suspend {} cards", cards.len()),
            Op::Unsuspend { cards } => format!("Unsuspend {} cards", cards.len()),
            Op::Import(s) => format!("Import {}", s.source),
            Op::Answer { rating, .. } => format!("Answer a card ({rating:?})"),
        }
    }
}

fn short_id(id: &uuid::Uuid) -> String {
    id.simple().to_string()[..8].to_owned()
}

fn actor_key(actor: &Actor) -> String {
    match actor {
        Actor::User => "user".into(),
        Actor::Agent { name, via } => format!("agent:{via:?}:{name}").to_lowercase(),
        Actor::Token { token_id } => format!("token:{token_id}"),
    }
}

fn note_view(note: &Note, nt: &NoteType, decks: Vec<String>, cards: usize) -> NoteView {
    NoteView {
        id: note.id,
        note_type: nt.name.clone(),
        decks,
        fields: nt
            .fields
            .iter()
            .zip(&note.fields)
            .map(|(f, v)| (f.name.clone(), v.clone()))
            .collect(),
        tags: note.tags.clone(),
        cards,
    }
}

/// Apply validated ops inside a transaction.
fn apply_ops(tx: &Tx<'_>, ops: &[Op], now: OffsetDateTime) -> Result<()> {
    for op in ops {
        match op {
            Op::AddNote { deck, note } => {
                let note_type = note_type_for(tx, note.note_type)?;
                let mut note = note.clone();
                note.modified = now;
                tx.insert_note(&note)?;
                let next_pos: u32 = tx.tx.query_row(
                    "SELECT COALESCE(MAX(new_position), 0) + 1 FROM cards",
                    [],
                    |r| r.get(0),
                )?;
                for ordinal in card_ordinals(&note_type, &note.fields) {
                    let target = note_type
                        .templates
                        .get(ordinal as usize)
                        .and_then(|t| t.target_deck)
                        .filter(|_| note_type.kind == NoteTypeKind::Standard)
                        .unwrap_or(*deck);
                    tx.insert_card(&Card {
                        id: CardId::new(),
                        note: note.id,
                        deck: target,
                        ordinal,
                        state: CardState::New,
                        queue: Queue::Active,
                        due: None,
                        new_position: Some(next_pos),
                        interval_days: 0,
                        ease_factor: 2.5,
                        reps: 0,
                        lapses: 0,
                        remaining_steps: 0,
                        memory: None,
                        desired_retention: None,
                        last_review: None,
                        flags: 0,
                    })?;
                }
            }
            Op::UpdateNoteFields { note, fields } => {
                tx.tx.execute(
                    "UPDATE notes SET fields = ?2, modified_ms = ?3 WHERE id = ?1",
                    params![
                        note.0.to_string(),
                        serde_json::to_string(fields)?,
                        to_ms(now)
                    ],
                )?;
                // New cloze numbers or newly filled templates add cards.
                add_missing_cards(tx, *note)?;
            }
            Op::SetTags { note, tags } => {
                tx.tx.execute(
                    "UPDATE notes SET tags = ?2, modified_ms = ?3 WHERE id = ?1",
                    params![note.0.to_string(), serde_json::to_string(tags)?, to_ms(now)],
                )?;
            }
            Op::MoveCards { cards, deck } => {
                for c in cards {
                    tx.tx.execute(
                        "UPDATE cards SET deck = ?2 WHERE id = ?1",
                        params![c.0.to_string(), deck.0.to_string()],
                    )?;
                }
            }
            Op::Suspend { cards } | Op::Unsuspend { cards } => {
                let queue = if matches!(op, Op::Suspend { .. }) {
                    "suspended"
                } else {
                    "active"
                };
                for c in cards {
                    tx.tx.execute(
                        "UPDATE cards SET queue = ?2 WHERE id = ?1",
                        params![c.0.to_string(), queue],
                    )?;
                }
            }
            Op::Import(_) | Op::Answer { .. } => {}
        }
    }
    Ok(())
}

fn note_type_for(tx: &Tx<'_>, id: NoteTypeId) -> Result<NoteType> {
    let (name, kind, fields, templates, css, sort_field, latex): (
        String,
        String,
        String,
        String,
        String,
        u32,
        String,
    ) = tx.tx.query_row(
        "SELECT name, kind, fields, templates, css, sort_field, latex FROM note_types WHERE id = ?1",
        [id.0.to_string()],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )?;
    Ok(NoteType {
        id,
        name,
        kind: if kind == "cloze" {
            NoteTypeKind::Cloze
        } else {
            NoteTypeKind::Standard
        },
        fields: serde_json::from_str(&fields)?,
        templates: serde_json::from_str(&templates)?,
        css,
        sort_field,
        latex: serde_json::from_str(&latex)?,
    })
}

fn add_missing_cards(tx: &Tx<'_>, note: NoteId) -> Result<()> {
    let (nt_id, fields): (String, String) = tx.tx.query_row(
        "SELECT note_type, fields FROM notes WHERE id = ?1",
        [note.0.to_string()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let nt = note_type_for(tx, NoteTypeId(parse_uuid(&nt_id)?))?;
    let fields: Vec<String> = serde_json::from_str(&fields)?;
    let mut existing = Vec::new();
    let mut deck = None;
    {
        let mut stmt = tx
            .tx
            .prepare("SELECT ordinal, deck FROM cards WHERE note = ?1")?;
        let mut rows = stmt.query([note.0.to_string()])?;
        while let Some(r) = rows.next()? {
            existing.push(r.get::<_, u16>(0)?);
            deck = Some(r.get::<_, String>(1)?);
        }
    }
    let Some(deck) = deck else { return Ok(()) };
    let deck = DeckId(parse_uuid(&deck)?);
    for ordinal in card_ordinals(&nt, &fields) {
        if existing.contains(&ordinal) {
            continue;
        }
        let next_pos: u32 = tx.tx.query_row(
            "SELECT COALESCE(MAX(new_position), 0) + 1 FROM cards",
            [],
            |r| r.get(0),
        )?;
        tx.insert_card(&Card {
            id: CardId::new(),
            note,
            deck,
            ordinal,
            state: CardState::New,
            queue: Queue::Active,
            due: None,
            new_position: Some(next_pos),
            interval_days: 0,
            ease_factor: 2.5,
            reps: 0,
            lapses: 0,
            remaining_steps: 0,
            memory: None,
            desired_retention: None,
            last_review: None,
            flags: 0,
        })?;
    }
    Ok(())
}
