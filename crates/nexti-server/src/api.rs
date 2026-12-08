//! `/v1` routes, their request and response shapes, and the OpenAPI spec
//! generated from them.

use std::collections::BTreeMap;

use axum::extract::{Path, Query};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::*;
use nexti_store::{
    AgentError, Collection, FieldEdit, NoteTypeEdit, Scope, StoreError, TemplateEdit, TokenInfo,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{IntoParams, Modify, OpenApi, ToSchema};

use crate::AppState;
use crate::auth::Auth;

// ---------- errors ----------

/// An error: `{"error": {"code": "...", "message": "..."}}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
}

#[derive(Serialize, ToSchema)]
pub struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize, ToSchema)]
pub struct ErrorDetail {
    /// unauthorized, forbidden, not_found, invalid, rate_limited or internal.
    code: String,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
        }
    }
    pub fn unauthorized(m: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", m)
    }
    pub fn forbidden(m: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", m)
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", m)
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", m)
    }
    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!("{e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string())
    }
    pub fn rate_limited(retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!("too many requests; retry in {retry_after}s"),
            )
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code.into(),
                message: self.message,
            },
        };
        let mut r = (self.status, Json(body)).into_response();
        if let Some(s) = self.retry_after
            && let Ok(v) = HeaderValue::from_str(&s.to_string())
        {
            r.headers_mut().insert(header::RETRY_AFTER, v);
        }
        r
    }
}

