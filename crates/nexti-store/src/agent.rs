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

use crate::history::{NoteBefore, UndoStep, UndoSteps};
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
    /// One entry per op, with the detail a review screen needs.
    pub items: Vec<ProposalItem>,
}

/// One op of a proposal, spelled out for review: which deck and note type,
/// every field (with the old value for edits), tags, and a rendered card.
#[derive(Debug, Clone, Serialize)]
pub struct ProposalItem {
    /// Position in the proposal's ops; pass it to `accept_items` or
    /// `reject_items`.
    pub index: usize,
    /// "create_deck", "add_note", "update_note", "set_tags", "move_cards",
    /// "suspend", "unsuspend" or "other".
    pub kind: &'static str,
    /// The same one line as `Proposal::summary`.
    pub summary: String,
    pub deck: Option<String>,
    pub note_type: Option<String>,
    /// Every field of the note, in note-type order. Empty for ops that are
    /// not about one note's content.
    pub fields: Vec<FieldValue>,
    /// Tags after the change.
    pub tags: Vec<String>,
    /// Tags before the change, for tag edits.
    pub old_tags: Option<Vec<String>>,
    /// How many cards the note makes (new notes) or has (edits).
    pub cards: usize,
    /// The note's first card, rendered with the new values. Large, so it
    /// is left out of serialized output (agents have `preview_card`).
    #[serde(skip_serializing)]
    pub preview: Option<RenderedCard>,
}

/// A field's value, plus what it was before when an edit changes it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldValue {
    pub name: String,
    pub value: String,
    /// Set only when an edit changes this field.
    pub old: Option<String>,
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
    /// The caller (a token) is not allowed to do this.
    #[error("not allowed for this token: {0}")]
    Forbidden(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub type AgentResult<T> = std::result::Result<T, AgentError>;

impl From<rusqlite::Error> for AgentError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(StoreError::Sqlite(e))
    }
}

impl From<serde_json::Error> for AgentError {
    fn from(e: serde_json::Error) -> Self {
        Self::Store(StoreError::Json(e))
    }
}

