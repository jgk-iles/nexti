//! SQLite storage. The same schema backs the desktop app's local mode and the
//! server (which may move to Postgres later; see docs/build-plan.md).

use rusqlite::Connection;

pub const SCHEMA_VERSION: u32 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS decks      (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS note_types (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
                                       fields TEXT NOT NULL, templates TEXT NOT NULL, css TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notes      (id TEXT PRIMARY KEY, note_type TEXT NOT NULL REFERENCES note_types(id),
                                       fields TEXT NOT NULL, tags TEXT NOT NULL, mtime INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS cards      (id TEXT PRIMARY KEY, note TEXT NOT NULL REFERENCES notes(id),
                                       deck TEXT NOT NULL REFERENCES decks(id), ordinal INTEGER NOT NULL,
                                       queue TEXT NOT NULL, due INTEGER, stability REAL, difficulty REAL,
                                       stability_fast REAL, flags INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS revlog     (id TEXT PRIMARY KEY, card TEXT NOT NULL REFERENCES cards(id),
                                       reviewed_at INTEGER NOT NULL, rating INTEGER NOT NULL,
                                       interval_days REAL, stability REAL, difficulty REAL, actor TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS changes    (id TEXT PRIMARY KEY, actor TEXT NOT NULL, status TEXT NOT NULL,
                                       ops TEXT NOT NULL, idempotency_key TEXT UNIQUE, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS cards_due ON cards(deck, queue, due);
"#;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &std::path::Path) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn })
    }

    pub fn deck_count(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM decks", [], |r| r.get(0))?)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn opens_empty_collection() {
        let s = super::Store::open_in_memory().unwrap();
        assert_eq!(s.deck_count().unwrap(), 0);
    }
}