impl From<AgentError> for ApiError {
    fn from(e: AgentError) -> Self {
        match e {
            AgentError::Forbidden(m) => Self::forbidden(m),
            AgentError::Op(ops::OpError::NotFound(m)) => Self::not_found(m),
            AgentError::Op(e) => Self::invalid(e.to_string()),
            AgentError::Store(e) => e.into(),
        }
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Search(e) => Self::invalid(format!("search: {e}")),
            StoreError::Undo(m) => Self::invalid(format!("cannot undo: {m}")),
            e => Self::internal(e),
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

fn parse_id(s: &str) -> Result<uuid::Uuid, ApiError> {
    uuid::Uuid::parse_str(s).map_err(|_| ApiError::invalid(format!("{s:?} is not an id")))
}

// ---------- shapes ----------

#[derive(Serialize, ToSchema)]
pub struct Health {
    status: &'static str,
    version: &'static str,
}

#[derive(Serialize, ToSchema)]
pub struct DeckOut {
    id: String,
    name: String,
    /// Nesting depth: "A::B" is 1.
    depth: usize,
    /// Due today, within daily limits, including subdecks.
    new: u32,
    learning: u32,
    review: u32,
}

#[derive(Serialize, ToSchema)]
pub struct NoteTypeOut {
    id: String,
    name: String,
    /// "standard" or "cloze".
    kind: String,
    fields: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct NoteTypeDetail {
    id: String,
    name: String,
    /// "standard" or "cloze".
    kind: String,
    fields: Vec<FieldOut>,
    templates: Vec<TemplateOut>,
    css: String,
    /// Notes of this type.
    notes: usize,
}

#[derive(Serialize, ToSchema)]
pub struct FieldOut {
    name: String,
    description: String,
    sticky: bool,
}

#[derive(Serialize, ToSchema)]
pub struct TemplateOut {
    name: String,
    front: String,
    back: String,
    /// Cards made from this template.
    cards: usize,
}

/// A change to a note type. Anything left out stays as it is. Fields and
/// templates are listed whole, in their new order; each keeps the contents
/// of the current one named in `from` (or with the same name), and a new
/// name makes a new one. Renaming a field updates the templates that use it.
#[derive(Deserialize, ToSchema)]
pub struct NoteTypeChange {
    name: Option<String>,
    fields: Option<Vec<FieldChange>>,
    templates: Option<Vec<TemplateChange>>,
    css: Option<String>,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, ToSchema)]
pub struct FieldChange {
    name: String,
    /// The current field whose contents it keeps.
    from: Option<String>,
    description: Option<String>,
    sticky: Option<bool>,
}

#[derive(Deserialize, ToSchema)]
pub struct TemplateChange {
    name: String,
    /// The current template it continues, keeping its cards.
    from: Option<String>,
    front: Option<String>,
    back: Option<String>,
}

impl NoteTypeChange {
    fn edit(self) -> NoteTypeEdit {
        NoteTypeEdit {
            name: self.name,
            fields: self.fields.map(|fs| {
                fs.into_iter()
                    .map(|f| FieldEdit {
                        name: f.name,
                        from: f.from,
                        description: f.description,
                        sticky: f.sticky,
                    })
                    .collect()
            }),
            templates: self.templates.map(|ts| {
                ts.into_iter()
                    .map(|t| TemplateEdit {
                        name: t.name,
                        from: t.from,
                        front: t.front,
                        back: t.back,
                    })
                    .collect()
            }),
            css: self.css,
        }
    }
}

#[derive(Deserialize, IntoParams)]
pub struct PreviewQuery {
    /// A note of this type to show (default: the most recently changed).
    note: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct CardPreview {
    question: String,
    answer: String,
    css: String,
}

#[derive(Serialize, ToSchema)]
pub struct NoteOut {
    id: String,
    note_type: String,
    decks: Vec<String>,
    fields: BTreeMap<String, String>,
    tags: Vec<String>,
    cards: usize,
}

#[derive(Serialize, ToSchema)]
pub struct CardOut {
    id: String,
    note: String,
    deck: String,
    ordinal: u16,
    /// new, learning, review or relearning.
    state: String,
    /// active, suspended, buried…
    queue: String,
    #[schema(value_type = Option<String>, format = DateTime)]
    #[serde(with = "time::serde::rfc3339::option")]
    due: Option<OffsetDateTime>,
    interval_days: u32,
    reps: u32,
    lapses: u32,
    stability: Option<f32>,
    difficulty: Option<f32>,
}

#[derive(Serialize, ToSchema)]
pub struct WriteOut {
    change_id: String,
    /// "dry_run", "proposed" or "applied". Token writes are proposed unless
    /// the user turned on Auto mode for the token.
    status: String,
    /// One line per change, as the user will see it.
    summary: Vec<String>,
}

#[derive(Deserialize, ToSchema, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Apply now (becomes a proposal unless Auto mode is on for the token).
    #[default]
    Apply,
    /// Always leave it for the user to review.
    Propose,
    /// Validate and describe; change nothing.
    DryRun,
}

impl From<Mode> for WriteMode {
    fn from(m: Mode) -> Self {
        match m {
            Mode::Apply => WriteMode::Apply,
            Mode::Propose => WriteMode::Propose,
            Mode::DryRun => WriteMode::DryRun,
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct NewDeck {
    /// Full name, e.g. "French::Verbs"; missing parents are created too.
    name: String,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, ToSchema)]
pub struct NewNote {
    /// Deck name; it must exist (create it with POST /v1/decks).
    deck: String,
    /// Note type name, e.g. "Basic" or "Cloze".
    note_type: String,
    /// Field name to value (HTML allowed).
    fields: BTreeMap<String, String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewNotes {
    notes: Vec<NewNote>,
    #[serde(default)]
    mode: Mode,
    /// Repeat a request with the same key and it is not applied twice.
    idempotency_key: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct NoteEdit {
    /// Fields to change, by name; others keep their value.
    #[serde(default)]
    fields: BTreeMap<String, String>,
    /// Replace the tags.
    tags: Option<Vec<String>>,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, ToSchema)]
pub struct MoveCards {
    cards: Vec<String>,
    /// Destination deck name.
    deck: String,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, ToSchema)]
pub struct SuspendCards {
    cards: Vec<String>,
    /// true to suspend, false to unsuspend.
    suspend: bool,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, ToSchema)]
pub struct UndoRequest {
    /// Change ids from /v1/history.
    change_ids: Vec<String>,
    #[serde(default)]
    mode: Mode,
}

#[derive(Deserialize, IntoParams)]
pub struct SearchQuery {
    /// Anki search syntax (see /v1/search/syntax). Empty matches everything.
    #[serde(default)]
    q: String,
    /// At most this many results (default 50, max 1000).
    limit: Option<usize>,
}

#[derive(Deserialize, IntoParams)]
pub struct LimitQuery {
    /// At most this many results (default 50, max 1000).
    limit: Option<usize>,
}

#[derive(Deserialize, IntoParams)]
pub struct DeckQuery {
    /// Deck name; includes its subdecks.
    deck: String,
}

#[derive(Deserialize, IntoParams)]
pub struct SummaryQuery {
    /// Deck name; includes its subdecks.
    deck: String,
    /// When the session began, RFC 3339.
    since: String,
}

#[derive(Deserialize, IntoParams)]
pub struct ExportQuery {
    /// "apkg" (an Anki package, the default) or "full" (Nexti's open format:
    /// a zip of JSON, a SQLite copy and the media).
    #[serde(default)]
    format: Option<String>,
    /// apkg only: this deck and its subdecks.
    deck: Option<String>,
    /// apkg only: false leaves out due dates and history (default true).
    scheduling: Option<bool>,
    /// apkg only: false leaves out media files (default true).
    media: Option<bool>,
}

#[derive(Serialize, ToSchema)]
pub struct Text {
    text: String,
}

#[derive(Serialize, ToSchema)]
pub struct ChangeOut {
    id: String,
    /// applied, proposed, rejected or undone.
    status: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProposalOut {
    id: String,
    from: String,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    created_at: OffsetDateTime,
    summary: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct HistoryOut {
    id: String,
    /// "you", "agent Claude (MCP)", "token abc".
    actor: String,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    at: OffsetDateTime,
    status: String,
    summary: String,
    undoable: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ButtonOut {
    /// 1 Again, 2 Hard, 3 Good, 4 Easy.
    rating: u8,
    /// The interval this rating gives, e.g. "10m" or "4d".
    interval: String,
}

#[derive(Serialize, ToSchema)]
pub struct ReviewCard {
    id: String,
    /// Front HTML.
    question: String,
    /// Back HTML.
    answer: String,
    css: String,
    buttons: Vec<ButtonOut>,
    new: u32,
    learning: u32,
    review: u32,
}

#[derive(Deserialize, ToSchema)]
pub struct AnswerIn {
    card: String,
    /// 1 Again, 2 Hard, 3 Good, 4 Easy. FSRS schedules the card.
    rating: u8,
    /// How long the answer took, in milliseconds.
    #[serde(default)]
    taken_ms: u32,
}

#[derive(Serialize, ToSchema)]
pub struct AnswerOut {
    card: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    due: Option<OffsetDateTime>,
    interval_days: u32,
}

#[derive(Serialize, ToSchema)]
pub struct TokenOut {
    id: String,
    name: String,
    scopes: Vec<String>,
    /// Deck names it is limited to; empty means all.
    decks: Vec<String>,
}

fn card_out(c: &Card) -> CardOut {
    let s = |v: serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    CardOut {
        id: c.id.0.to_string(),
        note: c.note.0.to_string(),
        deck: c.deck.0.to_string(),
        ordinal: c.ordinal,
        state: s(serde_json::to_value(c.state).unwrap_or_default()),
        queue: s(serde_json::to_value(c.queue).unwrap_or_default()),
        due: c.due,
        interval_days: c.interval_days,
        reps: c.reps,
        lapses: c.lapses,
        stability: c.memory.map(|m| m.stability),
        difficulty: c.memory.map(|m| m.difficulty),
    }
}

fn limit(n: Option<usize>) -> usize {
    n.unwrap_or(50).clamp(1, 1000)
}

/// Submit ops as the token, after checking it may make them.
fn submit(
    col: &mut Collection,
    token: &TokenInfo,
    ops: Vec<Op>,
    mode: Mode,
    idempotency_key: Option<String>,
) -> ApiResult<WriteOut> {
    col.check_token_ops(token, &ops)?;
    let change = ChangeSet {
        id: ChangeId::new(),
        actor: token.actor(),
        ops,
        idempotency_key,
    };
    let out = col.submit(change, mode.into(), now())?;
    Ok(Json(WriteOut {
        change_id: out.change_id.0.to_string(),
        status: out.status.into(),
        summary: out.summary,
    }))
}

fn card_ids(ids: &[String]) -> Result<Vec<CardId>, ApiError> {
    ids.iter().map(|s| parse_id(s).map(CardId)).collect()
}

// ---------- handlers ----------

#[utoipa::path(get, path = "/health", tag = "meta", responses((status = 200, body = Health)))]
async fn health() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[utoipa::path(get, path = "/v1/openapi.json", tag = "meta",
    responses((status = 200, description = "This API's OpenAPI 3.1 document")))]
async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

#[utoipa::path(get, path = "/v1/decks", tag = "decks", security(("token" = [])),
    responses((status = 200, body = Vec<DeckOut>), (status = 401, body = ErrorBody)))]
async fn list_decks(auth: Auth) -> ApiResult<Vec<DeckOut>> {
    auth.need(Scope::Read)?;
    let mut col = auth.col().lock().unwrap();
    Ok(Json(
        col.deck_list(now())?
            .into_iter()
            .filter(|d| auth.0.allows_deck_name(&d.name))
            .map(|d| DeckOut {
                id: d.id.0.to_string(),
                name: d.name,
                depth: d.depth,
                new: d.counts.new,
                learning: d.counts.learning,
                review: d.counts.review,
            })
            .collect(),
    ))
}

#[utoipa::path(post, path = "/v1/decks", tag = "decks", security(("token" = [])),
    request_body = NewDeck,
    responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
async fn create_deck(auth: Auth, Json(body): Json<NewDeck>) -> ApiResult<WriteOut> {
    auth.need(Scope::Add)?;
    let mut col = auth.col().lock().unwrap();
    let ops = col.create_deck_ops(&body.name)?;
    if ops.is_empty() {
        return Err(ApiError::invalid(format!(
            "deck {:?} already exists",
            body.name
        )));
    }
    submit(&mut col, &auth.0, ops, body.mode, None)
}

#[utoipa::path(get, path = "/v1/note-types", tag = "notes", security(("token" = [])),
    responses((status = 200, body = Vec<NoteTypeOut>)))]
async fn note_types(auth: Auth) -> ApiResult<Vec<NoteTypeOut>> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    Ok(Json(
        col.store()
            .note_types()?
            .into_iter()
            .map(|n| NoteTypeOut {
                id: n.id.0.to_string(),
                name: n.name,
                kind: match n.kind {
                    NoteTypeKind::Cloze => "cloze".into(),
                    _ => "standard".into(),
                },
                fields: n.fields.into_iter().map(|f| f.name).collect(),
            })
            .collect(),
    ))
}

#[utoipa::path(get, path = "/v1/note-types/{id}", tag = "notes", security(("token" = [])),
    params(("id" = String, Path, description = "Note type id or name")),
    responses((status = 200, body = NoteTypeDetail), (status = 422, body = ErrorBody)))]
