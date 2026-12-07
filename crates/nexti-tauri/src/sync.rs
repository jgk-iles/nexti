//! Connecting the collection to a Nexti server, and syncing. The work is in
//! `nexti_sync`; these commands run off the main thread so the window stays
//! responsive during a long first upload.

use std::ops::{Deref, DerefMut};
use std::sync::MutexGuard;

use nexti_store::Collection;
use nexti_sync::SyncReport;
use serde::Serialize;
use tauri::State;

use crate::commands::{AppState, Inner};

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The collection inside the app state's lock.
struct Col<'a>(MutexGuard<'a, Inner>);

impl Deref for Col<'_> {
    type Target = Collection;
    fn deref(&self) -> &Collection {
        &self.0.col
    }
}

impl DerefMut for Col<'_> {
    fn deref_mut(&mut self) -> &mut Collection {
        &mut self.0.col
    }
}

#[derive(Serialize)]
pub struct SyncStatus {
    server: String,
    /// Unix milliseconds of the last completed sync.
    last_sync_ms: Option<i64>,
    /// Changes not yet sent.
    pending: usize,
}

/// Where the collection syncs, or null when it is local only.
#[tauri::command]
pub fn sync_status(state: State<AppState>) -> CmdResult<Option<SyncStatus>> {
    let inner = state.inner.lock().unwrap();
    let Some(t) = inner.col.sync_target().map_err(err)? else {
        return Ok(None);
    };
    Ok(Some(SyncStatus {
        server: t.server,
        last_sync_ms: t.last_sync_ms,
        pending: inner.col.sync_pending().map_err(err)?.len(),
    }))
}

/// Sign in, connect and do the first sync (which uploads the collection).
#[tauri::command(async)]
pub fn sync_connect(
    state: State<AppState>,
    server: String,
    username: String,
    password: String,
) -> CmdResult<SyncReport> {
    let server = server.trim();
    if server.is_empty() {
        return Err("enter the server's address".into());
    }
    let server = if server.contains("://") {
        server.to_owned()
    } else {
        format!("https://{server}")
    };
    let device = format!("Nexti desktop ({})", std::env::consts::OS);
    let token = nexti_sync::login(&server, username.trim(), &password, &device).map_err(err)?;
    state
        .inner
        .lock()
        .unwrap()
        .col
        .sync_connect(server.trim_end_matches('/'), &token)
        .map_err(err)?;
    nexti_sync::sync_with(|| Col(state.inner.lock().unwrap())).map_err(err)
}

#[tauri::command(async)]
pub fn sync_now(state: State<AppState>) -> CmdResult<SyncReport> {
    nexti_sync::sync_with(|| Col(state.inner.lock().unwrap())).map_err(err)
}

#[tauri::command]
pub fn sync_disconnect(state: State<AppState>) -> CmdResult<()> {
    state
        .inner
        .lock()
        .unwrap()
        .col
        .sync_disconnect()
        .map_err(err)
}
