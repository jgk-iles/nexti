//! The Add screen: the note being written and agents' suggestions for it.
//! Thin wrappers over the draft operations in `nexti_store` (shared with
//! the pairing agent's MCP server through the collection file).

use nexti_core::draft::{Draft, SuggestionPart};
use nexti_core::{NoteTypeKind, render::is_stock_css};
use nexti_store::{DraftField, DraftView};
use serde::Serialize;
use tauri::State;
use time::OffsetDateTime;

use crate::commands::{AppState, actor_name};

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
pub struct NoteTypeChoice {
    name: String,
    cloze: bool,
    /// An image occlusion type: the Add screen shows the mask editor.
    occlusion: bool,
    fields: Vec<String>,
}

#[derive(Serialize)]
pub struct Choices {
    note_types: Vec<NoteTypeChoice>,
    decks: Vec<String>,
}

#[derive(Serialize)]
pub struct SuggestionView {
    id: String,
    who: String,
    comment: String,
    /// Field name to suggested value.
    fields: std::collections::BTreeMap<String, String>,
    tags: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct EditorView {
    draft: Draft,
    fields: Vec<DraftField>,
    cloze: bool,
    /// The note type is image occlusion: its first two fields (Occlusion,
    /// Image) are edited with the mask editor.
    occlusion: bool,
    cards: usize,
    duplicates: usize,
    suggestions: Vec<SuggestionView>,
}

impl From<DraftView> for EditorView {
    fn from(v: DraftView) -> Self {
        Self {
            suggestions: v
                .suggestions
                .into_iter()
                .map(|s| SuggestionView {
                    id: s.id.to_string(),
                    who: actor_name(&s.actor),
                    comment: s.comment,
                    fields: s.fields,
                    tags: s.tags,
                })
                .collect(),
            draft: v.draft,
            fields: v.fields,
            cloze: v.cloze,
            occlusion: false,
            cards: v.cards,
            duplicates: v.duplicates.len(),
        }
    }
}

fn view(col: &nexti_store::Collection) -> CmdResult<Option<EditorView>> {
    let Some(v) = col.draft_view().map_err(err)? else {
        return Ok(None);
    };
    let occlusion = col
        .store()
        .note_types()
        .map_err(err)?
        .iter()
        .any(|nt| nt.name == v.draft.note_type && nexti_core::occlusion::is_occlusion_type(nt));
    Ok(Some(EditorView {
        occlusion,
        ..EditorView::from(v)
    }))
}

/// Note types and decks to choose from.
#[tauri::command]
pub fn editor_choices(state: State<AppState>) -> CmdResult<Choices> {
    let inner = state.inner.lock().unwrap();
    let store = inner.col.store();
    Ok(Choices {
        note_types: store
            .note_types()
            .map_err(err)?
            .into_iter()
            .map(|nt| NoteTypeChoice {
                cloze: nt.kind == NoteTypeKind::Cloze,
                occlusion: nexti_core::occlusion::is_occlusion_type(&nt),
                fields: nt.fields.into_iter().map(|f| f.name).collect(),
                name: nt.name,
            })
            .collect(),
        decks: {
            let mut d: Vec<String> = store
                .decks()
                .map_err(err)?
                .into_iter()
                .map(|d| d.name)
                .collect();
            d.sort();
            d
        },
    })
}

/// The draft in progress, starting one if there is none (in `deck` when
/// given, e.g. the deck selected in the deck list).
#[tauri::command]
pub fn editor_open(state: State<AppState>, deck: Option<String>) -> CmdResult<Option<EditorView>> {
    let mut inner = state.inner.lock().unwrap();
    if inner.col.store().note_types().map_err(err)?.is_empty() {
        return Ok(None);
    }
    inner.col.open_draft(None, deck.as_deref()).map_err(err)?;
    view(&inner.col)
}

/// Open a saved note in the editor (from the browser). A new note being
/// written is put aside until the edit is saved or left.
#[tauri::command]
pub fn editor_edit(
    state: State<AppState>,
    note: nexti_core::NoteId,
) -> CmdResult<Option<EditorView>> {
    let mut inner = state.inner.lock().unwrap();
    inner.col.edit_note_in_draft(note).map_err(err)?;
    view(&inner.col)
}

/// Leave a saved note without saving; the new note put aside comes back.
#[tauri::command]
pub fn editor_stop_editing(state: State<AppState>) -> CmdResult<Option<EditorView>> {
    let mut inner = state.inner.lock().unwrap();
    inner.col.stop_editing().map_err(err)?;
    view(&inner.col)
}

/// The draft as it stands (after an agent changed it).
#[tauri::command]
pub fn editor_state(state: State<AppState>) -> CmdResult<Option<EditorView>> {
    view(&state.inner.lock().unwrap().col)
}

#[tauri::command]
pub fn editor_save(state: State<AppState>, draft: Draft) -> CmdResult<Option<EditorView>> {
    let mut inner = state.inner.lock().unwrap();
    inner.col.save_draft(draft).map_err(err)?;
    view(&inner.col)
}

/// Accept or dismiss a suggestion: all of it, or the named fields/tags.
#[tauri::command]
pub fn editor_resolve(
    state: State<AppState>,
    id: String,
    fields: Vec<String>,
    tags: bool,
    accept: bool,
) -> CmdResult<Option<EditorView>> {
    let id = uuid::Uuid::parse_str(&id).map_err(err)?;
    let mut inner = state.inner.lock().unwrap();
    inner
        .col
        .resolve_suggestion(id, &SuggestionPart { fields, tags }, accept)
        .map_err(err)?;
    view(&inner.col)
}

#[derive(Serialize)]
pub struct Added {
    line: String,
    view: Option<EditorView>,
}

/// Add the note, then start the next one.
#[tauri::command]
pub fn editor_add(state: State<AppState>) -> CmdResult<Added> {
    let mut inner = state.inner.lock().unwrap();
    let editing = inner.col.draft().map_err(err)?.and_then(|d| d.editing);
    let cards = inner.col.draft_view().map_err(err)?.map_or(0, |v| v.cards);
    let (out, next) = inner
        .col
        .add_draft(OffsetDateTime::now_utc())
        .map_err(err)?;
    let line = match editing {
        Some(_) if out.status == "unchanged" => "No changes to save.".to_owned(),
        Some(_) => "Saved the note.".to_owned(),
        None => format!(
            "Added to {}: {cards} card{}.",
            next.deck.replace("::", " / "),
            if cards == 1 { "" } else { "s" }
        ),
    };
    Ok(Added {
        line,
        view: view(&inner.col)?,
    })
}

/// Clear the note and start again (same note type and deck).
#[tauri::command]
pub fn editor_clear(state: State<AppState>) -> CmdResult<Option<EditorView>> {
    let mut inner = state.inner.lock().unwrap();
    let old = inner.col.draft().map_err(err)?;
    inner.col.discard_draft().map_err(err)?;
    let (nt, deck) = old.map_or((None, None), |d| (Some(d.note_type), Some(d.deck)));
    inner
        .col
        .open_draft(nt.as_deref(), deck.as_deref())
        .map_err(err)?;
    view(&inner.col)
}

#[derive(Serialize)]
pub struct PreviewCard {
    question: String,
    answer: String,
    css: String,
    nexti_style: bool,
    ord: u32,
}

impl PreviewCard {
    pub fn new(c: nexti_core::render::RenderedCard, ord: u32) -> Self {
        Self {
            nexti_style: is_stock_css(&c.css),
            question: c.question,
            answer: c.answer,
            css: c.css,
            ord,
        }
    }
}

/// The cards the draft would make, with pending suggestions shown as if
/// accepted when `suggested` is true. Empty when it makes none yet.
#[tauri::command]
pub fn editor_preview(state: State<AppState>, suggested: bool) -> CmdResult<Vec<PreviewCard>> {
    let inner = state.inner.lock().unwrap();
    Ok(inner
        .col
        .preview_draft(suggested)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(i, c)| PreviewCard {
            nexti_style: is_stock_css(&c.css),
            question: c.question,
            answer: c.answer,
            css: c.css,
            ord: i as u32 + 1,
        })
        .collect())
}