pub(crate) fn invalid(msg: impl Into<String>) -> AgentError {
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
        let deck = self.find_deck(deck)?.ok_or_else(|| {
            invalid(format!(
                "no deck named {deck:?}; use list_decks, or create_deck to propose a new one"
            ))
        })?;
        self.note_op_in(deck.id, note_type, fields, tags)
    }

    /// Ops that add notes to a deck by name, proposing the deck (and any
    /// missing parents) first when it doesn't exist yet.
    pub fn add_notes_ops(
        &self,
        deck: &str,
        note_type: &str,
        notes: Vec<(BTreeMap<String, String>, Vec<String>)>,
    ) -> AgentResult<Vec<Op>> {
        let (deck, mut ops) = self.deck_ops(deck)?;
        for (i, (fields, tags)) in notes.into_iter().enumerate() {
            let op = self
                .note_op_in(deck, note_type, &fields, tags)
                .map_err(|e| invalid(format!("note {}: {e}", i + 1)))?;
            ops.push(op);
        }
        Ok(ops)
    }

    /// Ops that create a deck by its full name ("Spanish::Restaurant"),
    /// with any missing parent decks. Errors if it already exists.
    pub fn create_deck_ops(&self, name: &str) -> AgentResult<Vec<Op>> {
        let (_, ops) = self.deck_ops(name)?;
        if ops.is_empty() {
            return Err(invalid(format!("a deck named {name:?} already exists")));
        }
        Ok(ops)
    }

    /// The deck with this name (ignoring case, as Anki does), if any.
    /// Ops that change some fields (by name; others keep their value)
    /// and/or replace the tags of a note.
    pub fn update_note_ops(
        &self,
        id: NoteId,
        fields: &BTreeMap<String, String>,
        tags: Option<Vec<String>>,
    ) -> AgentResult<Vec<Op>> {
        let note = self.note(id)?;
        let mut ops = Vec::new();
        if !fields.is_empty() {
            if let Some(k) = fields.keys().find(|k| !note.fields.contains_key(*k)) {
                let names: Vec<_> = note.fields.keys().collect();
                return Err(invalid(format!(
                    "this note has no field {k:?}; its fields are {names:?}"
                )));
            }
            let nt = self.note_type_by_name(&note.note_type)?;
            let fields = nt
                .fields
                .iter()
                .map(|f| {
                    fields
                        .get(&f.name)
                        .or(note.fields.get(&f.name))
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            ops.push(Op::UpdateNoteFields { note: id, fields });
        }
        if let Some(tags) = tags {
            ops.push(Op::SetTags { note: id, tags });
        }
        if ops.is_empty() {
            return Err(invalid("nothing to change: give fields and/or tags"));
        }
        Ok(ops)
    }

    /// A deck by name (case-insensitive).
    pub fn deck_by_name(&self, name: &str) -> AgentResult<Deck> {
        self.find_deck(name)?
            .ok_or_else(|| invalid(format!("no deck named {name:?}")))
    }

    fn find_deck(&self, name: &str) -> Result<Option<Deck>> {
        let name = normalize_deck_name(name).unwrap_or_default().to_lowercase();
        Ok(self
            .store
            .decks()?
            .into_iter()
            .find(|d| d.name.to_lowercase() == name))
    }

    /// The id of the named deck, plus the `CreateDeck` ops needed if it or
    /// its parents don't exist yet.
    fn deck_ops(&self, name: &str) -> AgentResult<(DeckId, Vec<Op>)> {
        let name = normalize_deck_name(name)?;
        let existing = self.store.decks()?;
        let mut ops = Vec::new();
        let mut id = None;
        let mut path = String::new();
        for part in name.split("::") {
            if !path.is_empty() {
                path.push_str("::");
            }
            path.push_str(part);
            let lower = path.to_lowercase();
            match existing.iter().find(|d| d.name.to_lowercase() == lower) {
                Some(d) => {
                    // Keep the existing spelling for the rest of the path.
                    path = d.name.clone();
                    id = Some(d.id);
                }
                None => {
                    let deck = Deck {
                        id: DeckId::new(),
                        name: path.clone(),
                        description: String::new(),
                        config: None,
                    };
                    id = Some(deck.id);
                    ops.push(Op::CreateDeck { deck });
                }
            }
        }
        Ok((id.expect("a name has at least one part"), ops))
    }

    fn note_op_in(
        &self,
        deck: DeckId,
        note_type: &str,
        fields: &BTreeMap<String, String>,
        tags: Vec<String>,
    ) -> AgentResult<Op> {
        let nt = self.note_type_by_name(note_type)?;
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
            deck,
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
        let resolved = self.resolve_decks(&change.ops)?;
        let summary = self.validate_all(&resolved)?;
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
                let undo = apply_ops(&tx, &resolved, now)?;
                let undo = serde_json::to_value(UndoSteps { steps: undo })?;
                tx.record_change_with_undo(&change, ChangeStatus::Applied, Some(&undo))?;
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
            let summary = self.describe_all(&change.ops);
            let items = self.items_for(&change.ops, &summary)?;
            out.push(Proposal {
                change,
                created_at: from_ms(at)?,
                summary,
                items,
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
        let ops = self.resolve_decks(&proposal.change.ops)?;
        self.validate_all(&ops)?;
        let tx = self.store.begin()?;
        let undo = apply_ops(&tx, &ops, now)?;
        tx.mark_applied(id, &serde_json::to_value(UndoSteps { steps: undo })?)?;
        tx.commit()?;
        Ok(())
    }

    /// Accept part of a proposal: apply the ops at `indices` (plus any new
    /// decks they need from the same proposal) and leave the rest waiting.
    /// The accepted part is logged as its own applied change by the same
    /// actor. Accepting every op is the same as `accept`.
    pub fn accept_items(
        &mut self,
        id: ChangeId,
        indices: &[usize],
        now: OffsetDateTime,
    ) -> AgentResult<()> {
        let proposal = self.pending(id)?;
        let ops = &proposal.change.ops;
        let keep = with_needed_decks(ops, indices)?;
        if keep.len() == ops.len() {
            return self.accept(id, now);
        }
        let (taken, rest) = split_ops(ops, &keep);
        let resolved = self.resolve_decks(&taken)?;
        self.validate_all(&resolved)?;
        let part = ChangeSet {
            id: ChangeId::new(),
            actor: proposal.change.actor.clone(),
            ops: taken,
            idempotency_key: None,
        };
        let tx = self.store.begin()?;
        let undo = serde_json::to_value(UndoSteps {
            steps: apply_ops(&tx, &resolved, now)?,
        })?;
        tx.record_change_with_undo(&part, ChangeStatus::Applied, Some(&undo))?;
        tx.set_change_ops(id, &rest)?;
        tx.commit()?;
        Ok(())
    }

    /// Reject part of a proposal: drop the ops at `indices` and leave the
    /// rest waiting. Rejecting a new deck also drops the notes going into
    /// it. The rejected part is logged as its own rejected change.
    pub fn reject_items(&mut self, id: ChangeId, indices: &[usize]) -> AgentResult<()> {
        let proposal = self.pending(id)?;
        let ops = &proposal.change.ops;
        let drop = with_dependents(ops, indices)?;
        if drop.len() == ops.len() {
            return self.reject(id);
        }
        let (taken, rest) = split_ops(ops, &drop);
        let part = ChangeSet {
            id: ChangeId::new(),
            actor: proposal.change.actor.clone(),
            ops: taken,
            idempotency_key: None,
        };
        let tx = self.store.begin()?;
        tx.record_change(&part, ChangeStatus::Rejected)?;
        tx.set_change_ops(id, &rest)?;
        tx.commit()?;
        Ok(())
    }

    fn pending(&self, id: ChangeId) -> AgentResult<Proposal> {
        self.proposals()?
            .into_iter()
            .find(|p| p.change.id == id)
            .ok_or_else(|| invalid("no such pending proposal"))
    }

    /// Spell out each op for review. `summary` is `describe_all(ops)`.
    fn items_for(&self, ops: &[Op], summary: &[String]) -> Result<Vec<ProposalItem>> {
        let note_types = self.store.note_types()?;
        let mut decks = self.store.decks()?;
        let edits = ops
            .iter()
            .any(|op| matches!(op, Op::UpdateNoteFields { .. } | Op::SetTags { .. }));
        let notes: HashMap<NoteId, Note> = if edits {
            self.store.notes()?.into_iter().map(|n| (n.id, n)).collect()
        } else {
            HashMap::new()
        };
        let deck_name = |decks: &[Deck], id: &DeckId| {
            decks.iter().find(|d| d.id == *id).map(|d| d.name.clone())
        };
        let mut out = Vec::with_capacity(ops.len());
        for (index, op) in ops.iter().enumerate() {
            let mut item = ProposalItem {
                index,
                kind: "other",
                summary: summary.get(index).cloned().unwrap_or_default(),
                deck: None,
                note_type: None,
                fields: Vec::new(),
                tags: Vec::new(),
                old_tags: None,
                cards: 0,
                preview: None,
            };
            // A note's fields, rendered first card and card count.
            let describe_note = |item: &mut ProposalItem,
                                 nt: &NoteType,
                                 values: &[String],
                                 old: Option<&[String]>,
                                 tags: &[String]| {
                item.note_type = Some(nt.name.clone());
                item.fields = nt
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let value = values.get(i).cloned().unwrap_or_default();
                        let before = old.and_then(|o| o.get(i)).cloned().unwrap_or_default();
                        FieldValue {
                            name: f.name.clone(),
                            old: (old.is_some() && before != value).then_some(before),
                            value,
                        }
                    })
                    .collect();
                let ords = card_ordinals(nt, values);
                item.cards = ords.len();
                item.preview = ords.first().map(|&ordinal| {
                    render_card(&CardContext {
                        note_type: nt,
                        fields: values,
                        tags,
                        deck: item.deck.as_deref().unwrap_or(""),
                        ordinal,
                        flag: 0,
                    })
                });
            };
            match op {
                Op::CreateDeck { deck } => {
                    item.kind = "create_deck";
                    item.deck = Some(deck.name.clone());
                    decks.push(deck.clone());
                }
                Op::AddNote { deck, note } => {
                    item.kind = "add_note";
                    item.deck = deck_name(&decks, deck);
                    item.tags = note.tags.clone();
                    if let Some(nt) = note_types.iter().find(|n| n.id == note.note_type) {
                        describe_note(&mut item, nt, &note.fields, None, &note.tags);
                    }
                }
                Op::UpdateNoteFields { note, fields } => {
                    item.kind = "update_note";
                    if let Some(existing) = notes.get(note) {
                        item.tags = existing.tags.clone();
                        if let Some(nt) = note_types.iter().find(|n| n.id == existing.note_type) {
                            describe_note(
                                &mut item,
                                nt,
                                fields,
                                Some(&existing.fields),
                                &existing.tags,
                            );
                        }
                    }
                }
                Op::SetTags { note, tags } => {
                    item.kind = "set_tags";
                    item.tags = tags.clone();
                    if let Some(existing) = notes.get(note) {
                        item.old_tags = Some(existing.tags.clone());
                        if let Some(nt) = note_types.iter().find(|n| n.id == existing.note_type) {
                            describe_note(&mut item, nt, &existing.fields, None, tags);
                            item.fields.iter_mut().for_each(|f| f.old = None);
                        }
                    }
                }
                Op::MoveCards { deck, .. } => {
                    item.kind = "move_cards";
                    item.deck = deck_name(&decks, deck);
                }
                Op::Suspend { .. } => item.kind = "suspend",
                Op::Unsuspend { .. } => item.kind = "unsuspend",
                Op::CreateNoteType { .. } => item.kind = "create_note_type",
                Op::UpdateNoteType { .. } => item.kind = "update_note_type",
                _ => {}
            }
            out.push(item);
        }
        Ok(out)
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

    /// Notes with at least one card matching an Anki-style search (see
    /// `nexti_core::search`), in collection order.
    pub fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteView>> {
        let matched: std::collections::HashSet<NoteId> = self
            .search_cards(query, OffsetDateTime::now_utc())?
            .into_iter()
            .map(|c| c.note)
            .collect();
        self.note_views(|id| matched.contains(&id), limit)
    }

    fn note_views(&self, keep: impl Fn(NoteId) -> bool, limit: usize) -> Result<Vec<NoteView>> {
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
        let mut out = Vec::new();
        for note in self.store.notes()? {
            if out.len() >= limit {
                break;
            }
            if !keep(note.id) {
                continue;
            }
            let Some(nt) = note_types.get(&note.note_type) else {
                continue;
            };
            let (deck_names, cards) = note_decks.get(&note.id).cloned().unwrap_or_default();
            out.push(note_view(&note, nt, deck_names, cards));
        }
        Ok(out)
    }

    pub fn note(&self, id: NoteId) -> AgentResult<NoteView> {
        self.note_views(|n| n == id, 1)?
            .pop()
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

    /// Drop `CreateDeck` ops for decks that exist by now (say another
    /// proposal created them first) and point their notes at the existing
    /// deck, so two proposals for the same new deck can both be accepted.
    fn resolve_decks(&self, ops: &[Op]) -> AgentResult<Vec<Op>> {
        let mut remap: HashMap<DeckId, DeckId> = HashMap::new();
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            match op {
                Op::CreateDeck { deck } => match self.find_deck(&deck.name)? {
                    Some(existing) => {
                        remap.insert(deck.id, existing.id);
                    }
                    None => out.push(op.clone()),
                },
                Op::AddNote { deck, note } => out.push(Op::AddNote {
                    deck: *remap.get(deck).unwrap_or(deck),
                    note: note.clone(),
                }),
                Op::MoveCards { cards, deck } => out.push(Op::MoveCards {
                    cards: cards.clone(),
                    deck: *remap.get(deck).unwrap_or(deck),
                }),
                _ => out.push(op.clone()),
            }
        }
        Ok(out)
    }

    /// Check ops can be applied in order; returns one line per op.
    fn validate_all(&self, ops: &[Op]) -> AgentResult<Vec<String>> {
        let mut decks = self.store.decks()?;
        let mut out = Vec::with_capacity(ops.len());
        let mut undone = Vec::new();
        for op in ops {
            // Undoing several changes: each sees the ones before it as
            // already undone.
            if let Op::Undo { change } = op {
                self.check_undoable(*change, &undone)?;
                undone.push(*change);
                out.push(self.describe_with(op, &decks));
                continue;
            }
            out.push(self.validate(op, &decks)?);
            if let Op::CreateDeck { deck } = op {
                decks.push(deck.clone());
            }
        }
        Ok(out)
    }

    /// Check an op can be applied, given the decks that exist at that
    /// point; returns its one-line description.
    fn validate(&self, op: &Op, decks: &[Deck]) -> AgentResult<String> {
        match op {
            Op::CreateDeck { deck } => {
                let name = normalize_deck_name(&deck.name)?;
                if name != deck.name {
                    return Err(invalid(format!("deck name {:?} is not tidy", deck.name)));
                }
                let lower = name.to_lowercase();
                if decks.iter().any(|d| d.name.to_lowercase() == lower) {
                    return Err(invalid(format!("a deck named {name:?} already exists")));
                }
                if decks.iter().any(|d| d.id == deck.id) {
                    return Err(invalid("deck id already in use"));
                }
                if let Some((parent, _)) = name.rsplit_once("::") {
                    let parent = parent.to_lowercase();
                    if !decks.iter().any(|d| d.name.to_lowercase() == parent) {
                        return Err(invalid(format!("the parent of {name:?} does not exist")));
                    }
                }
            }
            Op::AddNote { deck, note } => {
                if !decks.iter().any(|d| d.id == *deck) {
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
                if !decks.iter().any(|d| d.id == *deck) {
                    return Err(invalid("deck does not exist"));
                }
            }
            Op::Suspend { .. } | Op::Unsuspend { .. } => {}
            Op::SetDeckConfig { config } => {
                if !(0.7..=0.99).contains(&config.desired_retention) {
                    return Err(invalid("desired retention must be between 0.70 and 0.99"));
                }
                if !config.fsrs_params.is_empty()
                    && nexti_core::scheduler::Scheduler::new(&config.fsrs_params, 0.9).is_err()
                {
                    return Err(invalid("these FSRS parameters are not valid"));
                }
            }
            Op::CreateNoteType { note_type } => {
                let existing = self.store.note_types()?;
                if existing.iter().any(|n| n.id == note_type.id) {
                    return Err(invalid("note type id already in use"));
                }
                if existing.iter().any(|n| n.name == note_type.name) {
                    return Err(invalid(format!(
                        "a note type named {:?} already exists",
                        note_type.name
                    )));
                }
                if note_type.fields.is_empty() || note_type.templates.is_empty() {
                    return Err(invalid("a note type needs at least one field and template"));
                }
            }
            Op::UpdateNoteType {
                note_type,
                field_map,
                template_map,
            } => self.validate_note_type_update(note_type, field_map, template_map)?,
            Op::Import(_) | Op::Answer { .. } => {
                return Err(invalid("this kind of change cannot be submitted"));
            }
            Op::Undo { change } => self.check_undoable(*change, &[])?,
        }
        Ok(self.describe_with(op, decks))
    }

    /// One line per op for the review screen. Notes going into a deck the
    /// same change creates show that deck's name.
    pub fn describe_all(&self, ops: &[Op]) -> Vec<String> {
        let mut decks = self.store.decks().unwrap_or_default();
        ops.iter()
            .map(|op| {
                if let Op::CreateDeck { deck } = op {
                    decks.push(deck.clone());
                }
                self.describe_with(op, &decks)
            })
            .collect()
    }

    /// One line describing an op for the review screen.
    pub fn describe(&self, op: &Op) -> String {
        self.describe_all(std::slice::from_ref(op)).remove(0)
    }

    fn describe_with(&self, op: &Op, decks: &[Deck]) -> String {
        let deck_name = |id: &DeckId| {
            decks
                .iter()
                .find(|d| d.id == *id)
                .map(|d| d.name.clone())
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
            Op::CreateDeck { deck } => format!("New deck: {}", deck.name),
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
            Op::CreateNoteType { note_type } => format!("New note type: {}", note_type.name),
            Op::UpdateNoteType {
                note_type,
                field_map,
                template_map,
            } => crate::note_types::describe_update(
                nt(&note_type.id).as_ref(),
                note_type,
                field_map,
                template_map,
            ),
            Op::Unsuspend { cards } => format!("Unsuspend {} cards", cards.len()),
            Op::SetDeckConfig { config } => format!(
                "Update preset {:?}: retention {:.0}%, {} new/day, {} FSRS parameters",
                config.name,
                config.desired_retention * 100.0,
                config.new_per_day,
                if config.fsrs_params.is_empty() {
                    "default"
                } else {
                    "custom"
                }
            ),
            Op::Import(s) => format!("Import {}", s.source),
            Op::Answer { rating, .. } => format!("Answer a card ({rating:?})"),
            Op::Undo { change } => match self.history_entry(*change) {
                Ok(Some(e)) => format!("Undo {} ({})", e.summary, e.actor),
                _ => format!("Undo change {}", short_id(&change.0)),
            },
        }
    }
}

/// Tidy a deck name: trim each `::` part; no empty parts.
fn normalize_deck_name(name: &str) -> AgentResult<String> {
    let parts: Vec<&str> = name.split("::").map(str::trim).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(invalid(format!(
            "{name:?} is not a valid deck name; use names like \"Spanish::Restaurant\""
        )));
    }
    Ok(parts.join("::"))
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

/// The deck an op puts things in, if any.
fn target_deck(op: &Op) -> Option<DeckId> {
    match op {
        Op::AddNote { deck, .. } | Op::MoveCards { deck, .. } => Some(*deck),
        _ => None,
    }
}

/// Indices of the `CreateDeck` ops in `ops` that creating `deck` needs:
/// the deck itself and any parents created in the same change.
fn deck_chain(ops: &[Op], deck: DeckId) -> Vec<usize> {
    let created: Vec<(usize, &Deck)> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::CreateDeck { deck } => Some((i, deck)),
            _ => None,
        })
        .collect();
    let Some((_, target)) = created.iter().find(|(_, d)| d.id == deck) else {
        return Vec::new();
    };
    let name = target.name.to_lowercase();
    created
        .iter()
        .filter(|(_, d)| {
            let n = d.name.to_lowercase();
            n == name || name.starts_with(&format!("{n}::"))
        })
        .map(|(i, _)| *i)
        .collect()
}

fn check_indices(ops: &[Op], indices: &[usize]) -> AgentResult<()> {
    if indices.is_empty() {
        return Err(invalid("choose at least one item"));
    }
    if let Some(bad) = indices.iter().find(|&&i| i >= ops.len()) {
        return Err(invalid(format!("no item {bad} in this proposal")));
    }
    Ok(())
}

/// `indices` plus the new decks (from the same change) those ops need.
fn with_needed_decks(ops: &[Op], indices: &[usize]) -> AgentResult<Vec<usize>> {
    check_indices(ops, indices)?;
    let mut keep: Vec<usize> = indices.to_vec();
    for &i in indices {
        let deck = match &ops[i] {
            Op::CreateDeck { deck } => Some(deck.id),
            op => target_deck(op),
        };
        if let Some(deck) = deck {
            keep.extend(deck_chain(ops, deck));
        }
    }
    keep.sort_unstable();
    keep.dedup();
    Ok(keep)
}

/// `indices` plus everything that depends on a new deck among them: its
/// subdecks and anything going into it or them.
fn with_dependents(ops: &[Op], indices: &[usize]) -> AgentResult<Vec<usize>> {
    check_indices(ops, indices)?;
    let mut drop: Vec<usize> = indices.to_vec();
    for &i in indices {
        let Op::CreateDeck { deck: gone } = &ops[i] else {
            continue;
        };
        for (j, op) in ops.iter().enumerate() {
            let needs = match op {
                Op::CreateDeck { deck } => deck_chain(ops, deck.id).contains(&i),
                other => target_deck(other).is_some_and(|d| deck_chain(ops, d).contains(&i)),
            };
            if needs || matches!(op, Op::CreateDeck { deck } if deck.id == gone.id) {
                drop.push(j);
            }
        }
    }
    drop.sort_unstable();
    drop.dedup();
    Ok(drop)
}

/// Ops at the (sorted) `chosen` indices, and the rest, both in order.
fn split_ops(ops: &[Op], chosen: &[usize]) -> (Vec<Op>, Vec<Op>) {
    let mut taken = Vec::new();
    let mut rest = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        if chosen.binary_search(&i).is_ok() {
            taken.push(op.clone());
        } else {
            rest.push(op.clone());
        }
    }
    (taken, rest)
}