async fn get_note_type(auth: Auth, Path(id): Path<String>) -> ApiResult<NoteTypeDetail> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let nt = col.note_type(&id)?;
    let usage = col.note_type_usage(nt.id)?;
    Ok(Json(NoteTypeDetail {
        id: nt.id.0.to_string(),
        name: nt.name,
        kind: match nt.kind {
            NoteTypeKind::Cloze => "cloze".into(),
            _ => "standard".into(),
        },
        fields: nt
            .fields
            .into_iter()
            .map(|f| FieldOut {
                name: f.name,
                description: f.description,
                sticky: f.sticky,
            })
            .collect(),
        templates: nt
            .templates
            .into_iter()
            .enumerate()
            .map(|(i, t)| TemplateOut {
                name: t.name,
                front: t.front,
                back: t.back,
                cards: usage.cards.get(i).copied().unwrap_or(0),
            })
            .collect(),
        css: nt.css,
        notes: usage.notes,
    }))
}

#[utoipa::path(patch, path = "/v1/note-types/{id}", tag = "notes", security(("token" = [])),
    params(("id" = String, Path, description = "Note type id or name")), request_body = NoteTypeChange,
    responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
async fn edit_note_type(
    auth: Auth,
    Path(id): Path<String>,
    Json(body): Json<NoteTypeChange>,
) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let mode = body.mode;
    let mut col = auth.col().lock().unwrap();
    let op = col.update_note_type_op(&id, &body.edit())?;
    submit(&mut col, &auth.0, vec![op], mode, None)
}

