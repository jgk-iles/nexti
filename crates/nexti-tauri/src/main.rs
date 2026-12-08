//! Nexti desktop on Tauri v2: a spike that lives beside the GPUI app
//! (`nexti-desktop`) so the two can be compared on the same collection.
//!
//! The Rust side is thin: Tauri commands that call the same
//! `nexti_store::Collection` operations the CLI, REST, MCP and GPUI app use,
//! plus ACP pairing from `nexti-acp`. The UI is a React + TypeScript app in
//! `ui/`, built by Vite into `ui/dist`. Cards render in a sandboxed iframe served from
//! a private `nexti://` scheme with a strict CSP, like the GPUI card webview.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod browse;
mod chrome;
mod commands;
mod editor;
mod markdown;
mod note_types;
mod occlusion;
mod pair;
mod protocol;
mod sync;

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context as _, Result};
use nexti_core::study::DayClock;
use nexti_store::Collection;
use time::UtcOffset;

use commands::{AppState, Inner};

fn collection_path() -> Result<PathBuf> {
    if let Some(arg) = std::env::args_os().nth(1) {
        return Ok(arg.into());
    }
    if let Some(path) = std::env::var_os("NEXTI_COLLECTION") {
        return Ok(path.into());
    }
    let dirs = directories::ProjectDirs::from("", "", "nexti")
        .context("no home folder; pass a collection path")?;
    Ok(dirs.data_dir().join("collection.nexti"))
}

/// WebKitGTK's DMA-BUF renderer fails on some GPU drivers (notably NVIDIA's:
/// blank window or Wayland "Error 71"). Use the shared-memory path unless the
/// user has chosen otherwise. Unlike the GPUI app, no XWayland is needed:
/// the whole window is a GTK window, so it runs natively on Wayland.
#[cfg(target_os = "linux")]
fn safe_webkit_renderer() {
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: called first thing in main, before any other thread exists.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
}

fn main() -> Result<()> {
    #[cfg(target_os = "linux")]
    safe_webkit_renderer();
    // Read the local UTC offset before any threads start (the `time` crate
    // refuses afterwards on some platforms).
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let path = collection_path()?;
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let mut col = Collection::open(&path).with_context(|| format!("opening {}", path.display()))?;
    col.set_clock(DayClock {
        offset,
        rollover_hour: 4,
    });
    let media_dir = col.media_dir().to_owned();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| Ok(chrome::build_main_window(app)?))
        .register_uri_scheme_protocol("nexti", move |_ctx, req| {
            protocol::respond(req.uri().path(), &media_dir)
        })
        .manage(AppState {
            inner: Mutex::new(Inner::new(col, path)),
            pair: Mutex::default(),
        })
        .invoke_handler(tauri::generate_handler![
            commands::config,
            commands::review_calendar,
            chrome::chrome,
            chrome::chrome_repaint,
            commands::overview,
            commands::next_card,
            commands::answer,
            commands::mark_typed,
            commands::undo,
            commands::history,
            commands::undo_changes,
            commands::tokens,
            commands::token_create,
            commands::token_revoke,
            commands::set_auto_mode,
            commands::decide,
            commands::decide_items,
            commands::import,
            commands::export,
            commands::data_version,
            editor::editor_choices,
            editor::editor_open,
            editor::editor_edit,
            note_types::note_types_list,
            note_types::note_type_get,
            note_types::note_type_preview,
            note_types::note_type_save,
            editor::editor_stop_editing,
            editor::editor_state,
            editor::editor_save,
            editor::editor_resolve,
            editor::editor_add,
            editor::editor_clear,
            editor::editor_preview,
            pair::pair_agents,
            pair::pair_state,
            pair::pair_start,
            pair::pair_send,
            pair::pair_cancel,
            pair::pair_answer,
            pair::pair_stop,
            occlusion::occlusion_parse,
            occlusion::occlusion_field,
            occlusion::occlusion_note_type,
            occlusion::media_add,
            agents::agents_registry,
            agents::agents_saved,
            agents::agent_add,
            agents::agent_add_custom,
            agents::agent_remove,
            agents::agent_permissions,
            agents::agent_forget_permissions,
            browse::browse,
            browse::browse_note,
            browse::browse_suspend,
            browse::browse_move,
            browse::browse_tags,
            sync::sync_status,
            sync::sync_connect,
            sync::sync_now,
            sync::sync_disconnect,
        ])
        .run(tauri::generate_context!())
        .context("running the Tauri app")?;
    Ok(())
}
