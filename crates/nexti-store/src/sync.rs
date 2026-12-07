//! Sync with a server (decision D4).
//!
//! Every insert, update and delete in the synced tables is recorded by a
//! trigger in `sync_rows`: when it happened (`at_ms`), a collection-wide
//! sequence number (`seq`), and whether it has been pushed yet. That catches
//! every write path (ops, imports, undo, study) without each having to know
//! about sync.
//!
//! A sync is push, then pull:
//!
//! - **Push**: the client sends each unpushed row (or a tombstone) with its
//!   `at_ms`. The server keeps whichever write is newer (last writer wins).
//!   Notes merge field by field against the version the client last synced
//!   (`base`), so edits to different fields on two devices both survive.
//!   The losing edit is still in the change log, which syncs too.
//! - **Pull**: the server's rows with `seq` past the client's cursor, in
//!   order. The server is authoritative, except for rows the client changed
//!   after it pushed, which it keeps and pushes next time.
//!
//! The review log only grows in practice, so its rows never conflict.
//! Settings (tokens, sync state) and source ids stay on each device.

use std::collections::HashMap;

use rusqlite::types::Value as SqlValue;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Collection, Result, Store, StoreError, Tx};

/// Synced tables in dependency order (parents first), with primary keys.
pub const SYNC_TABLES: &[(&str, &str)] = &[
    ("deck_configs", "id"),
    ("decks", "id"),
    ("note_types", "id"),
    ("notes", "id"),
    ("cards", "id"),
    ("revlog", "id"),
    ("changes", "id"),
    ("media", "name"),
];

const NOW_MS: &str = "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)";

pub(crate) fn schema() -> String {
    let mut sql = String::from(
        "CREATE TABLE IF NOT EXISTS sync_rows (kind TEXT NOT NULL, id TEXT NOT NULL,
            at_ms INTEGER NOT NULL, seq INTEGER NOT NULL, pushed INTEGER NOT NULL DEFAULT 0,
            base TEXT, PRIMARY KEY (kind, id));
         CREATE INDEX IF NOT EXISTS sync_rows_seq ON sync_rows(seq);
         CREATE INDEX IF NOT EXISTS sync_rows_pending ON sync_rows(pushed);\n",
    );
    for (table, pk) in SYNC_TABLES {
        for (event, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
            let name = format!("sync_{table}_{}", event[..3].to_lowercase());
            sql.push_str(&format!(
                "CREATE TRIGGER IF NOT EXISTS {name} AFTER {event} ON {table} BEGIN
                   INSERT INTO sync_rows (kind, id, at_ms, seq, pushed)
                   VALUES ('{table}', {row}.{pk}, {NOW_MS},
                           (SELECT IFNULL(MAX(seq), 0) + 1 FROM sync_rows), 0)
                   ON CONFLICT (kind, id) DO UPDATE
                   SET at_ms = excluded.at_ms, seq = excluded.seq, pushed = 0;
                 END;\n"
            ));
        }
    }
    sql
}

/// Rows written before sync existed get an entry once, dated 0 so that any
/// real edit wins over them.
pub(crate) fn backfill(store: &Store) -> Result<()> {
    let done: Option<String> = store
        .conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'sync:backfilled'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let tx = store.conn.unchecked_transaction()?;
    for (table, pk) in SYNC_TABLES {
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO sync_rows (kind, id, at_ms, seq, pushed)
                 SELECT '{table}', {pk}, 0,
                        (SELECT IFNULL(MAX(seq), 0) FROM sync_rows) + row_number() OVER (), 0
                 FROM {table}"
            ),
            [],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('sync:backfilled', '1')",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

/// One row on the wire: its current columns, or `None` once deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncRow {
    pub table: String,
    pub id: String,
    pub at_ms: i64,
    /// The server's sequence number (pulls only).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: i64,
    pub row: Option<Map<String, Value>>,
    /// For notes: the fields as of the client's last sync, for merging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// What a push did on the server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PushOutcome {
    /// Rows written as sent, or merged.
    pub applied: usize,
    /// Rows where the server already had a newer write.
    pub kept_server: usize,
    /// Media the server has a record of but not the file.
    pub missing_media: Vec<String>,
}