#[utoipa::path(post, path = "/v1/note-types/{id}/preview", tag = "notes", security(("token" = [])),
    params(("id" = String, Path, description = "Note type id or name"), PreviewQuery), request_body = NoteTypeChange,
    responses((status = 200, body = Vec<CardPreview>), (status = 422, body = ErrorBody)))]
async fn preview_note_type(
    auth: Auth,
    Path(id): Path<String>,
    Query(q): Query<PreviewQuery>,
    Json(body): Json<NoteTypeChange>,
) -> ApiResult<Vec<CardPreview>> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let sample = q.note.as_deref().map(parse_id).transpose()?.map(NoteId);
    if let Some(note) = sample {
        let view = col
            .note(note)
            .map_err(|_| ApiError::not_found("no such note"))?;
        if !view.decks.iter().all(|d| auth.0.allows_deck_name(d)) {
            return Err(ApiError::not_found("no such note"));
        }
    }
    let cards = col.preview_note_type_edit(&id, &body.edit(), sample)?;
    Ok(Json(
        cards
            .into_iter()
            .map(|c| CardPreview {
                question: c.question,
                answer: c.answer,
                css: c.css,
            })
            .collect(),
    ))
}

fn note_out(n: nexti_store::NoteView) -> NoteOut {
    NoteOut {
        id: n.id.0.to_string(),
        note_type: n.note_type,
        decks: n.decks,
        fields: n.fields,
        tags: n.tags,
        cards: n.cards,
    }
}

#[utoipa::path(get, path = "/v1/notes", tag = "notes", security(("token" = [])), params(SearchQuery),
    responses((status = 200, body = Vec<NoteOut>), (status = 422, body = ErrorBody)))]
