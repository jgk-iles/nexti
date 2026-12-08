//! SQLite storage. The same schema backs the desktop app's local mode and the
//! server (one database file per user, decision D2).
//!
//! Writes happen inside a [`Tx`], which callers get from [`Store::write`]. Core
//! operations record a [`ChangeSet`] in the same transaction as the rows it
//! touches, so the change log and the data never disagree.

use std::path::{Path, PathBuf};

use nexti_core::ops::ChangeSet;
use nexti_core::*;
use rusqlite::{Connection, OptionalExtension, Row, params};
use time::OffsetDateTime;
use uuid::Uuid;

/// Bumped whenever the schema changes. Nothing has shipped yet, so older
/// files are not migrated: they are refused with [`StoreError::Version`].
pub const SCHEMA_VERSION: u32 = 3;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS deck_configs (id TEXT PRIMARY KEY, name TEXT NOT NULL, config TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS decks      (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, description TEXT NOT NULL,
                                       config TEXT REFERENCES deck_configs(id));
CREATE TABLE IF NOT EXISTS note_types (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
                                       fields TEXT NOT NULL, templates TEXT NOT NULL, css TEXT NOT NULL,
                                       sort_field INTEGER NOT NULL, latex TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notes      (id TEXT PRIMARY KEY, guid TEXT NOT NULL UNIQUE,
                                       note_type TEXT NOT NULL REFERENCES note_types(id),
                                       fields TEXT NOT NULL, tags TEXT NOT NULL, modified_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS cards      (id TEXT PRIMARY KEY, note TEXT NOT NULL REFERENCES notes(id),
                                       deck TEXT NOT NULL REFERENCES decks(id), ordinal INTEGER NOT NULL,
                                       state TEXT NOT NULL, queue TEXT NOT NULL, due_ms INTEGER, new_position INTEGER,
                                       interval_days INTEGER NOT NULL, ease_factor REAL NOT NULL,
                                       reps INTEGER NOT NULL, lapses INTEGER NOT NULL, remaining_steps INTEGER NOT NULL,
                                       stability REAL, difficulty REAL, stability_fast REAL, desired_retention REAL,
                                       last_review_ms INTEGER, flags INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS revlog     (id TEXT PRIMARY KEY, card TEXT NOT NULL REFERENCES cards(id),
                                       reviewed_at_ms INTEGER NOT NULL, rating INTEGER, kind TEXT NOT NULL,
                                       interval_days REAL NOT NULL, last_interval_days REAL NOT NULL,
                                       ease_factor REAL NOT NULL, taken_ms INTEGER NOT NULL,
                                       stability REAL, difficulty REAL, stability_fast REAL, actor TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS changes    (id TEXT PRIMARY KEY, actor TEXT NOT NULL, status TEXT NOT NULL,
                                       ops TEXT NOT NULL, idempotency_key TEXT UNIQUE, created_at_ms INTEGER NOT NULL,
                                       -- What undoing it restores (JSON), for changes that can be undone.
                                       undo TEXT);
CREATE TABLE IF NOT EXISTS settings   (key TEXT PRIMARY KEY, value TEXT NOT NULL);
-- Files referenced from note fields, stored by name in the media folder.
CREATE TABLE IF NOT EXISTS media      (name TEXT PRIMARY KEY, sha1 TEXT NOT NULL, size INTEGER NOT NULL);
-- Ids an object had in the app it was imported from, for re-imports and
-- exports back to that app.
CREATE TABLE IF NOT EXISTS source_ids (source TEXT NOT NULL, kind TEXT NOT NULL, external_id INTEGER NOT NULL,
                                       id TEXT NOT NULL, PRIMARY KEY (source, kind, external_id));
CREATE INDEX IF NOT EXISTS cards_due ON cards(deck, queue, due_ms);
CREATE INDEX IF NOT EXISTS cards_note ON cards(note);
CREATE INDEX IF NOT EXISTS revlog_card ON revlog(card, reviewed_at_ms);
"#;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("collection schema version {found} is not supported (expected {SCHEMA_VERSION})")]
    Version { found: u32 },
    #[error("corrupt value in {0}")]
    Corrupt(&'static str),
    /// A change that cannot be undone, or not yet.
    #[error("cannot undo: {0}")]
    Undo(String),
    #[error("search: {0}")]
    Search(#[from] nexti_core::search::SearchError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("sync: {0}")]
    Sync(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

mod agent;
mod browse;
mod collection;
mod draft;
mod history;
mod media;
mod note_types;
mod search;
mod stats;
mod sync;
mod tokens;
pub use agent::{AgentError, AgentResult, FieldValue, NoteView, Proposal, ProposalItem, Submitted};
pub use browse::{Browse, BrowseRow};
pub use collection::{Collection, DeckSummary, DueCountsView, StudyCard};
pub use draft::{DraftField, DraftView, Suggested};
pub use history::{HistoryEntry, actor_label};
pub use note_types::{FieldEdit, NoteTypeEdit, NoteTypeUsage, TemplateEdit};
pub use stats::{OptimizeOutcome, Stats};
pub use sync::{PullPage, PushOutcome, SYNC_TABLES, SyncRow, SyncTarget, safe_media_name};
pub use tokens::{Scope, TokenInfo};

/// Folder holding a collection's media files: `<collection>.media` beside it.
pub fn media_dir_for(collection: &Path) -> PathBuf {
    let mut name = collection.file_name().unwrap_or_default().to_os_string();
    name.push(".media");
    collection.with_file_name(name)
}

/// Status of a recorded [`ChangeSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    Applied,
    Proposed,
    Rejected,
    Undone,
}

impl ChangeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Proposed => "proposed",
            Self::Rejected => "rejected",
            Self::Undone => "undone",
        }
    }
}

pub struct Store {
    pub(crate) conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        let found: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if found != 0 && found != SCHEMA_VERSION {
            return Err(StoreError::Version { found });
        }
        // The desktop app and an MCP server may share one file; wait for
        // each other's short transactions instead of failing.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(&sync::schema())?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        let store = Self { conn };
        sync::backfill(&store)?;
        Ok(store)
    }

    /// Start a write transaction. It rolls back unless [`Tx::commit`] is called.
    pub fn begin(&mut self) -> Result<Tx<'_>> {
        Ok(Tx {
            tx: self.conn.transaction()?,
        })
    }

    /// Run `f` in one transaction; it commits only if `f` returns `Ok`.
    pub fn write<T, E: From<StoreError>>(
        &mut self,
        f: impl FnOnce(&Tx<'_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let tx = Tx {
            tx: self.conn.transaction().map_err(StoreError::from)?,
        };
        let out = f(&tx)?;
        tx.tx.commit().map_err(StoreError::from)?;
        Ok(out)
    }

    pub fn deck_count(&self) -> Result<i64> {
        self.count("decks")
    }

    /// Row count of one of the collection's tables.
    pub fn count(&self, table: &'static str) -> Result<i64> {
        Ok(self
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
    }

    pub fn decks(&self) -> Result<Vec<Deck>> {
        read_decks(&self.conn)
    }

    pub fn deck_configs(&self) -> Result<Vec<DeckConfig>> {
        let mut stmt = self
            .conn
            .prepare("SELECT config FROM deck_configs ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    pub fn note_types(&self) -> Result<Vec<NoteType>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, kind, fields, templates, css, sort_field, latex FROM note_types ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, u32>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, kind, fields, templates, css, sort_field, latex) = row?;
            Ok(NoteType {
                id: NoteTypeId(parse_uuid(&id)?),
                name,
                kind: match kind.as_str() {
                    "cloze" => NoteTypeKind::Cloze,
                    "standard" => NoteTypeKind::Standard,
                    _ => return Err(StoreError::Corrupt("note_types.kind")),
                },
                fields: serde_json::from_str(&fields)?,
                templates: serde_json::from_str(&templates)?,
                css,
                sort_field,
                latex: serde_json::from_str(&latex)?,
            })
        })
        .collect()
    }

    pub fn notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, guid, note_type, fields, tags, modified_ms FROM notes ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (id, guid, note_type, fields, tags, modified) = row?;
            Ok(Note {
                id: NoteId(parse_uuid(&id)?),
                guid,
                note_type: NoteTypeId(parse_uuid(&note_type)?),
                fields: serde_json::from_str(&fields)?,
                tags: serde_json::from_str(&tags)?,
                modified: from_ms(modified)?,
            })
        })
        .collect()
    }

    pub fn cards(&self) -> Result<Vec<Card>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, note, deck, ordinal, state, queue, due_ms, new_position, interval_days,
                    ease_factor, reps, lapses, remaining_steps, stability, difficulty,
                    stability_fast, desired_retention, last_review_ms, flags
             FROM cards ORDER BY id",
        )?;
        let mut rows = stmt.query([])?;
        let mut cards = Vec::new();
        while let Some(r) = rows.next()? {
            cards.push(card_from_row(r)?);
        }
        Ok(cards)
    }

    pub fn reviews(&self) -> Result<Vec<Review>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, card, reviewed_at_ms, rating, kind, interval_days, last_interval_days,
                    ease_factor, taken_ms, stability, difficulty, stability_fast, actor
             FROM revlog ORDER BY reviewed_at_ms, id",
        )?;
        let mut rows = stmt.query([])?;
        let mut reviews = Vec::new();
        while let Some(r) = rows.next()? {
            let rating: Option<u8> = r.get(3)?;
            reviews.push(Review {
                id: ReviewId(parse_uuid(&r.get::<_, String>(0)?)?),
                card: CardId(parse_uuid(&r.get::<_, String>(1)?)?),
                reviewed_at: from_ms(r.get(2)?)?,
                rating: match rating {
                    None => None,
                    Some(n) => {
                        Some(Rating::from_number(n).ok_or(StoreError::Corrupt("revlog.rating"))?)
                    }
                },
                kind: parse_review_kind(&r.get::<_, String>(4)?)?,
                interval_days: r.get(5)?,
                last_interval_days: r.get(6)?,
                ease_factor: r.get(7)?,
                taken_ms: r.get(8)?,
                memory: memory_from(r.get(9)?, r.get(10)?, r.get(11)?),
                actor: serde_json::from_str(&r.get::<_, String>(12)?)?,
            });
        }
        Ok(reviews)
    }

    /// Media files the collection knows about: (name, sha1 hex, size).
    pub fn media(&self) -> Result<Vec<MediaFile>> {
        media_files(&self.conn)
    }

    /// Recorded change sets, oldest first, with their status.
    pub fn changes(&self) -> Result<Vec<(ChangeSet, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, actor, ops, idempotency_key, status FROM changes ORDER BY created_at_ms, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (id, actor, ops, idempotency_key, status) = row?;
            Ok((
                ChangeSet {
                    id: ChangeId(parse_uuid(&id)?),
                    actor: serde_json::from_str(&actor)?,
                    ops: serde_json::from_str(&ops)?,
                    idempotency_key,
                },
                status,
            ))
        })
        .collect()
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// A media file known to the collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    pub name: String,
    pub sha1: String,
    pub size: i64,
}