/// A page of the server's change feed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PullPage {
    pub rows: Vec<SyncRow>,
    pub cursor: i64,
    pub more: bool,
}

/// Where this collection syncs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTarget {
    pub server: String,
    pub token: String,
    /// The last server `seq` pulled.
    pub cursor: i64,
    pub last_sync_ms: Option<i64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// On the server: last writer wins, notes merge.
    Push,
    /// On the client: the server wins, except rows changed since the push.
    Pull,
}

fn table_pk(table: &str) -> Result<&'static str> {
    SYNC_TABLES
        .iter()
        .find(|(t, _)| *t == table)
        .map(|(_, pk)| *pk)
        .ok_or_else(|| StoreError::Sync(format!("not a synced table: {table}")))
}

fn table_rank(table: &str) -> usize {
    SYNC_TABLES
        .iter()
        .position(|(t, _)| *t == table)
        .unwrap_or(usize::MAX)
}

/// Writes first (parents before children), then deletes (children first).
fn sort_for_apply(rows: &mut [SyncRow]) {
    rows.sort_by_key(|r| match r.row {
        Some(_) => (0, table_rank(&r.table) as i64, r.seq),
        None => (1, -(table_rank(&r.table) as i64), r.seq),
    });
}

fn to_json(v: SqlValue) -> Value {
    match v {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(i) => Value::from(i),
        SqlValue::Real(f) => Value::from(f),
        SqlValue::Text(s) => Value::String(s),
        SqlValue::Blob(b) => Value::String(hex::encode(b)),
    }
}

fn to_sql(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => SqlValue::Integer(i),
            None => SqlValue::Real(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(other.to_string()),
    }
}

struct Tables {
    columns: HashMap<&'static str, Vec<String>>,
    /// (column, parent table, parent column)
    parents: HashMap<&'static str, Vec<(String, String, String)>>,
}

impl Tables {
    fn load(conn: &rusqlite::Connection) -> Result<Self> {
        let mut columns = HashMap::new();
        let mut parents = HashMap::new();
        for (table, _) in SYNC_TABLES {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
            let cols = stmt
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            columns.insert(*table, cols);
            let mut stmt = conn.prepare(&format!("PRAGMA foreign_key_list({table})"))?;
            let fks = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            parents.insert(*table, fks);
        }
        Ok(Self { columns, parents })
    }
}