async fn search_notes(auth: Auth, Query(q): Query<SearchQuery>) -> ApiResult<Vec<NoteOut>> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let n = limit(q.limit);
    // Deck-limited tokens: search more, then keep the notes they can see.
    let fetch = if auth.0.decks.is_empty() {
        n
    } else {
        usize::MAX
    };
    Ok(Json(
        col.search_notes(&q.q, fetch)?
            .into_iter()
            .filter(|v| v.decks.iter().all(|d| auth.0.allows_deck_name(d)))
            .take(n)
            .map(note_out)
            .collect(),
    ))
}

#[utoipa::path(get, path = "/v1/notes/{id}", tag = "notes", security(("token" = [])),
    params(("id" = String, Path, description = "Note id")),
    responses((status = 200, body = NoteOut), (status = 404, body = ErrorBody)))]
async fn get_note(auth: Auth, Path(id): Path<String>) -> ApiResult<NoteOut> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let note = col
        .note(NoteId(parse_id(&id)?))
        .map_err(|_| ApiError::not_found("no such note"))?;
    if !note.decks.iter().all(|d| auth.0.allows_deck_name(d)) {
        return Err(ApiError::not_found("no such note"));
    }
    Ok(Json(note_out(note)))
}

#[utoipa::path(post, path = "/v1/notes", tag = "notes", security(("token" = [])),
    request_body = NewNotes,
    responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
async fn add_notes(auth: Auth, Json(body): Json<NewNotes>) -> ApiResult<WriteOut> {
    auth.need(Scope::Add)?;
    if body.notes.is_empty() {
        return Err(ApiError::invalid("give at least one note"));
    }
    let mut col = auth.col().lock().unwrap();
    let ops = body
        .notes
        .iter()
        .map(|n| col.new_note_op(&n.deck, &n.note_type, &n.fields, n.tags.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    submit(&mut col, &auth.0, ops, body.mode, body.idempotency_key)
}

#[utoipa::path(patch, path = "/v1/notes/{id}", tag = "notes", security(("token" = [])),
    params(("id" = String, Path, description = "Note id")), request_body = NoteEdit,
    responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
async fn edit_note(
    auth: Auth,
    Path(id): Path<String>,
    Json(body): Json<NoteEdit>,
) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let mut col = auth.col().lock().unwrap();
    let ops = col.update_note_ops(NoteId(parse_id(&id)?), &body.fields, body.tags)?;
    submit(&mut col, &auth.0, ops, body.mode, None)
}

#[derive(Deserialize, ToSchema)]
pub struct ChangeTags {
    /// Note ids.
    notes: Vec<String>,
    /// Tags to add.
    #[serde(default)]
    add: Vec<String>,
    /// Tags to remove (case is ignored).
    #[serde(default)]
    remove: Vec<String>,
    #[serde(default)]
    mode: Mode,
}

#[utoipa::path(post, path = "/v1/notes/tags", tag = "notes", security(("token" = [])),
    request_body = ChangeTags, responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody)))]
async fn change_tags(auth: Auth, Json(body): Json<ChangeTags>) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let mut col = auth.col().lock().unwrap();
    let notes = body
        .notes
        .iter()
        .map(|n| parse_id(n).map(NoteId))
        .collect::<Result<Vec<_>, _>>()?;
    let ops = col.change_tags_ops(&notes, &body.add, &body.remove)?;
    if ops.is_empty() {
        return Err(ApiError::invalid(
            "nothing to change: those notes already have those tags",
        ));
    }
    submit(&mut col, &auth.0, ops, body.mode, None)
}

#[utoipa::path(get, path = "/v1/cards", tag = "cards", security(("token" = [])), params(SearchQuery),
    responses((status = 200, body = Vec<CardOut>), (status = 422, body = ErrorBody)))]
async fn search_cards(auth: Auth, Query(q): Query<SearchQuery>) -> ApiResult<Vec<CardOut>> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let mut out = Vec::new();
    for c in col.search_cards(&q.q, now())? {
        if out.len() == limit(q.limit) {
            break;
        }
        if col.token_sees_card(&auth.0, &c)? {
            out.push(card_out(&c));
        }
    }
    Ok(Json(out))
}

#[utoipa::path(post, path = "/v1/cards/move", tag = "cards", security(("token" = [])),
    request_body = MoveCards, responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody)))]