/// An open write transaction. Dropped without [`Store::write`] returning
/// `Ok`, it rolls back.
pub struct Tx<'a> {
    pub(crate) tx: rusqlite::Transaction<'a>,
}

impl Tx<'_> {
    pub fn commit(self) -> Result<()> {
        Ok(self.tx.commit()?)
    }

    pub fn record_change(&self, change: &ChangeSet, status: ChangeStatus) -> Result<()> {
        self.record_change_with_undo(change, status, None)
    }

    /// Record a change along with what undoing it restores.
    pub fn record_change_with_undo(
        &self,
        change: &ChangeSet,
        status: ChangeStatus,
        undo: Option<&serde_json::Value>,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO changes (id, actor, status, ops, idempotency_key, created_at_ms, undo)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                change.id.0.to_string(),
                serde_json::to_string(&change.actor)?,
                status.as_str(),
                serde_json::to_string(&change.ops)?,
                change.idempotency_key,
                to_ms(OffsetDateTime::now_utc()),
                undo.map(serde_json::Value::to_string),
            ],
        )?;
        Ok(())
    }

    /// Replace a pending change's ops (after part of it was accepted or
    /// rejected).
    pub fn set_change_ops(&self, id: ChangeId, ops: &[nexti_core::ops::Op]) -> Result<()> {
        self.tx.execute(
            "UPDATE changes SET ops = ?2 WHERE id = ?1",
            params![id.0.to_string(), serde_json::to_string(ops)?],
        )?;
        Ok(())
    }

    /// Mark an accepted proposal applied, with what undoing it restores.
    /// Its time becomes now, so history orders it by when it took effect.
    pub fn mark_applied(&self, id: ChangeId, undo: &serde_json::Value) -> Result<()> {
        self.tx.execute(
            "UPDATE changes SET status = 'applied', undo = ?2, created_at_ms = ?3 WHERE id = ?1",
            params![
                id.0.to_string(),
                undo.to_string(),
                to_ms(OffsetDateTime::now_utc())
            ],
        )?;
        Ok(())
    }

    pub fn set_change_status(&self, id: ChangeId, status: ChangeStatus) -> Result<()> {
        self.tx.execute(
            "UPDATE changes SET status = ?2 WHERE id = ?1",
            params![id.0.to_string(), status.as_str()],
        )?;
        Ok(())
    }

    /// Insert or replace a preset.
    pub fn upsert_deck_config(&self, config: &DeckConfig) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT INTO deck_configs (id, name, config) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, config = excluded.config",
            )?
            .execute(params![
                config.id.0.to_string(),
                config.name,
                serde_json::to_string(config)?
            ])?;
        Ok(())
    }

    pub fn insert_deck_config(&self, config: &DeckConfig) -> Result<()> {
        self.tx
            .prepare_cached("INSERT INTO deck_configs (id, name, config) VALUES (?1, ?2, ?3)")?
            .execute(params![
                config.id.0.to_string(),
                config.name,
                serde_json::to_string(config)?
            ])?;
        Ok(())
    }

    pub fn insert_deck(&self, deck: &Deck) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT INTO decks (id, name, description, config) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                deck.id.0.to_string(),
                deck.name,
                deck.description,
                deck.config.map(|c| c.0.to_string()),
            ])?;
        Ok(())
    }

    pub fn decks(&self) -> Result<Vec<Deck>> {
        read_decks(&self.tx)
    }

    pub fn insert_note_type(&self, nt: &NoteType) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT INTO note_types (id, name, kind, fields, templates, css, sort_field, latex)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                nt.id.0.to_string(),
                nt.name,
                match nt.kind {
                    NoteTypeKind::Standard => "standard",
                    NoteTypeKind::Cloze => "cloze",
                },
                serde_json::to_string(&nt.fields)?,
                serde_json::to_string(&nt.templates)?,
                nt.css,
                nt.sort_field,
                serde_json::to_string(&nt.latex)?,
            ])?;
        Ok(())
    }

    /// Replace a note type's definition (same id and kind).
    pub fn update_note_type(&self, nt: &NoteType) -> Result<()> {
        self.tx
            .prepare_cached(
                "UPDATE note_types SET name = ?2, fields = ?3, templates = ?4, css = ?5,
                 sort_field = ?6, latex = ?7 WHERE id = ?1",
            )?
            .execute(params![
                nt.id.0.to_string(),
                nt.name,
                serde_json::to_string(&nt.fields)?,
                serde_json::to_string(&nt.templates)?,
                nt.css,
                nt.sort_field,
                serde_json::to_string(&nt.latex)?,
            ])?;
        Ok(())
    }

    pub fn note_id_for_guid(&self, guid: &str) -> Result<Option<NoteId>> {
        let id: Option<String> = self
            .tx
            .prepare_cached("SELECT id FROM notes WHERE guid = ?1")?
            .query_row([guid], |r| r.get(0))
            .optional()?;
        id.map(|id| Ok(NoteId(parse_uuid(&id)?))).transpose()
    }

    pub fn insert_note(&self, note: &Note) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT INTO notes (id, guid, note_type, fields, tags, modified_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                note.id.0.to_string(),
                note.guid,
                note.note_type.0.to_string(),
                serde_json::to_string(&note.fields)?,
                serde_json::to_string(&note.tags)?,
                to_ms(note.modified),
            ])?;
        Ok(())
    }

    /// Replace a card's scheduling state (everything but its identity).
    pub fn update_card(&self, card: &Card) -> Result<()> {
        let memory = card.memory;
        let n = self
            .tx
            .prepare_cached(
                "UPDATE cards SET deck = ?2, state = ?3, queue = ?4, due_ms = ?5, new_position = ?6,
                    interval_days = ?7, ease_factor = ?8, reps = ?9, lapses = ?10,
                    remaining_steps = ?11, stability = ?12, difficulty = ?13, stability_fast = ?14,
                    desired_retention = ?15, last_review_ms = ?16, flags = ?17
                 WHERE id = ?1",
            )?
            .execute(params![
                card.id.0.to_string(),
                card.deck.0.to_string(),
                card_state_str(card.state),
                queue_str(card.queue),
                card.due.map(to_ms),
                card.new_position,
                card.interval_days,
                card.ease_factor,
                card.reps,
                card.lapses,
                card.remaining_steps,
                memory.map(|m| m.stability),
                memory.map(|m| m.difficulty),
                memory.map(|m| m.stability_fast),
                card.desired_retention,
                card.last_review.map(to_ms),
                card.flags,
            ])?;
        if n == 0 {
            return Err(StoreError::Corrupt("no such card"));
        }
        Ok(())
    }

    pub fn insert_card(&self, card: &Card) -> Result<()> {
        let memory = card.memory;
        self.tx
            .prepare_cached(
                "INSERT INTO cards (id, note, deck, ordinal, state, queue, due_ms, new_position,
                    interval_days, ease_factor, reps, lapses, remaining_steps, stability,
                    difficulty, stability_fast, desired_retention, last_review_ms, flags)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            )?
            .execute(params![
                card.id.0.to_string(),
                card.note.0.to_string(),
                card.deck.0.to_string(),
                card.ordinal,
                card_state_str(card.state),
                queue_str(card.queue),
                card.due.map(to_ms),
                card.new_position,
                card.interval_days,
                card.ease_factor,
                card.reps,
                card.lapses,
                card.remaining_steps,
                memory.map(|m| m.stability),
                memory.map(|m| m.difficulty),
                memory.map(|m| m.stability_fast),
                card.desired_retention,
                card.last_review.map(to_ms),
                card.flags,
            ])?;
        Ok(())
    }

    pub fn insert_review(&self, review: &Review) -> Result<()> {
        let memory = review.memory;
        self.tx
            .prepare_cached(
                "INSERT INTO revlog (id, card, reviewed_at_ms, rating, kind, interval_days,
                    last_interval_days, ease_factor, taken_ms, stability, difficulty,
                    stability_fast, actor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?
            .execute(params![
                review.id.0.to_string(),
                review.card.0.to_string(),
                to_ms(review.reviewed_at),
                review.rating.map(|r| r as u8),
                review_kind_str(review.kind),
                review.interval_days,
                review.last_interval_days,
                review.ease_factor,
                review.taken_ms,
                memory.map(|m| m.stability),
                memory.map(|m| m.difficulty),
                memory.map(|m| m.stability_fast),
                serde_json::to_string(&review.actor)?,
            ])?;
        Ok(())
    }

    pub fn media_sha1(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .prepare_cached("SELECT sha1 FROM media WHERE name = ?1")?
            .query_row([name], |r| r.get(0))
            .optional()?)
    }

    pub fn media_names(&self) -> Result<Vec<String>> {
        Ok(media_files(&self.tx)?.into_iter().map(|m| m.name).collect())
    }

    pub fn insert_media(&self, file: &MediaFile) -> Result<()> {
        self.tx
            .prepare_cached("INSERT INTO media (name, sha1, size) VALUES (?1, ?2, ?3)")?
            .execute(params![file.name, file.sha1, file.size])?;
        Ok(())
    }

    pub fn source_id(&self, source: &str, kind: &str, external: i64) -> Result<Option<Uuid>> {
        let id: Option<String> = self
            .tx
            .prepare_cached(
                "SELECT id FROM source_ids WHERE source = ?1 AND kind = ?2 AND external_id = ?3",
            )?
            .query_row(params![source, kind, external], |r| r.get(0))
            .optional()?;
        id.map(|id| parse_uuid(&id)).transpose()
    }

    pub fn map_source_id(&self, source: &str, kind: &str, external: i64, id: Uuid) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT OR REPLACE INTO source_ids (source, kind, external_id, id) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![source, kind, external, id.to_string()])?;
        Ok(())
    }
}

