//! Collection commands: the deck list, study, proposals and import. Each one
//! is a thin wrapper over `nexti_store::Collection`, so behaviour stays in
//! the core and this app only presents it.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nexti_core::render::RenderedCard;
use nexti_core::typing::Verdict;
use nexti_core::{Actor, CardId, ChangeId, DeckId, Rating};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, DeckSummary, HistoryEntry, ProposalItem};
use serde::Serialize;
use tauri::State;
use tauri_plugin_dialog::DialogExt;
use time::OffsetDateTime;

use crate::pair::PairState;

pub struct AppState {
    pub inner: Mutex<Inner>,
    pub pair: Mutex<PairState>,
}

pub struct Inner {
    pub col: Collection,
    pub path: PathBuf,
    /// When the current card was shown, for the review's time taken.
    shown: Option<(CardId, Instant)>,
    /// The current card as rendered, for marking a typed answer.
    rendered: Option<(CardId, RenderedCard)>,
}

impl Inner {
    pub fn new(col: Collection, path: PathBuf) -> Self {
        Self {
            col,
            path,
            shown: None,
            rendered: None,
        }
    }
}

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

pub fn actor_name(actor: &Actor) -> String {
    match actor {
        Actor::User => "You".into(),
        Actor::Agent { name, .. } => name.clone(),
        Actor::Token { token_id } => format!("Token {token_id}"),
    }
}

#[derive(Serialize)]
pub struct Config {
    /// `NEXTI_THEME` (dark, light), or null to follow the system.
    theme: Option<String>,
    /// Where `nexti://` resources are served from on this platform.
    resource_base: &'static str,
    collection: String,
}

#[tauri::command]
pub fn config(state: State<AppState>) -> Config {
    let inner = state.inner.lock().unwrap();
    Config {
        theme: std::env::var("NEXTI_THEME")
            .ok()
            .filter(|t| t == "dark" || t == "light"),
        resource_base: crate::protocol::BASE,
        collection: inner.path.display().to_string(),
    }
}

#[derive(Serialize)]
pub struct ProposalView {
    id: ChangeId,
    who: String,
    when: String,
    summary: Vec<String>,
    /// Every change in the proposal, one per card or edit, for review.
    items: Vec<ItemView>,
    /// Who proposed it, to turn on Auto mode for them.
    actor: Actor,
    /// Whether that actor's changes already apply without review.
    auto: bool,
}

/// One change of a proposal: the core's `ProposalItem` plus its rendered
/// card, which the core leaves out of serialized output.
#[derive(Serialize)]
pub struct ItemView {
    #[serde(flatten)]
    item: ProposalItem,
    preview: Option<PreviewView>,
}

#[derive(Serialize)]
pub struct PreviewView {
    question: String,
    answer: String,
    css: String,
    nexti_style: bool,
}

impl From<ProposalItem> for ItemView {
    fn from(mut item: ProposalItem) -> Self {
        let preview = item.preview.take().map(|c| PreviewView {
            nexti_style: nexti_core::render::is_stock_css(&c.css),
            question: c.question,
            answer: c.answer,
            css: c.css,
        });
        Self { item, preview }
    }
}

#[derive(Serialize)]
pub struct Overview {
    decks: Vec<DeckSummary>,
    proposals: Vec<ProposalView>,
    data_version: i64,
}