async fn move_cards(auth: Auth, Json(body): Json<MoveCards>) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let mut col = auth.col().lock().unwrap();
    let deck = col.deck_by_name(&body.deck)?;
    let ops = vec![Op::MoveCards {
        cards: card_ids(&body.cards)?,
        deck: deck.id,
    }];
    submit(&mut col, &auth.0, ops, body.mode, None)
}

#[utoipa::path(post, path = "/v1/cards/suspend", tag = "cards", security(("token" = [])),
    request_body = SuspendCards, responses((status = 200, body = WriteOut), (status = 403, body = ErrorBody)))]
async fn suspend_cards(auth: Auth, Json(body): Json<SuspendCards>) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let mut col = auth.col().lock().unwrap();
    let cards = card_ids(&body.cards)?;
    let op = if body.suspend {
        Op::Suspend { cards }
    } else {
        Op::Unsuspend { cards }
    };
    submit(&mut col, &auth.0, vec![op], body.mode, None)
}

#[utoipa::path(get, path = "/v1/cards/{id}/why", tag = "cards", security(("token" = [])),
    params(("id" = String, Path, description = "Card id")),
    responses((status = 200, body = Text, description = "Why the card is due when it is, in plain language")))]
async fn why_due(auth: Auth, Path(id): Path<String>) -> ApiResult<Text> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let id = CardId(parse_id(&id)?);
    let card = col
        .card(id)
        .map_err(|_| ApiError::not_found("no such card"))?;
    if !col.token_sees_card(&auth.0, &card)? {
        return Err(ApiError::not_found("no such card"));
    }
    Ok(Json(Text {
        text: col.why_due(id, now())?,
    }))
}

#[utoipa::path(get, path = "/v1/review/next", tag = "review", security(("token" = [])), params(DeckQuery),
    responses((status = 200, body = Option<ReviewCard>, description = "The next card to study, or null when the deck is done for today")))]
async fn review_next(auth: Auth, Query(q): Query<DeckQuery>) -> ApiResult<Option<ReviewCard>> {
    auth.need(Scope::Review)?;
    let mut col = auth.col().lock().unwrap();
    let deck = col.deck_by_name(&q.deck)?;
    if !auth.0.allows_deck_name(&deck.name) {
        return Err(ApiError::forbidden(
            "that deck is outside this token's decks",
        ));
    }
    Ok(Json(col.next_card(deck.id, now())?.map(|c| {
        ReviewCard {
            id: c.card.id.0.to_string(),
            question: c.rendered.question,
            answer: c.rendered.answer,
            css: c.rendered.css,
            buttons: c
                .intervals
                .iter()
                .map(|(r, i)| ButtonOut {
                    rating: *r as u8,
                    interval: i.clone(),
                })
                .collect(),
            new: c.counts.new,
            learning: c.counts.learning,
            review: c.counts.review,
        }
    })))
}

#[utoipa::path(post, path = "/v1/review/answer", tag = "review", security(("token" = [])),
    request_body = AnswerIn, responses((status = 200, body = AnswerOut), (status = 422, body = ErrorBody)))]
async fn review_answer(auth: Auth, Json(body): Json<AnswerIn>) -> ApiResult<AnswerOut> {
    auth.need(Scope::Review)?;
    let rating = Rating::from_number(body.rating)
        .ok_or_else(|| ApiError::invalid("rating must be 1 (Again) to 4 (Easy)"))?;
    let mut col = auth.col().lock().unwrap();
    let id = CardId(parse_id(&body.card)?);
    let card = col
        .card(id)
        .map_err(|_| ApiError::not_found("no such card"))?;
    if !col.token_sees_card(&auth.0, &card)? {
        return Err(ApiError::not_found("no such card"));
    }
    let out = col.answer(id, rating, now(), auth.0.actor(), body.taken_ms.min(60_000))?;
    Ok(Json(AnswerOut {
        card: body.card,
        due: out.card.due,
        interval_days: out.card.interval_days,
    }))
}

#[utoipa::path(get, path = "/v1/review/summary", tag = "review", security(("token" = [])), params(SummaryQuery),
    responses((status = 200, description = "What the session since `since` achieved: answers, stability gains, cards due tomorrow, study days this week", body = Object)))]
async fn review_summary(auth: Auth, Query(q): Query<SummaryQuery>) -> ApiResult<serde_json::Value> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let deck = col.deck_by_name(&q.deck)?;
    if !auth.0.allows_deck_name(&deck.name) {
        return Err(ApiError::forbidden(
            "that deck is outside this token's decks",
        ));
    }
    let since =
        time::OffsetDateTime::parse(&q.since, &time::format_description::well_known::Rfc3339)
            .map_err(|e| ApiError::invalid(format!("since must be an RFC 3339 time: {e}")))?;
    Ok(Json(
        serde_json::to_value(col.session_summary(deck.id, since, now())?)
            .map_err(ApiError::internal)?,
    ))
}

