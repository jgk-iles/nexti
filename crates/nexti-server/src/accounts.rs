//! Who can use this server, and where their collection is (M7.1).
//!
//! Two modes:
//! - Single user: `nexti-server <collection>`. Tokens live in that
//!   collection. Signing in (OAuth for remote agents, or `/v1/auth/login`)
//!   needs the password in `NEXTI_PASSWORD`.
//! - Several users: `nexti-server --data <dir>`. `<dir>/accounts.sqlite`
//!   holds users (Argon2 password hashes) and an index of which user each
//!   token belongs to; each user has their own collection file at
//!   `<dir>/users/<id>/collection.nexti` (decision D2: one SQLite file per
//!   user). Add users with `nexti-server user add <name> --data <dir>`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use nexti_store::{Collection, Scope, TokenInfo};
use rusqlite::{Connection, OptionalExtension, params};

pub type Shared = Arc<Mutex<Collection>>;

pub enum Accounts {
    Single {
        col: Shared,
        password: Option<String>,
    },
    Multi {
        dir: PathBuf,
        db: Mutex<Connection>,
        open: Mutex<HashMap<String, Shared>>,
    },
}

/// A signed-in user.
#[derive(Debug, Clone)]
pub struct User {
    pub id: String,
    pub name: String,
}

fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes())
        .map_err(|e| anyhow::anyhow!("making a salt: {e}"))?;
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hashing the password: {e}"))?
        .to_string())
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn token_id(secret: &str) -> Option<&str> {
    secret
        .strip_prefix("nxt_")?
        .split_once('_')
        .map(|(id, _)| id)
}

const ACCOUNTS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS users (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  password TEXT NOT NULL, created_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS tokens (id TEXT PRIMARY KEY, user TEXT NOT NULL REFERENCES users(id));
";

impl Accounts {
    pub fn single(col: Collection, password: Option<String>) -> Self {
        Self::Single {
            col: Arc::new(Mutex::new(col)),
            password: password.filter(|p| !p.is_empty()),
        }
    }

    pub fn multi(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir.join("users"))
            .with_context(|| format!("creating {}", dir.display()))?;
        let db = Connection::open(dir.join("accounts.sqlite"))?;
        db.execute_batch(ACCOUNTS_SCHEMA)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self::Multi {
            dir: dir.to_owned(),
            db: Mutex::new(db),
            open: Mutex::new(HashMap::new()),
        })
    }

    /// Add a user with a password; returns their id.
    pub fn add_user(&self, name: &str, password: &str) -> Result<String> {
        let Self::Multi { db, .. } = self else {
            anyhow::bail!("users exist only with --data; a single-user server uses NEXTI_PASSWORD");
        };
        anyhow::ensure!(!name.trim().is_empty(), "give a user name");
        anyhow::ensure!(
            password.chars().count() >= 8,
            "use a password of at least 8 characters"
        );
        let id = uuid::Uuid::now_v7().simple().to_string();
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO users (id, name, password, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![
                    id,
                    name.trim(),
                    hash_password(password)?,
                    time::OffsetDateTime::now_utc().unix_timestamp() * 1000
                ],
            )
            .with_context(|| format!("a user named {name:?} may already exist"))?;
        Ok(id)
    }

    pub fn users(&self) -> Result<Vec<User>> {
        match self {
            Self::Single { .. } => Ok(vec![User {
                id: "owner".into(),
                name: "owner".into(),
            }]),
            Self::Multi { db, .. } => {
                let db = db.lock().unwrap();
                let mut stmt = db.prepare("SELECT id, name FROM users ORDER BY name")?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok(User {
                            id: r.get(0)?,
                            name: r.get(1)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            }
        }
    }

    /// Check a user name and password.
    pub fn login(&self, name: &str, password: &str) -> Result<Option<User>> {
        match self {
            Self::Single { password: want, .. } => Ok(match want {
                Some(want) if same(want, password) => Some(User {
                    id: "owner".into(),
                    name: "owner".into(),
                }),
                _ => None,
            }),
            Self::Multi { db, .. } => {
                let row: Option<(String, String, String)> = db
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT id, name, password FROM users WHERE name = ?1",
                        [name.trim()],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                Ok(row
                    .filter(|(_, _, hash)| verify_password(password, hash))
                    .map(|(id, name, _)| User { id, name }))
            }
        }
    }

    /// Whether anyone can sign in at all (single-user mode needs a password).
    pub fn can_login(&self) -> bool {
        match self {
            Self::Single { password, .. } => password.is_some(),
            Self::Multi { .. } => true,
        }
    }

    /// A user's collection, opened once and shared.
    pub fn collection(&self, user: &str) -> Result<Shared> {
        match self {
            Self::Single { col, .. } => Ok(col.clone()),
            Self::Multi { dir, open, .. } => {
                let mut open = open.lock().unwrap();
                if let Some(c) = open.get(user) {
                    return Ok(c.clone());
                }
                anyhow::ensure!(user.chars().all(|c| c.is_ascii_hexdigit()), "bad user id");
                let folder = dir.join("users").join(user);
                std::fs::create_dir_all(&folder)?;
                let col = Arc::new(Mutex::new(Collection::open(
                    &folder.join("collection.nexti"),
                )?));
                open.insert(user.to_owned(), col.clone());
                Ok(col)
            }
        }
    }

    /// Create a token for a user (after they signed in).
    pub fn create_token(
        &self,
        user: &str,
        name: &str,
        scopes: BTreeSet<Scope>,
        decks: Vec<String>,
    ) -> Result<(TokenInfo, String)> {
        let col = self.collection(user)?;
        let (info, secret) = col.lock().unwrap().create_token(name, scopes, decks)?;
        if let Self::Multi { db, .. } = self {
            db.lock().unwrap().execute(
                "INSERT OR REPLACE INTO tokens (id, user) VALUES (?1, ?2)",
                params![info.id, user],
            )?;
        }
        Ok((info, secret))
    }

    /// The collection and token a secret belongs to, if it is valid.
    pub fn resolve(&self, secret: &str) -> Result<Option<(Shared, TokenInfo)>> {
        let Some(id) = token_id(secret) else {
            return Ok(None);
        };
        match self {
            Self::Single { col, .. } => {
                let token = col.lock().unwrap().verify_token(secret)?;
                Ok(token.map(|t| (col.clone(), t)))
            }
            Self::Multi { db, .. } => {
                let user: Option<String> = db
                    .lock()
                    .unwrap()
                    .query_row("SELECT user FROM tokens WHERE id = ?1", [id], |r| r.get(0))
                    .optional()?;
                let candidates = match user {
                    Some(u) => vec![u],
                    // Made with `nexti token create` on the user's file: look
                    // it up once, then remember it.
                    None => self.users()?.into_iter().map(|u| u.id).collect(),
                };
                for user in candidates {
                    let col = self.collection(&user)?;
                    let token = col.lock().unwrap().verify_token(secret)?;
                    if let Some(t) = token {
                        db.lock().unwrap().execute(
                            "INSERT OR REPLACE INTO tokens (id, user) VALUES (?1, ?2)",
                            params![t.id, user],
                        )?;
                        return Ok(Some((col, t)));
                    }
                }
                Ok(None)
            }
        }
    }
}
