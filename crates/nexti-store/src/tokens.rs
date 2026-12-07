//! API tokens: scoped, optionally limited to some decks, for the REST API
//! and remote MCP. A token's writes are made as `Actor::Token`, so they are
//! proposals unless the user turns on Auto mode for it.
//!
//! Only a SHA-256 hash of the secret is stored. The secret is shown once,
//! when the token is created.

use std::collections::BTreeSet;

use nexti_core::ops::Op;
use nexti_core::*;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::agent::{AgentError, AgentResult};
use crate::{Collection, Result, from_ms, to_ms};

/// What a token may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Read decks, notes, cards, stats and history.
    Read,
    /// Add notes and decks (nothing else).
    Add,
    /// Edit, move, suspend and undo; change presets.
    Edit,
    /// Study: fetch due cards and record answers.
    Review,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "read" => Self::Read,
            "add" => Self::Add,
            "edit" => Self::Edit,
            "review" => Self::Review,
            _ => return None,
        })
    }
}

/// A token, without its secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenInfo {
    /// Short public id; history shows changes as "token <id>".
    pub id: String,
    pub name: String,
    pub scopes: BTreeSet<Scope>,
    /// Deck names it is limited to (with their subdecks); empty = all.
    pub decks: Vec<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    info: StoredInfo,
    hash: String,
}

#[derive(Serialize, Deserialize)]
struct StoredInfo {
    id: String,
    name: String,
    scopes: BTreeSet<Scope>,
    decks: Vec<String>,
    created_ms: i64,
}

fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

fn forbidden(msg: impl Into<String>) -> AgentError {
    AgentError::Forbidden(msg.into())
}

impl TokenInfo {
    pub fn actor(&self) -> Actor {
        Actor::Token {
            token_id: self.id.clone(),
        }
    }

    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Whether a deck (by name) is inside the token's decks.
    pub fn allows_deck_name(&self, name: &str) -> bool {
        if self.decks.is_empty() {
            return true;
        }
        let name = name.to_lowercase();
        self.decks.iter().any(|d| {
            let d = d.to_lowercase();
            name == d || name.starts_with(&format!("{d}::"))
        })
    }
}

impl Collection {
    /// Create a token. Returns it and its secret, which is not stored and
    /// cannot be shown again.
    pub fn create_token(
        &mut self,
        name: &str,
        scopes: BTreeSet<Scope>,
        decks: Vec<String>,
    ) -> Result<(TokenInfo, String)> {
        let id = uuid::Uuid::new_v4().simple().to_string()[..10].to_owned();
        let secret = format!(
            "nxt_{id}_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let now = OffsetDateTime::now_utc();
        let stored = Stored {
            info: StoredInfo {
                id: id.clone(),
                name: name.to_owned(),
                scopes: scopes.clone(),
                decks: decks.clone(),
                created_ms: to_ms(now),
            },
            hash: hash(&secret),
        };
        self.store.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            params![format!("token:{id}"), serde_json::to_string(&stored)?],
        )?;
        let info = TokenInfo {
            id,
            name: name.to_owned(),
            scopes,
            decks,
            created_at: from_ms(to_ms(now))?,
        };
        Ok((info, secret))
    }

    pub fn tokens(&self) -> Result<Vec<TokenInfo>> {
        let mut stmt = self
            .store
            .conn
            .prepare("SELECT value FROM settings WHERE key LIKE 'token:%' ORDER BY key")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for v in rows {
            let s: Stored = serde_json::from_str(&v)?;
            out.push(Self::info(s.info)?);
        }
        out.sort_by_key(|t| t.created_at);
        Ok(out)
    }

    fn info(s: StoredInfo) -> Result<TokenInfo> {
        Ok(TokenInfo {
            id: s.id,
            name: s.name,
            scopes: s.scopes,
            decks: s.decks,
            created_at: from_ms(s.created_ms)?,
        })
    }