#[utoipa::path(get, path = "/v1/stats", tag = "meta", security(("token" = [])),
    responses((status = 200, description = "Retention, 30-day forecast and card counts", body = Object)))]
async fn stats(auth: Auth) -> ApiResult<serde_json::Value> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    Ok(Json(
        serde_json::to_value(col.stats(now())?).map_err(ApiError::internal)?,
    ))
}

#[utoipa::path(get, path = "/v1/search/syntax", tag = "meta",
    responses((status = 200, body = Text, description = "The search syntax /v1/notes and /v1/cards accept")))]
async fn search_syntax() -> Json<Text> {
    Json(Text {
        text: nexti_core::search::SYNTAX_HELP.into(),
    })
}

#[utoipa::path(get, path = "/v1/changes/{id}", tag = "changes", security(("token" = [])),
    params(("id" = String, Path, description = "Change id from a write")),
    responses((status = 200, body = ChangeOut), (status = 404, body = ErrorBody)))]
async fn get_change(auth: Auth, Path(id): Path<String>) -> ApiResult<ChangeOut> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let status = col
        .change_status(ChangeId(parse_id(&id)?))?
        .ok_or_else(|| ApiError::not_found("no such change"))?;
    Ok(Json(ChangeOut { id, status }))
}

#[utoipa::path(get, path = "/v1/proposals", tag = "changes", security(("token" = [])),
    responses((status = 200, body = Vec<ProposalOut>, description = "This token's changes waiting for review")))]
async fn proposals(auth: Auth) -> ApiResult<Vec<ProposalOut>> {
    auth.need(Scope::Read)?;
    let col = auth.col().lock().unwrap();
    let me = auth.0.actor();
    Ok(Json(
        col.proposals()?
            .into_iter()
            .filter(|p| p.change.actor == me)
            .map(|p| ProposalOut {
                id: p.change.id.0.to_string(),
                from: nexti_store::actor_label(&p.change.actor),
                created_at: p.created_at,
                summary: p.summary,
            })
            .collect(),
    ))
}

#[utoipa::path(get, path = "/v1/history", tag = "changes", security(("token" = [])), params(LimitQuery),
    responses((status = 200, body = Vec<HistoryOut>, description = "The change log, newest first")))]
async fn history(auth: Auth, Query(q): Query<LimitQuery>) -> ApiResult<Vec<HistoryOut>> {
    auth.need(Scope::Read)?;
    if !auth.0.decks.is_empty() {
        return Err(ApiError::forbidden(
            "a deck-limited token cannot read the whole history",
        ));
    }
    let col = auth.col().lock().unwrap();
    Ok(Json(
        col.history(limit(q.limit))?
            .into_iter()
            .map(|e| HistoryOut {
                id: e.id.0.to_string(),
                actor: e.actor,
                at: e.at,
                status: e.status,
                summary: e.summary,
                undoable: e.undoable,
            })
            .collect(),
    ))
}

#[utoipa::path(post, path = "/v1/undo", tag = "changes", security(("token" = [])),
    request_body = UndoRequest, responses((status = 200, body = WriteOut), (status = 422, body = ErrorBody)))]
async fn undo(auth: Auth, Json(body): Json<UndoRequest>) -> ApiResult<WriteOut> {
    auth.need(Scope::Edit)?;
    let ids = body
        .change_ids
        .iter()
        .map(|s| parse_id(s).map(ChangeId))
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return Err(ApiError::invalid("give at least one change id"));
    }
    let mut col = auth.col().lock().unwrap();
    let set = col.undo_change_set(&ids, auth.0.actor())?;
    submit(&mut col, &auth.0, set.ops, body.mode, None)
}

#[utoipa::path(get, path = "/v1/export", tag = "meta", security(("token" = [])), params(ExportQuery),
    responses((status = 200, description = "The package (application/zip)", content_type = "application/zip"),
        (status = 403, body = ErrorBody)))]
