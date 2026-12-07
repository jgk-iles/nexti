//! The note type editor: fields, card templates and styling, with a live
//! preview. Thin wrappers over `nexti_store`'s note type operations (shared
//! with REST and MCP); saving is an ordinary change as the user, so it shows
//! in history and can be undone.

use nexti_core::NoteTypeKind;
use nexti_core::ops::{ChangeSet, WriteMode};
use nexti_store::NoteTypeEdit;
use serde::Serialize;
use tauri::State;
use time::OffsetDateTime;

use crate::commands::AppState;
use crate::editor::PreviewCard;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
pub struct NoteTypeRow {
    name: String,
    cloze: bool,
    notes: usize,
}

#[derive(Serialize)]
pub struct FieldView {
    name: String,
    description: String,
    sticky: bool,
}

#[derive(Serialize)]
pub struct TemplateView {
    name: String,
    front: String,
    back: String,
    cards: usize,
}

#[derive(Serialize)]
pub struct NoteTypeView {
    name: String,
    cloze: bool,
    notes: usize,
    fields: Vec<FieldView>,
    templates: Vec<TemplateView>,
    css: String,
}

/// Every note type, with how many notes use it.
#[tauri::command]
pub fn note_types_list(state: State<AppState>) -> CmdResult<Vec<NoteTypeRow>> {
    let inner = state.inner.lock().unwrap();
    let col = &inner.col;
    col.store()
        .note_types()
        .map_err(err)?
        .into_iter()
        .map(|nt| {
            Ok(NoteTypeRow {
                notes: col.note_type_usage(nt.id).map_err(err)?.notes,
                cloze: nt.kind == NoteTypeKind::Cloze,
                name: nt.name,
            })
        })
        .collect()
}

/// One note type in full.
#[tauri::command]
pub fn note_type_get(state: State<AppState>, name: String) -> CmdResult<NoteTypeView> {
    let inner = state.inner.lock().unwrap();
    let nt = inner.col.note_type(&name).map_err(err)?;
    let usage = inner.col.note_type_usage(nt.id).map_err(err)?;
    Ok(NoteTypeView {
        cloze: nt.kind == NoteTypeKind::Cloze,
        notes: usage.notes,
        fields: nt
            .fields
            .into_iter()
            .map(|f| FieldView {
                name: f.name,
                description: f.description,
                sticky: f.sticky,
            })
            .collect(),
        templates: nt
            .templates
            .into_iter()
            .enumerate()
            .map(|(i, t)| TemplateView {
                name: t.name,
                front: t.front,
                back: t.back,
                cards: usage.cards.get(i).copied().unwrap_or(0),
            })
            .collect(),
        css: nt.css,
        name: nt.name,
    })
}

#[derive(Serialize)]
pub struct EditPreview {
    cards: Vec<PreviewCard>,
    /// What saving would do, as history will show it; or why it can't.
    summary: String,
    ok: bool,
}

/// Cards rendered under the edited note type (from its most recent note),
/// and what saving would change.
#[tauri::command]
pub fn note_type_preview(
    state: State<AppState>,
    name: String,
    edit: NoteTypeEdit,
) -> CmdResult<EditPreview> {
    let mut inner = state.inner.lock().unwrap();
    let cards = inner
        .col
        .preview_note_type_edit(&name, &edit, None)
        .map_err(err)?
        .into_iter()
        .enumerate()
        .map(|(i, c)| PreviewCard::new(c, i as u32 + 1))
        .collect();
    let (summary, ok) = match inner.col.update_note_type_op(&name, &edit) {
        Ok(op) => {
            let change = ChangeSet {
                id: nexti_core::ChangeId::new(),
                actor: nexti_core::Actor::User,
                ops: vec![op],
                idempotency_key: None,
            };
            match inner
                .col
                .submit(change, WriteMode::DryRun, OffsetDateTime::now_utc())
            {
                Ok(out) => (out.summary.join("; "), true),
                Err(e) => (e.to_string(), false),
            }
        }
        Err(e) => (e.to_string(), false),
    };
    Ok(EditPreview { cards, summary, ok })
}

/// Save the edit as the user. Returns the line for the status bar.
#[tauri::command]
pub fn note_type_save(
    state: State<AppState>,
    name: String,
    edit: NoteTypeEdit,
) -> CmdResult<String> {
    let mut inner = state.inner.lock().unwrap();
    let op = inner.col.update_note_type_op(&name, &edit).map_err(err)?;
    let change = ChangeSet {
        id: nexti_core::ChangeId::new(),
        actor: nexti_core::Actor::User,
        ops: vec![op],
        idempotency_key: None,
    };
    let out = inner
        .col
        .submit(change, WriteMode::Apply, OffsetDateTime::now_utc())
        .map_err(err)?;
    Ok(format!("{}. Undo it from History.", out.summary.join("; ")))
}