#[tauri::command]
pub fn overview(state: State<AppState>) -> CmdResult<Overview> {
    let mut inner = state.inner.lock().unwrap();
    let decks = inner.col.deck_list(now()).map_err(err)?;
    let offset = inner.col.clock().offset;
    let fmt = time::macros::format_description!("[day] [month repr:short] [hour]:[minute]");
    let token_names: std::collections::HashMap<String, String> = inner
        .col
        .tokens()
        .map_err(err)?
        .into_iter()
        .map(|t| (t.id, t.name))
        .collect();
    let who = |actor: &Actor| match actor {
        Actor::Token { token_id } => token_names
            .get(token_id)
            .cloned()
            .unwrap_or_else(|| actor_name(actor)),
        _ => actor_name(actor),
    };
    let proposals = inner
        .col
        .proposals()
        .map_err(err)?
        .into_iter()
        .map(|p| ProposalView {
            id: p.change.id,
            who: who(&p.change.actor),
            auto: inner.col.auto_mode(&p.change.actor).unwrap_or(false),
            actor: p.change.actor.clone(),
            when: p
                .created_at
                .to_offset(offset)
                .format(fmt)
                .unwrap_or_default(),
            summary: p.summary,
            items: p.items.into_iter().map(ItemView::from).collect(),
        })
        .collect();
    let data_version = inner.col.data_version().map_err(err)?;
    Ok(Overview {
        decks,
        proposals,
        data_version,
    })
}

/// Let an agent or token apply its changes without review (Auto mode), or
/// go back to proposing. Existing proposals still wait for review.
#[tauri::command]
pub fn set_auto_mode(state: State<AppState>, actor: Actor, on: bool) -> CmdResult<()> {
    if actor == Actor::User {
        return Err("your own changes always apply".into());
    }
    state
        .inner
        .lock()
        .unwrap()
        .col
        .set_auto_mode(&actor, on)
        .map_err(err)
}

/// Cheap check for writes by other processes (an agent over MCP, the CLI,
/// the GPUI app); the UI polls it and reloads when it changes.
#[tauri::command]
pub fn data_version(state: State<AppState>) -> CmdResult<i64> {
    state.inner.lock().unwrap().col.data_version().map_err(err)
}

#[derive(Serialize)]
pub struct ButtonView {
    rating: u8,
    label: &'static str,
    interval: String,
}

#[derive(Serialize)]
pub struct CardView {
    id: CardId,
    question: String,
    answer: String,
    css: String,
    ord: u32,
    /// The note type still has Anki's stock CSS: use Nexti's card style.
    nexti_style: bool,
    /// The card asks for a typed answer (`{{type:…}}`).
    typed: bool,
    /// Deck options: play audio when a side appears, and replay the
    /// question's audio when replaying the answer.
    autoplay: bool,
    replay_question: bool,
    buttons: Vec<ButtonView>,
    new: u32,
    learning: u32,
    review: u32,
}

#[tauri::command]
pub fn next_card(state: State<AppState>, deck: DeckId) -> CmdResult<Option<CardView>> {
    let mut inner = state.inner.lock().unwrap();
    let next = inner.col.next_card(deck, now()).map_err(err)?;
    inner.shown = next.as_ref().map(|c| (c.card.id, Instant::now()));
    inner.rendered = next.as_ref().map(|c| (c.card.id, c.rendered.clone()));
    Ok(next.map(|c| CardView {
        id: c.card.id,
        nexti_style: nexti_core::render::is_stock_css(&c.rendered.css),
        typed: c.rendered.type_answer.is_some(),
        autoplay: c.autoplay_audio,
        replay_question: c.replay_question_audio,
        question: c.rendered.question,
        answer: c.rendered.answer,
        css: c.rendered.css,
        ord: u32::from(c.card.ordinal),
        buttons: c
            .intervals
            .iter()
            .map(|(rating, interval)| ButtonView {
                rating: *rating as u8,
                label: match rating {
                    Rating::Again => "Again",
                    Rating::Hard => "Hard",
                    Rating::Good => "Good",
                    Rating::Easy => "Easy",
                },
                interval: interval.clone(),
            })
            .collect(),
        new: c.counts.new,
        learning: c.counts.learning,
        review: c.counts.review,
    }))
}

#[derive(Serialize)]
pub struct MarkedView {
    /// The answer side with the typed answer marked.
    answer: String,
    verdict: Option<Verdict>,
    accepted: bool,
    /// The rating to preselect (1 or 3), if anything was typed.
    suggested_rating: Option<u8>,
}

