//! The card browser: search, a table of cards, bulk actions. Rows and ops
//! come from `nexti_store` (`Collection::browse`, `change_tags_ops`); writes
//! are the user's own, applied at once and undoable from History.

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::{Actor, CardId, ChangeId, NoteId};
use nexti_store::{Browse, Collection, NoteView};
use serde::Serialize;
use tauri::State;
use time::OffsetDateTime;

use crate::commands::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn apply(col: &mut Collection, ops: Vec<Op>) -> CmdResult<()> {
    if ops.is_empty() {
        return Ok(());
    }
    col.submit(
        ChangeSet {
            id: ChangeId::new(),
            actor: Actor::User,
            ops,
            idempotency_key: None,
        },
        WriteMode::Apply,
        OffsetDateTime::now_utc(),
    )
    .map_err(err)?;
    Ok(())
}

/// Cards matching a search (Anki syntax; empty means every card).
#[tauri::command]
pub fn browse(state: State<AppState>, query: String, limit: Option<usize>) -> CmdResult<Browse> {
    let inner = state.inner.lock().unwrap();
    inner.col.browse(&query, limit.unwrap_or(2000)).map_err(err)
}

#[derive(Serialize)]
pub struct BrowseNote {
    note_type: String,
    decks: Vec<String>,
    /// In the note type's order.
    fields: Vec<(String, String)>,
    tags: Vec<String>,
}

/// A note's fields and tags, for the side panel.
#[tauri::command]
pub fn browse_note(state: State<AppState>, note: NoteId) -> CmdResult<BrowseNote> {
    let inner = state.inner.lock().unwrap();
    let NoteView {
        note_type,
        decks,
        mut fields,
        tags,
        ..
    } = inner.col.note(note).map_err(err)?;
    let order: Vec<String> = inner
        .col
        .store()
        .note_types()
        .map_err(err)?
        .into_iter()
        .find(|nt| nt.name == note_type)
        .map(|nt| nt.fields.into_iter().map(|f| f.name).collect())
        .unwrap_or_default();
    let mut ordered: Vec<(String, String)> = order
        .into_iter()
        .filter_map(|name| fields.remove(&name).map(|v| (name, v)))
        .collect();
    ordered.extend(fields);
    Ok(BrowseNote {
        note_type,
        decks,
        fields: ordered,
        tags,
    })
}

#[tauri::command]
pub fn browse_suspend(state: State<AppState>, cards: Vec<CardId>, suspend: bool) -> CmdResult<()> {
    let op = if suspend {
        Op::Suspend { cards }
    } else {
        Op::Unsuspend { cards }
    };
    apply(&mut state.inner.lock().unwrap().col, vec![op])
}

/// Move cards to a deck by name (created if missing).
#[tauri::command]
pub fn browse_move(state: State<AppState>, cards: Vec<CardId>, deck: String) -> CmdResult<()> {
    let mut inner = state.inner.lock().unwrap();
    let col = &mut inner.col;
    let deck = deck.trim();
    if deck.is_empty() {
        return Err("type a deck name".into());
    }
    let id = match col.deck_by_name(deck) {
        Ok(d) => d.id,
        Err(_) => {
            apply(col, col.create_deck_ops(deck).map_err(err)?)?;
            col.deck_by_name(deck).map_err(err)?.id
        }
    };
    apply(col, vec![Op::MoveCards { cards, deck: id }])
}

#[tauri::command]
pub fn browse_tags(
    state: State<AppState>,
    notes: Vec<NoteId>,
    add: Vec<String>,
    remove: Vec<String>,
) -> CmdResult<usize> {
    let mut inner = state.inner.lock().unwrap();
    let col = &mut inner.col;
    let ops = col.change_tags_ops(&notes, &add, &remove).map_err(err)?;
    let n = ops.len();
    apply(col, ops)?;
    Ok(n)
}