/// Apply validated ops inside a transaction.
/// Apply validated ops inside a transaction. Returns what undoing them
/// restores, captured before each write.
pub(crate) fn apply_ops(tx: &Tx<'_>, ops: &[Op], now: OffsetDateTime) -> Result<Vec<UndoStep>> {
    let mut undo = Vec::new();
    for op in ops {
        match op {
            Op::CreateDeck { deck } => {
                tx.insert_deck(deck)?;
                undo.push(UndoStep::DeleteDeck { deck: deck.id });
            }
            Op::CreateNoteType { note_type } => {
                tx.insert_note_type(note_type)?;
                undo.push(UndoStep::DeleteNoteType {
                    note_type: note_type.id,
                });
            }
            Op::UpdateNoteType {
                note_type,
                field_map,
                template_map,
            } => {
                undo.push(update_note_type(
                    tx,
                    note_type,
                    field_map,
                    template_map,
                    now,
                )?);
            }
            Op::AddNote { deck, note } => {
                undo.push(UndoStep::DeleteNote { note: note.id });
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
                undo.push(UndoStep::restore_note(tx, *note)?);
                tx.tx.execute(
                    "UPDATE notes SET fields = ?2, modified_ms = ?3 WHERE id = ?1",
                    params![
                        note.0.to_string(),
                        serde_json::to_string(fields)?,
                        to_ms(now)
                    ],
                )?;
                // New cloze numbers or newly filled templates add cards.
                let added = add_missing_cards(tx, *note)?;
                if let Some(UndoStep::RestoreNote { remove_cards, .. }) = undo.last_mut() {
                    *remove_cards = added;
                }
            }
            Op::SetTags { note, tags } => {
                undo.push(UndoStep::restore_note(tx, *note)?);
                tx.tx.execute(
                    "UPDATE notes SET tags = ?2, modified_ms = ?3 WHERE id = ?1",
                    params![note.0.to_string(), serde_json::to_string(tags)?, to_ms(now)],
                )?;
            }
            Op::MoveCards { cards, deck } => {
                undo.push(UndoStep::restore_cards(tx, cards)?);
                for c in cards {
                    tx.tx.execute(
                        "UPDATE cards SET deck = ?2 WHERE id = ?1",
                        params![c.0.to_string(), deck.0.to_string()],
                    )?;
                }
            }
            Op::Suspend { cards } | Op::Unsuspend { cards } => {
                undo.push(UndoStep::restore_cards(tx, cards)?);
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
            Op::SetDeckConfig { config } => {
                undo.push(UndoStep::restore_config(tx, config.id)?);
                tx.upsert_deck_config(config)?;
            }
            Op::Undo { change } => crate::history::undo_in_tx(tx, *change)?,
            Op::Import(_) | Op::Answer { .. } => {}
        }
    }
    Ok(undo)
}

/// Apply an `UpdateNoteType`: the new definition, notes remapped to the
/// new fields, cards renumbered to the new templates, and cards for
/// templates that now have content. Returns how to undo it.
fn update_note_type(
    tx: &Tx<'_>,
    note_type: &NoteType,
    field_map: &[Option<u32>],
    template_map: &[Option<u32>],
    now: OffsetDateTime,
) -> Result<UndoStep> {
    let old = note_type_for(tx, note_type.id)?;
    let id = note_type.id.0.to_string();
    let notes: Vec<(String, String, i64)> = {
        let mut stmt = tx
            .tx
            .prepare("SELECT id, fields, modified_ms FROM notes WHERE note_type = ?1")?;
        stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    tx.update_note_type(note_type)?;

    let mut before = Vec::new();
    if !crate::note_types::fields_unchanged(field_map, old.fields.len()) {
        for (note, fields, modified_ms) in &notes {
            let values: Vec<String> = serde_json::from_str(fields)?;
            let values = crate::note_types::remap_fields(&values, field_map);
            tx.tx.execute(
                "UPDATE notes SET fields = ?2, modified_ms = ?3 WHERE id = ?1",
                params![note, serde_json::to_string(&values)?, to_ms(now)],
            )?;
            before.push(NoteBefore {
                note: NoteId(parse_uuid(note)?),
                fields: fields.clone(),
                modified_ms: *modified_ms,
            });
        }
    }

    let mut ordinals = Vec::new();
    if note_type.kind == NoteTypeKind::Standard
        && !crate::note_types::fields_unchanged(template_map, old.templates.len())
    {
        let cards: Vec<(String, u16)> = {
            let mut stmt = tx.tx.prepare(
                "SELECT c.id, c.ordinal FROM cards c JOIN notes n ON n.id = c.note
                 WHERE n.note_type = ?1",
            )?;
            stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (card, ordinal) in cards {
            let Some(new) = template_map.iter().position(|m| *m == Some(ordinal as u32)) else {
                continue;
            };
            if new as u16 != ordinal {
                tx.tx.execute(
                    "UPDATE cards SET ordinal = ?2 WHERE id = ?1",
                    params![card, new as i64],
                )?;
                ordinals.push((CardId(parse_uuid(&card)?), ordinal));
            }
        }
    }

    let mut remove_cards = Vec::new();
    for (note, _, _) in &notes {
        remove_cards.extend(add_missing_cards(tx, NoteId(parse_uuid(note)?))?);
    }
    Ok(UndoStep::RestoreNoteType {
        note_type: Box::new(old),
        notes: notes
            .iter()
            .map(|(n, _, _)| parse_uuid(n).map(NoteId))
            .collect::<Result<_>>()?,
        before,
        ordinals,
        remove_cards,
    })
}

pub(crate) fn note_type_for(tx: &Tx<'_>, id: NoteTypeId) -> Result<NoteType> {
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

fn add_missing_cards(tx: &Tx<'_>, note: NoteId) -> Result<Vec<CardId>> {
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
    let Some(deck) = deck else {
        return Ok(Vec::new());
    };
    let deck = DeckId(parse_uuid(&deck)?);
    let mut added = Vec::new();
    for ordinal in card_ordinals(&nt, &fields) {
        if existing.contains(&ordinal) {
            continue;
        }
        let next_pos: u32 = tx.tx.query_row(
            "SELECT COALESCE(MAX(new_position), 0) + 1 FROM cards",
            [],
            |r| r.get(0),
        )?;
        let id = CardId::new();
        added.push(id);
        tx.insert_card(&Card {
            id,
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
    Ok(added)
}