    /// Revoke a token by id; false if there was none.
    pub fn revoke_token(&mut self, id: &str) -> Result<bool> {
        Ok(self.store.conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            [format!("token:{id}")],
        )? > 0)
    }

    /// The token a secret belongs to, if it is valid.
    pub fn verify_token(&self, secret: &str) -> Result<Option<TokenInfo>> {
        let Some(id) = secret
            .strip_prefix("nxt_")
            .and_then(|s| s.split_once('_'))
            .map(|(id, _)| id)
        else {
            return Ok(None);
        };
        let v: Option<String> = self
            .store
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [format!("token:{id}")],
                |r| r.get(0),
            )
            .optional()?;
        let Some(v) = v else { return Ok(None) };
        let s: Stored = serde_json::from_str(&v)?;
        // Compare hashes in constant time.
        let want = s.hash.as_bytes();
        let got = hash(secret);
        let got = got.as_bytes();
        let same = want.len() == got.len()
            && want.iter().zip(got).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        if !same {
            return Ok(None);
        }
        Ok(Some(Self::info(s.info)?))
    }

    /// Check a token may make these changes: the scope each op needs, and
    /// for a deck-limited token, that every deck, note and card involved is
    /// inside its decks.
    pub fn check_token_ops(&self, token: &TokenInfo, ops: &[Op]) -> AgentResult<()> {
        let decks = self.store.decks()?;
        let deck_name = |id: &DeckId| decks.iter().find(|d| d.id == *id).map(|d| d.name.clone());
        let limited = !token.decks.is_empty();
        let deck_ok = |id: &DeckId| deck_name(id).is_some_and(|n| token.allows_deck_name(&n));
        let card_ok = |c: &CardId| -> AgentResult<bool> {
            Ok(!limited || self.card(*c).map(|c| deck_ok(&c.deck)).unwrap_or(false))
        };
        let note_ok = |n: &NoteId| -> AgentResult<bool> {
            if !limited {
                return Ok(true);
            }
            let mut stmt = self
                .store
                .conn
                .prepare_cached("SELECT deck FROM cards WHERE note = ?1")?;
            let decks: Vec<String> = stmt
                .query_map([n.0.to_string()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(!decks.is_empty()
                && decks.iter().all(|d| {
                    crate::parse_uuid(d)
                        .map(|u| deck_ok(&DeckId(u)))
                        .unwrap_or(false)
                }))
        };
        for op in ops {
            match op {
                Op::CreateDeck { deck } => {
                    if !token.has(Scope::Add) {
                        return Err(forbidden("adding needs the add scope"));
                    }
                    if !token.allows_deck_name(&deck.name) {
                        return Err(forbidden(format!(
                            "deck {:?} is outside its decks",
                            deck.name
                        )));
                    }
                }
                Op::AddNote { deck, .. } => {
                    if !token.has(Scope::Add) {
                        return Err(forbidden("adding needs the add scope"));
                    }
                    // A deck created earlier in the same change set is checked
                    // by name above; one that exists is checked here.
                    if limited && deck_name(deck).is_some() && !deck_ok(deck) {
                        return Err(forbidden("that deck is outside its decks"));
                    }
                }
                Op::UpdateNoteFields { note, .. } | Op::SetTags { note, .. } => {
                    if !token.has(Scope::Edit) {
                        return Err(forbidden("editing needs the edit scope"));
                    }
                    if !note_ok(note)? {
                        return Err(forbidden("that note is outside its decks"));
                    }
                }
                Op::MoveCards { cards, deck } => {
                    if !token.has(Scope::Edit) {
                        return Err(forbidden("moving cards needs the edit scope"));
                    }
                    if limited && !deck_ok(deck) {
                        return Err(forbidden("that deck is outside its decks"));
                    }
                    for c in cards {
                        if !card_ok(c)? {
                            return Err(forbidden("a card is outside its decks"));
                        }
                    }
                }
                Op::Suspend { cards } | Op::Unsuspend { cards } => {
                    if !token.has(Scope::Edit) {
                        return Err(forbidden("suspending needs the edit scope"));
                    }
                    for c in cards {
                        if !card_ok(c)? {
                            return Err(forbidden("a card is outside its decks"));
                        }
                    }
                }
                Op::CreateNoteType { .. } => {
                    if !token.has(Scope::Add) {
                        return Err(forbidden("adding a note type needs the add scope"));
                    }
                }
                Op::SetDeckConfig { .. } | Op::Undo { .. } | Op::UpdateNoteType { .. } => {
                    if !token.has(Scope::Edit) {
                        return Err(forbidden("this needs the edit scope"));
                    }
                    if limited {
                        return Err(forbidden(
                            "a deck-limited token cannot change presets or note types, or undo",
                        ));
                    }
                }
                Op::Import(_) | Op::Answer { .. } => {
                    return Err(forbidden("this kind of change cannot be submitted"));
                }
            }
        }
        Ok(())
    }

    /// Whether a deck-limited token can see a card.
    pub fn token_sees_card(&self, token: &TokenInfo, card: &Card) -> Result<bool> {
        if token.decks.is_empty() {
            return Ok(true);
        }
        Ok(self
            .store
            .decks()?
            .iter()
            .find(|d| d.id == card.deck)
            .is_some_and(|d| token.allows_deck_name(&d.name)))
    }
}