async fn export(auth: Auth, Query(q): Query<ExportQuery>) -> Result<Response, ApiError> {
    auth.need(Scope::Read)?;
    let full = match q.format.as_deref() {
        None | Some("apkg") => false,
        Some("full") => true,
        Some(other) => return Err(ApiError::invalid(format!("unknown format {other:?}"))),
    };
    let limited = !auth.0.decks.is_empty();
    let tmp = tempfile::tempdir().map_err(ApiError::internal)?;
    let out = tmp.path().join("export.zip");
    let col = auth.col().lock().unwrap();
    let name = if full {
        if limited || q.deck.is_some() {
            return Err(ApiError::forbidden(
                "the full export is the whole collection: it needs a token for all decks and no deck",
            ));
        }
        nexti_import::export_full(col.store(), col.media_dir(), &out)
            .map_err(ApiError::internal)?;
        "nexti-export.zip".to_owned()
    } else {
        let deck = match &q.deck {
            Some(d) => {
                let deck = col.deck_by_name(d)?;
                if !auth.0.allows_deck_name(&deck.name) {
                    return Err(ApiError::forbidden(
                        "that deck is outside this token's decks",
                    ));
                }
                Some(deck)
            }
            None if limited => {
                return Err(ApiError::forbidden("a deck-limited token must name a deck"));
            }
            None => None,
        };
        let opts = nexti_import::ExportOptions {
            deck: deck.as_ref().map(|d| d.id),
            scheduling: q.scheduling.unwrap_or(true),
            media: q.media.unwrap_or(true),
        };
        nexti_import::export_apkg(col.store(), col.media_dir(), &out, &opts)
            .map_err(ApiError::internal)?;
        let stem: String = deck
            .map(|d| d.name.replace("::", "-"))
            .unwrap_or_else(|| "collection".into())
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
            .collect();
        format!("{stem}.apkg")
    };
    drop(col);
    let bytes = std::fs::read(&out).map_err(ApiError::internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[utoipa::path(get, path = "/v1/token", tag = "meta", security(("token" = [])),
    responses((status = 200, body = TokenOut, description = "The token making this request")))]
async fn whoami(auth: Auth) -> Json<TokenOut> {
    Json(TokenOut {
        id: auth.0.id.clone(),
        name: auth.0.name.clone(),
        scopes: auth
            .0
            .scopes
            .iter()
            .filter_map(|s| serde_json::to_value(s).ok()?.as_str().map(str::to_owned))
            .collect(),
        decks: auth.0.decks.clone(),
    })
}

// ---------- router and spec ----------

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/v1/openapi.json", get(openapi))
        .route("/v1/token", get(whoami))
        .route("/v1/decks", get(list_decks).post(create_deck))
        .route("/v1/note-types", get(note_types))
        .route(
            "/v1/note-types/{id}",
            get(get_note_type).patch(edit_note_type),
        )
        .route("/v1/note-types/{id}/preview", post(preview_note_type))
        .route("/v1/notes", get(search_notes).post(add_notes))
        .route("/v1/notes/tags", post(change_tags))
        .route("/v1/notes/{id}", get(get_note).patch(edit_note))
        .route("/v1/cards", get(search_cards))
        .route("/v1/cards/move", post(move_cards))
        .route("/v1/cards/suspend", post(suspend_cards))
        .route("/v1/cards/{id}/why", get(why_due))
        .route("/v1/review/next", get(review_next))
        .route("/v1/review/answer", post(review_answer))
        .route("/v1/review/summary", get(review_summary))
        .route("/v1/stats", get(stats))
        .route("/v1/search/syntax", get(search_syntax))
        .route("/v1/changes/{id}", get(get_change))
        .route("/v1/proposals", get(proposals))
        .route("/v1/history", get(history))
        .route("/v1/undo", post(undo))
        .route("/v1/export", get(export))
        .fallback(|| async { ApiError::not_found("no such endpoint; see /v1/openapi.json") })
}

struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some(
                        "A token from `nexti token create`, with scopes read, add, edit and review",
                    ))
                    .build(),
            ),
        );
    }
}

/// The OpenAPI document, generated from the handlers above.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Nexti API",
        description = "Spaced repetition with FSRS. Writes made with a token are proposals the user reviews, unless they turn on Auto mode for that token."
    ),
    modifiers(&BearerAuth),
    paths(
        health, openapi, whoami, list_decks, create_deck, note_types, get_note_type, edit_note_type,
        preview_note_type, search_notes, get_note,
        add_notes, edit_note, change_tags, search_cards, move_cards, suspend_cards, why_due, review_next,
        review_answer, review_summary, stats, search_syntax, get_change, proposals, history, undo, export,
        crate::oauth::login, crate::sync::push, crate::sync::pull, crate::sync::get_media,
        crate::sync::put_media
    ),
    tags(
        (name = "decks"), (name = "notes"), (name = "cards"), (name = "review"),
        (name = "changes", description = "Proposals, history and undo"), (name = "meta"),
        (name = "sync", description = "For Nexti apps: push and pull rows, media files")
    )
)]
pub struct ApiDoc;