/// Mark what was typed into the current card's `{{type:…}}` box.
#[tauri::command]
pub fn mark_typed(state: State<AppState>, card: CardId, typed: String) -> CmdResult<MarkedView> {
    let inner = state.inner.lock().unwrap();
    let rendered = match &inner.rendered {
        Some((id, r)) if *id == card => r,
        _ => return Err("that card is no longer showing".into()),
    };
    let opts = inner.col.typing_options().map_err(err)?;
    let (answer, grade) = rendered.answer_with_typed(&typed, opts);
    Ok(MarkedView {
        answer,
        verdict: grade.as_ref().map(|g| g.verdict),
        accepted: grade.as_ref().is_some_and(|g| g.accepted),
        suggested_rating: grade.map(|g| g.suggested_rating as u8),
    })
}

#[tauri::command]
pub fn answer(state: State<AppState>, card: CardId, rating: u8) -> CmdResult<()> {
    let rating = Rating::from_number(rating).ok_or("rating must be 1 to 4")?;
    let mut inner = state.inner.lock().unwrap();
    let taken = match inner.shown {
        Some((id, at)) if id == card => at.elapsed().min(Duration::from_secs(60)).as_millis(),
        _ => 0,
    } as u32;
    inner
        .col
        .answer(card, rating, now(), Actor::User, taken)
        .map_err(err)?;
    Ok(())
}

/// What the session that began at `since_ms` (Unix milliseconds) achieved in
/// a deck, for the end-of-session screen.
#[tauri::command]
pub fn session_summary(
    state: State<AppState>,
    deck: DeckId,
    since_ms: i64,
) -> CmdResult<nexti_core::summary::SessionSummary> {
    let inner = state.inner.lock().unwrap();
    let since =
        OffsetDateTime::from_unix_timestamp_nanos(since_ms as i128 * 1_000_000).map_err(err)?;
    inner.col.session_summary(deck, since, now()).map_err(err)
}

/// Undo the last answer; true if there was one.
#[tauri::command]
pub fn undo(state: State<AppState>) -> CmdResult<bool> {
    let mut inner = state.inner.lock().unwrap();
    Ok(inner.col.undo_last_answer().map_err(err)?.is_some())
}

#[derive(Serialize)]
pub struct TokenView {
    id: String,
    name: String,
    scopes: Vec<String>,
    decks: Vec<String>,
    auto: bool,
}

/// API tokens for the REST API and remote agents.
#[tauri::command]
pub fn tokens(state: State<AppState>) -> CmdResult<Vec<TokenView>> {
    let inner = state.inner.lock().unwrap();
    inner
        .col
        .tokens()
        .map_err(err)?
        .into_iter()
        .map(|t| {
            Ok(TokenView {
                auto: inner.col.auto_mode(&t.actor()).map_err(err)?,
                id: t.id,
                name: t.name,
                scopes: t
                    .scopes
                    .iter()
                    .map(|s| format!("{s:?}").to_lowercase())
                    .collect(),
                decks: t.decks,
            })
        })
        .collect()
}

/// Create a token; returns its secret, which is shown only now.
#[tauri::command]
pub fn token_create(
    state: State<AppState>,
    name: String,
    scopes: Vec<String>,
    decks: Vec<String>,
    auto: bool,
) -> CmdResult<String> {
    let mut inner = state.inner.lock().unwrap();
    let scopes = scopes
        .iter()
        .map(|s| nexti_store::Scope::parse(s).ok_or(format!("unknown scope {s}")))
        .collect::<Result<_, _>>()?;
    let decks: Vec<String> = decks
        .into_iter()
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .collect();
    for d in &decks {
        inner.col.deck_by_name(d).map_err(err)?;
    }
    let name = if name.trim().is_empty() {
        "token"
    } else {
        name.trim()
    };
    let (info, secret) = inner.col.create_token(name, scopes, decks).map_err(err)?;
    if auto {
        inner.col.set_auto_mode(&info.actor(), true).map_err(err)?;
    }
    Ok(secret)
}

#[tauri::command]
pub fn token_revoke(state: State<AppState>, id: String) -> CmdResult<()> {
    state
        .inner
        .lock()
        .unwrap()
        .col
        .revoke_token(&id)
        .map_err(err)?;
    Ok(())
}