fn read_row(
    conn: &rusqlite::Connection,
    tables: &Tables,
    table: &str,
    id: &str,
) -> Result<Option<Map<String, Value>>> {
    let pk = table_pk(table)?;
    let cols = &tables.columns[table];
    let sql = format!(
        "SELECT {} FROM {table} WHERE {pk} = ?1",
        cols.iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    Ok(stmt
        .query_row([id], |r| {
            let mut map = Map::new();
            for (i, c) in cols.iter().enumerate() {
                map.insert(c.clone(), to_json(r.get::<_, SqlValue>(i)?));
            }
            Ok(map)
        })
        .optional()?)
}

impl Collection {
    /// The server this collection syncs with, if connected.
    pub fn sync_target(&self) -> Result<Option<SyncTarget>> {
        let conn = &self.store.conn;
        let get = |k: &str| -> Result<Option<String>> {
            Ok(conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| {
                    r.get(0)
                })
                .optional()?)
        };
        let (Some(server), Some(token)) = (get("sync:server")?, get("sync:token")?) else {
            return Ok(None);
        };
        Ok(Some(SyncTarget {
            server,
            token,
            cursor: get("sync:cursor")?
                .and_then(|c| c.parse().ok())
                .unwrap_or(0),
            last_sync_ms: get("sync:last")?.and_then(|c| c.parse().ok()),
        }))
    }

    /// Connect to a server. Switching servers starts over: everything is
    /// pushed again and the whole feed pulled.
    pub fn sync_connect(&mut self, server: &str, token: &str) -> Result<()> {
        let same = self.sync_target()?.is_some_and(|t| t.server == server);
        let tx = self.store.begin()?;
        let set = |k: &str, v: &str| {
            tx.tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            )
        };
        set("sync:server", server)?;
        set("sync:token", token)?;
        if !same {
            set("sync:cursor", "0")?;
            tx.tx
                .execute("DELETE FROM settings WHERE key = 'sync:last'", [])?;
            tx.tx
                .execute("UPDATE sync_rows SET pushed = 0, base = NULL", [])?;
        }
        tx.commit()
    }

    /// Stop syncing (the collection stays as it is).
    pub fn sync_disconnect(&mut self) -> Result<()> {
        self.store.conn.execute(
            "DELETE FROM settings WHERE key IN ('sync:server', 'sync:token', 'sync:cursor', 'sync:last')",
            [],
        )?;
        Ok(())
    }

    /// Rows not pushed yet, in the order they must be applied.
    pub fn sync_pending(&self) -> Result<Vec<SyncRow>> {
        let conn = &self.store.conn;
        let tables = Tables::load(conn)?;
        let mut stmt =
            conn.prepare("SELECT kind, id, at_ms, base FROM sync_rows WHERE pushed = 0")?;
        let keys = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(keys.len());
        for (table, id, at_ms, base) in keys {
            if table_pk(&table).is_err() {
                continue;
            }
            let row = read_row(conn, &tables, &table, &id)?;
            out.push(SyncRow {
                base: base.filter(|_| table == "notes"),
                table,
                id,
                at_ms,
                seq: 0,
                row,
            });
        }
        sort_for_apply(&mut out);
        Ok(out)
    }

    /// The server took these rows: mark them pushed unless they changed
    /// again meanwhile.
    pub fn sync_mark_pushed(&mut self, rows: &[SyncRow]) -> Result<()> {
        let tx = self.store.begin()?;
        {
            let mut stmt = tx.tx.prepare_cached(
                "UPDATE sync_rows SET pushed = 1, base = ?4 WHERE kind = ?1 AND id = ?2 AND at_ms = ?3",
            )?;
            for r in rows {
                stmt.execute(params![r.table, r.id, r.at_ms, note_fields(r)])?;
            }
        }
        tx.commit()
    }

    /// Server side of a push.
    pub fn sync_push(&mut self, mut rows: Vec<SyncRow>) -> Result<PushOutcome> {
        sort_for_apply(&mut rows);
        let tables = Tables::load(&self.store.conn)?;
        let mut out = PushOutcome::default();
        let tx = self.store.begin()?;
        for r in &rows {
            if apply_row(&tx, &tables, r, Mode::Push)? {
                out.applied += 1;
            } else {
                out.kept_server += 1;
            }
        }
        tx.commit()?;
        out.missing_media = self.missing_media()?;
        Ok(out)
    }

    /// Server side of a pull: rows changed after `cursor`, oldest first.
    pub fn sync_pull(&self, cursor: i64, limit: usize) -> Result<PullPage> {
        let conn = &self.store.conn;
        let tables = Tables::load(conn)?;
        let mut stmt = conn.prepare(
            "SELECT kind, id, at_ms, seq FROM sync_rows WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let keys = stmt
            .query_map(params![cursor, limit as i64 + 1], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = keys.len() > limit;
        let mut page = PullPage {
            rows: Vec::with_capacity(keys.len().min(limit)),
            cursor,
            more,
        };
        for (table, id, at_ms, seq) in keys.into_iter().take(limit) {
            page.cursor = seq;
            if table_pk(&table).is_err() {
                continue;
            }
            let row = read_row(conn, &tables, &table, &id)?;
            page.rows.push(SyncRow {
                table,
                id,
                at_ms,
                seq,
                row,
                base: None,
            });
        }
        Ok(page)
    }

    /// Client side of a pull: apply the server's rows and move the cursor.
    /// Returns how many rows changed here.
    pub fn sync_apply_pull(&mut self, mut rows: Vec<SyncRow>, cursor: i64) -> Result<usize> {
        sort_for_apply(&mut rows);
        let tables = Tables::load(&self.store.conn)?;
        let tx = self.store.begin()?;
        let mut changed = 0;
        for r in &rows {
            if apply_row(&tx, &tables, r, Mode::Pull)? {
                changed += 1;
            }
        }
        let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        tx.tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('sync:cursor', ?1), ('sync:last', ?2)",
            params![cursor.to_string(), now.to_string()],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// Media rows whose file is not in the media folder.
    pub fn missing_media(&self) -> Result<Vec<String>> {
        let dir = self.media_dir();
        Ok(self
            .store
            .media()?
            .into_iter()
            .filter(|m| !dir.join(&m.name).exists())
            .map(|m| m.name)
            .collect())
    }

    /// Store a media file that a media row already names, checking its hash.
    pub fn put_synced_media(&self, name: &str, bytes: &[u8]) -> Result<()> {
        use sha1::{Digest, Sha1};
        if !safe_media_name(name) {
            return Err(StoreError::Sync(format!("bad media name {name:?}")));
        }
        let want: String = self
            .store
            .conn
            .query_row("SELECT sha1 FROM media WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| StoreError::Sync(format!("no media record for {name:?}")))?;
        if hex::encode(Sha1::digest(bytes)) != want {
            return Err(StoreError::Sync(format!(
                "{name:?} does not match its hash"
            )));
        }
        std::fs::create_dir_all(self.media_dir())?;
        std::fs::write(self.media_dir().join(name), bytes)?;
        Ok(())
    }
}

/// A plain file name: no folders, no hidden files.
pub fn safe_media_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && name.len() <= 255
}

fn note_fields(r: &SyncRow) -> Option<String> {
    if r.table != "notes" {
        return None;
    }
    r.row.as_ref()?.get("fields")?.as_str().map(str::to_owned)
}

/// Apply one row. Returns false when it was not applied (the other side's
/// write was newer, or its parent is gone).
fn apply_row(tx: &Tx<'_>, tables: &Tables, r: &SyncRow, mode: Mode) -> Result<bool> {
    let conn = &tx.tx;
    let table = r.table.as_str();
    let pk = table_pk(table)?;
    let local: Option<(i64, bool)> = conn
        .query_row(
            "SELECT at_ms, pushed FROM sync_rows WHERE kind = ?1 AND id = ?2",
            params![table, r.id],
            |row| Ok((row.get(0)?, row.get::<_, i64>(1)? == 1)),
        )
        .optional()?;
    let mut at_ms = r.at_ms;
    let mut row = r.row.clone();
    match mode {
        Mode::Pull => {
            if local.is_some_and(|(_, pushed)| !pushed) {
                // Changed here since the push: ours goes up next time.
                return Ok(false);
            }
            // Already the same here (often our own push coming back): no
            // write, just note the server's time.
            if read_row(conn, tables, table, &r.id)? == row {
                conn.execute(
                    "UPDATE sync_rows SET at_ms = ?3, pushed = 1, base = ?4 WHERE kind = ?1 AND id = ?2",
                    params![table, r.id, at_ms, note_fields(r)],
                )?;
                return Ok(false);
            }
        }
        Mode::Push => {
            let local_at = local.map(|(at, _)| at).unwrap_or(0);
            let current = read_row(conn, tables, table, &r.id)?;
            if let (Some(incoming), Some(base), Some(current)) =
                (row.as_mut(), r.base.as_deref(), current.as_ref())
                && table == "notes"
                && let Some(merged) = merge_note(incoming, base, current, r.at_ms >= local_at)
            {
                *incoming = merged;
                at_ms = at_ms.max(local_at);
            } else if r.at_ms < local_at {
                return Ok(false);
            }
        }
    }

    match row {
        None => {
            if !delete_row(conn, table, pk, &r.id)? {
                return Ok(false);
            }
        }
        Some(mut row) => {
            // A child whose parent is gone (deleted on the other side) is
            // dropped; the parent's deletion reaches the other side too.
            for (col, parent, parent_col) in &tables.parents[table] {
                let Some(v) = row.get(col).filter(|v| !v.is_null()) else {
                    continue;
                };
                let found: Option<i64> = conn
                    .query_row(
                        &format!("SELECT 1 FROM {parent} WHERE {parent_col} = ?1"),
                        [to_sql(v)],
                        |r| r.get(0),
                    )
                    .optional()?;
                if found.is_none() {
                    return Ok(false);
                }
            }
            fix_unique(conn, table, &r.id, &mut row, mode)?;
            let cols = &tables.columns[table];
            let names: Vec<&String> = cols.iter().filter(|c| row.contains_key(*c)).collect();
            if !names.iter().any(|c| c.as_str() == pk) {
                return Err(StoreError::Sync(format!("{table} row without {pk}")));
            }
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({pk}) DO UPDATE SET {}",
                names
                    .iter()
                    .map(|c| format!("\"{c}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
                (1..=names.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                names
                    .iter()
                    .filter(|c| c.as_str() != pk)
                    .map(|c| format!("\"{c}\" = excluded.\"{c}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let values: Vec<SqlValue> = names.iter().map(|c| to_sql(&row[c.as_str()])).collect();
            conn.prepare_cached(&sql)?
                .execute(rusqlite::params_from_iter(values))?;
        }
    }

    // The trigger stamped the write with this machine's clock; keep the
    // original edit's time so later comparisons are fair.
    let (pushed, base) = match mode {
        Mode::Push => (0, None),
        Mode::Pull => (1, note_fields(r)),
    };
    conn.execute(
        "UPDATE sync_rows SET at_ms = ?3, pushed = ?4, base = ?5 WHERE kind = ?1 AND id = ?2",
        params![table, r.id, at_ms, pushed, base],
    )?;
    Ok(true)
}

/// Delete, taking dependants that cannot outlive the row with it. Refuses
/// (returns false) where that would throw away other content.
fn delete_row(conn: &rusqlite::Connection, table: &str, pk: &str, id: &str) -> Result<bool> {
    let used = |sql: &str| -> Result<bool> {
        Ok(conn
            .query_row(sql, [id], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some())
    };
    match table {
        "decks" if used("SELECT 1 FROM cards WHERE deck = ?1 LIMIT 1")? => return Ok(false),
        "note_types" if used("SELECT 1 FROM notes WHERE note_type = ?1 LIMIT 1")? => {
            return Ok(false);
        }
        "deck_configs" if used("SELECT 1 FROM decks WHERE config = ?1 LIMIT 1")? => {
            return Ok(false);
        }
        "notes" => {
            conn.execute(
                "DELETE FROM revlog WHERE card IN (SELECT id FROM cards WHERE note = ?1)",
                [id],
            )?;
            conn.execute("DELETE FROM cards WHERE note = ?1", [id])?;
        }
        "cards" => {
            conn.execute("DELETE FROM revlog WHERE card = ?1", [id])?;
        }
        _ => {}
    }
    let n = conn.execute(&format!("DELETE FROM {table} WHERE {pk} = ?1"), [id])?;
    if n == 0 {
        // Already gone here; still record the tombstone's time.
        conn.execute(
            "INSERT INTO sync_rows (kind, id, at_ms, seq, pushed)
             VALUES (?1, ?2, 0, (SELECT IFNULL(MAX(seq), 0) + 1 FROM sync_rows), 0)
             ON CONFLICT (kind, id) DO NOTHING",
            params![table, id],
        )?;
    }
    Ok(true)
}

/// Two devices can each create a deck called "French", or import the same
/// note: keep both. On the server the incoming row is renamed (or gets a
/// new guid); on the client the server's row is taken as is and the local
/// row in its way moves aside (the rest of the pull usually renames it
/// anyway, and otherwise it is pushed under its new name).
fn fix_unique(
    conn: &rusqlite::Connection,
    table: &str,
    id: &str,
    row: &mut Map<String, Value>,
    mode: Mode,
) -> Result<()> {
    let other = |sql: &str, v: &str| -> Result<Option<String>> {
        Ok(conn
            .query_row(sql, params![v, id], |r| r.get::<_, String>(0))
            .optional()?)
    };
    let free_name = |name: &str| -> Result<String> {
        let mut n = 2;
        loop {
            let candidate = format!("{name} ({n})");
            if other(
                "SELECT id FROM decks WHERE name = ?1 AND id <> ?2",
                &candidate,
            )?
            .is_none()
            {
                return Ok(candidate);
            }
            n += 1;
        }
    };
    let new_guid = || Value::String(uuid::Uuid::new_v4().simple().to_string());
    // Moving a row aside is not an edit: keep its sync state as it was.
    let aside = |sql: &str, value: Option<&str>, clash: &str| -> Result<()> {
        let state: Option<(i64, i64)> = conn
            .query_row(
                "SELECT at_ms, pushed FROM sync_rows WHERE kind = ?1 AND id = ?2",
                params![table, clash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        conn.execute(sql, params![value, clash])?;
        if let Some((at, pushed)) = state {
            conn.execute(
                "UPDATE sync_rows SET at_ms = ?3, pushed = ?4 WHERE kind = ?1 AND id = ?2",
                params![table, clash, at, pushed],
            )?;
        }
        Ok(())
    };
    match table {
        "decks" => {
            let Some(name) = row.get("name").and_then(Value::as_str).map(str::to_owned) else {
                return Ok(());
            };
            if let Some(clash) = other("SELECT id FROM decks WHERE name = ?1 AND id <> ?2", &name)?
            {
                let renamed = free_name(&name)?;
                match mode {
                    Mode::Push => {
                        row.insert("name".into(), Value::String(renamed));
                    }
                    Mode::Pull => {
                        aside(
                            "UPDATE decks SET name = ?1 WHERE id = ?2",
                            Some(&renamed),
                            &clash,
                        )?;
                    }
                }
            }
        }
        "notes" => {
            if let Some(guid) = row.get("guid").and_then(Value::as_str).map(str::to_owned)
                && let Some(clash) =
                    other("SELECT id FROM notes WHERE guid = ?1 AND id <> ?2", &guid)?
            {
                match mode {
                    Mode::Push => {
                        row.insert("guid".into(), new_guid());
                    }
                    Mode::Pull => {
                        aside(
                            "UPDATE notes SET guid = ?1 WHERE id = ?2",
                            new_guid().as_str(),
                            &clash,
                        )?;
                    }
                }
            }
        }
        "changes" => {
            if let Some(key) = row
                .get("idempotency_key")
                .and_then(Value::as_str)
                .map(str::to_owned)
                && let Some(clash) = other(
                    "SELECT id FROM changes WHERE idempotency_key = ?1 AND id <> ?2",
                    &key,
                )?
            {
                match mode {
                    Mode::Push => {
                        row.insert("idempotency_key".into(), Value::Null);
                    }
                    Mode::Pull => {
                        aside(
                            "UPDATE changes SET idempotency_key = ?1 WHERE id = ?2",
                            None,
                            &clash,
                        )?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Three-way merge of a note's fields: a field only one side changed since
/// `base` takes that side's value; a field both changed goes to the newer
/// write. Tags and the rest go to the newer write. `None` when the shapes
/// don't line up, so the whole note goes to the newer write instead.
fn merge_note(
    incoming: &Map<String, Value>,
    base: &str,
    current: &Map<String, Value>,
    incoming_newer: bool,
) -> Option<Map<String, Value>> {
    let parse = |v: &str| serde_json::from_str::<Vec<String>>(v).ok();
    let base = parse(base)?;
    let mine = parse(incoming.get("fields")?.as_str()?)?;
    let theirs = parse(current.get("fields")?.as_str()?)?;
    if base.len() != mine.len() || base.len() != theirs.len() {
        return None;
    }
    if incoming.get("note_type") != current.get("note_type") {
        return None;
    }
    let fields: Vec<String> = (0..base.len())
        .map(|i| {
            let (b, m, t) = (&base[i], &mine[i], &theirs[i]);
            match (m != b, t != b) {
                (true, true) if incoming_newer => m.clone(),
                (true, true) => t.clone(),
                (true, false) => m.clone(),
                _ => t.clone(),
            }
        })
        .collect();
    let mut merged = if incoming_newer {
        incoming.clone()
    } else {
        current.clone()
    };
    merged.insert(
        "fields".into(),
        Value::String(serde_json::to_string(&fields).ok()?),
    );
    let modified = |m: &Map<String, Value>| m.get("modified_ms").and_then(Value::as_i64);
    if let (Some(a), Some(b)) = (modified(incoming), modified(current)) {
        merged.insert("modified_ms".into(), Value::from(a.max(b)));
    }
    Some(merged)
}
