//! Commands behind the image occlusion mask editor (ui/src/components/Occlusion.tsx). The
//! shapes ↔ field text conversion and the note type live in the core, so the
//! editor builds exactly the notes Anki and the MCP tools do.

use nexti_core::Actor;
use nexti_core::occlusion::{self, Occlusion};
use tauri::State;
use tauri::ipc::{InvokeBody, Request};

use crate::commands::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub fn occlusion_parse(text: String) -> Vec<Occlusion> {
    occlusion::parse_field(&text)
}

#[tauri::command]
pub fn occlusion_field(masks: Vec<Occlusion>) -> String {
    occlusion::to_field(&masks)
}

/// The collection's image occlusion note type name, adding Anki's stock one
/// (as a change by the user) when it has none.
#[tauri::command]
pub fn occlusion_note_type(state: State<AppState>) -> CmdResult<String> {
    let mut inner = state.inner.lock().unwrap();
    if let Some(nt) = inner.col.occlusion_note_type().map_err(err)? {
        return Ok(nt.name);
    }
    inner
        .col
        .add_occlusion_note_type(Actor::User, time::OffsetDateTime::now_utc())
        .map_err(err)?;
    Ok(occlusion::stock_note_type().name)
}

/// Add an image to the collection's media. The body is the file's bytes and
/// the `x-name` header its (percent-encoded) file name; returns the name to
/// reference it by.
#[tauri::command]
pub fn media_add(state: State<AppState>, request: Request<'_>) -> CmdResult<String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("expected the file's bytes".into());
    };
    let name = request
        .headers()
        .get("x-name")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode)
        .unwrap_or_else(|| "image".into());
    let inner = state.inner.lock().unwrap();
    inner.col.add_media(&name, bytes).map_err(err)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (
                b.get(i + 1).and_then(|&c| hex(c)),
                b.get(i + 2).and_then(|&c| hex(c)),
            )
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