/// The change log, newest first.
#[tauri::command]
pub fn history(state: State<AppState>, limit: Option<usize>) -> CmdResult<Vec<HistoryEntry>> {
    let inner = state.inner.lock().unwrap();
    inner.col.history(limit.unwrap_or(200)).map_err(err)
}

/// Undo changes from the log (the user's undo applies at once). Returns
/// one line per change undone.
#[tauri::command]
pub fn undo_changes(state: State<AppState>, ids: Vec<ChangeId>) -> CmdResult<Vec<String>> {
    let mut inner = state.inner.lock().unwrap();
    let set = inner.col.undo_change_set(&ids, Actor::User).map_err(err)?;
    let out = inner
        .col
        .submit(set, nexti_core::ops::WriteMode::Apply, now())
        .map_err(err)?;
    Ok(out.summary)
}

/// Accept or reject one proposal, or all of them when `id` is null.
#[tauri::command]
pub fn decide(state: State<AppState>, id: Option<ChangeId>, accept: bool) -> CmdResult<usize> {
    let mut inner = state.inner.lock().unwrap();
    let ids: Vec<ChangeId> = match id {
        Some(id) => vec![id],
        None => inner
            .col
            .proposals()
            .map_err(err)?
            .iter()
            .map(|p| p.change.id)
            .collect(),
    };
    for id in &ids {
        if accept {
            inner.col.accept(*id, now()).map_err(err)?;
        } else {
            inner.col.reject(*id).map_err(err)?;
        }
    }
    Ok(ids.len())
}

/// Accept or reject some changes of one proposal (by item index); the rest
/// keep waiting for review.
#[tauri::command]
pub fn decide_items(
    state: State<AppState>,
    id: ChangeId,
    items: Vec<usize>,
    accept: bool,
) -> CmdResult<()> {
    let mut inner = state.inner.lock().unwrap();
    if accept {
        inner.col.accept_items(id, &items, now()).map_err(err)
    } else {
        inner.col.reject_items(id, &items).map_err(err)
    }
}

/// Export the collection: an `.apkg`, or Nexti's full export when the
/// chosen name ends in `.zip`. Returns a line for the status bar, or null if
/// the user cancelled.
#[tauri::command]
pub async fn export(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Export")
        .set_file_name("collection.apkg")
        .add_filter("Anki package", &["apkg"])
        .add_filter("Nexti full export (JSON, SQLite and media)", &["zip"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = file.into_path().map_err(err)?;
    let inner = state.inner.lock().unwrap();
    let full = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let s = if full {
        nexti_import::export_full(inner.col.store(), inner.col.media_dir(), &path)
    } else {
        nexti_import::export_apkg(
            inner.col.store(),
            inner.col.media_dir(),
            &path,
            &nexti_import::ExportOptions::default(),
        )
    }
    .map_err(|e| format!("Export failed: {e:#}"))?;
    Ok(Some(format!(
        "Exported {} notes, {} cards, {} reviews and {} media files to {}.",
        s.notes,
        s.cards,
        s.reviews,
        s.media,
        path.file_name().unwrap_or_default().to_string_lossy()
    )))
}

/// Pick an `.apkg`/`.colpkg` and import it. Returns a line for the status
/// bar, or null if the user cancelled.
#[tauri::command]
pub async fn import(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Import")
        .add_filter("Anki package", &["apkg", "colpkg"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = file.into_path().map_err(err)?;
    let mut inner = state.inner.lock().unwrap();
    let media = inner.col.media_dir().to_owned();
    let r = import_package(
        &path,
        inner.col.store_mut(),
        &media,
        ImportOptions::default(),
    )
    .map_err(|e| format!("Import failed: {e:#}"))?;
    let c = &r.counts;
    Ok(Some(format!(
        "Imported {}: {} notes, {} cards, {} reviews, {} media files.",
        r.source, c.notes.imported, c.cards.imported, c.reviews.imported, c.media.imported
    )))
}