pub(crate) fn read_decks(conn: &Connection) -> Result<Vec<Deck>> {
    let mut stmt = conn.prepare("SELECT id, name, description, config FROM decks ORDER BY name")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (id, name, description, config) = row?;
        Ok(Deck {
            id: DeckId(parse_uuid(&id)?),
            name,
            description,
            config: config
                .map(|c| Ok::<_, StoreError>(DeckConfigId(parse_uuid(&c)?)))
                .transpose()?,
        })
    })
    .collect()
}

fn media_files(conn: &Connection) -> Result<Vec<MediaFile>> {
    let mut stmt = conn.prepare("SELECT name, sha1, size FROM media ORDER BY name")?;
    let rows = stmt.query_map([], |r| {
        Ok(MediaFile {
            name: r.get(0)?,
            sha1: r.get(1)?,
            size: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn card_from_row(r: &Row<'_>) -> Result<Card> {
    Ok(Card {
        id: CardId(parse_uuid(&r.get::<_, String>(0)?)?),
        note: NoteId(parse_uuid(&r.get::<_, String>(1)?)?),
        deck: DeckId(parse_uuid(&r.get::<_, String>(2)?)?),
        ordinal: r.get(3)?,
        state: match r.get::<_, String>(4)?.as_str() {
            "new" => CardState::New,
            "learning" => CardState::Learning,
            "review" => CardState::Review,
            "relearning" => CardState::Relearning,
            _ => return Err(StoreError::Corrupt("cards.state")),
        },
        queue: match r.get::<_, String>(5)?.as_str() {
            "active" => Queue::Active,
            "suspended" => Queue::Suspended,
            "buried_sibling" => Queue::BuriedSibling,
            "buried_manual" => Queue::BuriedManual,
            _ => return Err(StoreError::Corrupt("cards.queue")),
        },
        due: r.get::<_, Option<i64>>(6)?.map(from_ms).transpose()?,
        new_position: r.get(7)?,
        interval_days: r.get(8)?,
        ease_factor: r.get(9)?,
        reps: r.get(10)?,
        lapses: r.get(11)?,
        remaining_steps: r.get(12)?,
        memory: memory_from(r.get(13)?, r.get(14)?, r.get(15)?),
        desired_retention: r.get(16)?,
        last_review: r.get::<_, Option<i64>>(17)?.map(from_ms).transpose()?,
        flags: r.get(18)?,
    })
}

fn memory_from(s: Option<f32>, d: Option<f32>, fast: Option<f32>) -> Option<MemoryState> {
    match (s, d) {
        (Some(stability), Some(difficulty)) => Some(MemoryState {
            stability,
            difficulty,
            stability_fast: fast.unwrap_or(stability),
        }),
        _ => None,
    }
}

pub(crate) fn card_state_str(s: CardState) -> &'static str {
    match s {
        CardState::New => "new",
        CardState::Learning => "learning",
        CardState::Review => "review",
        CardState::Relearning => "relearning",
    }
}

pub(crate) fn queue_str(q: Queue) -> &'static str {
    match q {
        Queue::Active => "active",
        Queue::Suspended => "suspended",
        Queue::BuriedSibling => "buried_sibling",
        Queue::BuriedManual => "buried_manual",
    }
}

fn review_kind_str(k: ReviewKind) -> &'static str {
    match k {
        ReviewKind::Learn => "learn",
        ReviewKind::Review => "review",
        ReviewKind::Relearn => "relearn",
        ReviewKind::Filtered => "filtered",
        ReviewKind::Manual => "manual",
        ReviewKind::Rescheduled => "rescheduled",
    }
}

fn parse_review_kind(s: &str) -> Result<ReviewKind> {
    Ok(match s {
        "learn" => ReviewKind::Learn,
        "review" => ReviewKind::Review,
        "relearn" => ReviewKind::Relearn,
        "filtered" => ReviewKind::Filtered,
        "manual" => ReviewKind::Manual,
        "rescheduled" => ReviewKind::Rescheduled,
        _ => return Err(StoreError::Corrupt("revlog.kind")),
    })
}

pub(crate) fn parse_uuid(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s).map_err(|_| StoreError::Corrupt("id"))
}

pub(crate) fn to_ms(t: OffsetDateTime) -> i64 {
    (t.unix_timestamp_nanos() / 1_000_000) as i64
}

pub(crate) fn from_ms(ms: i64) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .map_err(|_| StoreError::Corrupt("timestamp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_empty_collection() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.deck_count().unwrap(), 0);
    }

    #[test]
    fn refuses_other_schema_versions() {
        let dir = tempfile_dir();
        let path = dir.join("old.nexti");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::Version { found: 1 })
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn round_trips_rows_and_rolls_back_on_error() {
        let mut s = Store::open_in_memory().unwrap();
        let deck = Deck {
            id: DeckId::new(),
            name: "Japanese::Vocab".into(),
            description: "<b>hi</b>".into(),
            config: None,
        };
        let nt = NoteType {
            id: NoteTypeId::new(),
            name: "Basic".into(),
            kind: NoteTypeKind::Standard,
            fields: vec![FieldDef::named("Front"), FieldDef::named("Back")],
            templates: vec![],
            css: String::new(),
            sort_field: 0,
            latex: LatexConfig::default(),
        };
        let note = Note {
            id: NoteId::new(),
            guid: "abc".into(),
            note_type: nt.id,
            fields: vec!["猫".into(), "cat".into()],
            tags: vec!["jlpt::n5".into()],
            modified: from_ms(1_700_000_000_123).unwrap(),
        };
        let card = Card {
            id: CardId::new(),
            note: note.id,
            deck: deck.id,
            ordinal: 0,
            state: CardState::Review,
            queue: Queue::Suspended,
            due: Some(from_ms(1_700_000_000_000).unwrap()),
            new_position: None,
            interval_days: 12,
            ease_factor: 2.5,
            reps: 4,
            lapses: 1,
            remaining_steps: 0,
            memory: Some(MemoryState {
                stability: 10.5,
                difficulty: 5.25,
                stability_fast: 10.5,
            }),
            desired_retention: Some(0.85),
            last_review: Some(from_ms(1_699_000_000_000).unwrap()),
            flags: 3,
        };
        s.write(|tx| -> Result<()> {
            tx.insert_deck(&deck)?;
            tx.insert_note_type(&nt)?;
            tx.insert_note(&note)?;
            tx.insert_card(&card)
        })
        .unwrap();
        assert_eq!(s.decks().unwrap(), std::slice::from_ref(&deck));
        assert_eq!(s.note_types().unwrap(), [nt]);
        assert_eq!(s.notes().unwrap(), [note]);
        assert_eq!(s.cards().unwrap(), [card]);

        let failed = s.write(|tx| -> Result<()> {
            tx.insert_deck(&Deck {
                id: DeckId::new(),
                name: "Other".into(),
                description: String::new(),
                config: None,
            })?;
            tx.insert_deck(&deck) // duplicate id: fails, so "Other" rolls back
        });
        assert!(failed.is_err());
        assert_eq!(s.deck_count().unwrap(), 1);
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexti-store-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn typing_options_default_and_persist() {
        use nexti_core::typing::{AccentRule, TypingMode, TypingOptions};
        let dir = tempfile_dir();
        let path = dir.join("c.nexti");
        {
            let mut col = crate::Collection::open(&path).unwrap();
            assert_eq!(col.typing_options().unwrap(), TypingOptions::default());
            let strict = TypingOptions {
                mode: TypingMode::Forgiving,
                accents: AccentRule::Strict,
            };
            col.set_typing_options(strict).unwrap();
        }
        let col = crate::Collection::open(&path).unwrap();
        assert_eq!(col.typing_options().unwrap().accents, AccentRule::Strict);
        drop(col);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_dir_sits_beside_collection() {
        assert_eq!(
            media_dir_for(Path::new("/data/me/collection.nexti")),
            Path::new("/data/me/collection.nexti.media")
        );
    }
}
