//! `/v1/sync`: push rows, pull the change feed, move media files.
//!
//! Sync needs a full-access token (every scope, every deck), such as the
//! one the desktop app gets when it signs in. Sync calls are not counted
//! against the rate limit, since a first upload can take many requests.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Query};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nexti_store::{PullPage, PushOutcome, Scope, SyncRow, safe_media_name};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::AppState;
use crate::api::{ApiError, ErrorBody};
use crate::auth::Auth;

/// Most rows a pull returns at once.
pub const MAX_PULL: usize = 5000;

pub struct SyncAuth(Auth);

impl FromRequestParts<AppState> for SyncAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let auth = Auth::resolve(parts, state)?;
        let full = [Scope::Read, Scope::Add, Scope::Edit, Scope::Review]
            .into_iter()
            .all(|s| auth.0.has(s));
        if !full || !auth.0.decks.is_empty() {
            return Err(ApiError::forbidden(
                "sync needs a token with every scope and no deck limit (sign in from the app)",
            ));
        }
        Ok(Self(auth))
    }
}

/// Rows the client changed since its last push.
#[derive(Deserialize, Serialize, ToSchema)]
pub struct PushBody {
    /// `{table, id, at_ms, row, base?}`; `row` is null for a deletion.
    #[schema(value_type = Vec<Object>)]
    pub rows: Vec<SyncRow>,
}

#[derive(Serialize, ToSchema)]
pub struct PushResult {
    /// Rows written (or merged, for notes).
    pub applied: usize,
    /// Rows the server kept its own, newer version of.
    pub kept_server: usize,
    /// Media files the server has a record of but not the file: upload them.
    pub missing_media: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PullResult {
    /// Rows changed after `cursor`, oldest first; `row` is null for a deletion.
    #[schema(value_type = Vec<Object>)]
    pub rows: Vec<SyncRow>,
    /// Pass this as `cursor` next time.
    pub cursor: i64,
    /// More rows are waiting: pull again.
    pub more: bool,
}

#[derive(Deserialize, IntoParams)]
pub struct PullQuery {
    /// The `cursor` from the last pull (0 the first time).
    #[serde(default)]
    pub cursor: i64,
    /// Rows per page (at most 5000).
    pub limit: Option<usize>,
}

#[utoipa::path(post, path = "/v1/sync/push", tag = "sync", security(("token" = [])),
    request_body = PushBody,
    responses((status = 200, body = PushResult), (status = 403, body = ErrorBody)))]
pub async fn push(
    auth: SyncAuth,
    Json(body): Json<PushBody>,
) -> Result<Json<PushResult>, ApiError> {
    let shared = auth.0.col().clone();
    let PushOutcome {
        applied,
        kept_server,
        missing_media,
    } = tokio::task::spawn_blocking(move || shared.lock().unwrap().sync_push(body.rows))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(PushResult {
        applied,
        kept_server,
        missing_media,
    }))
}

#[utoipa::path(get, path = "/v1/sync/pull", tag = "sync", security(("token" = [])), params(PullQuery),
    responses((status = 200, body = PullResult), (status = 403, body = ErrorBody)))]
pub async fn pull(
    auth: SyncAuth,
    Query(q): Query<PullQuery>,
) -> Result<Json<PullResult>, ApiError> {
    let limit = q.limit.unwrap_or(MAX_PULL).clamp(1, MAX_PULL);
    let shared = auth.0.col().clone();
    let PullPage { rows, cursor, more } =
        tokio::task::spawn_blocking(move || shared.lock().unwrap().sync_pull(q.cursor, limit))
            .await
            .map_err(ApiError::internal)??;
    Ok(Json(PullResult { rows, cursor, more }))
}

#[utoipa::path(get, path = "/v1/sync/media/{name}", tag = "sync", security(("token" = [])),
    params(("name" = String, Path, description = "Media file name")),
    responses((status = 200, description = "The file", content_type = "application/octet-stream"),
        (status = 404, body = ErrorBody)))]
pub async fn get_media(auth: SyncAuth, Path(name): Path<String>) -> Result<Response, ApiError> {
    if !safe_media_name(&name) {
        return Err(ApiError::invalid("bad media name"));
    }
    let path = auth.0.col().lock().unwrap().media_dir().join(&name);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(([("content-type", "application/octet-stream")], bytes).into_response()),
        Err(_) => Err(ApiError::not_found("no such media file")),
    }
}

#[utoipa::path(put, path = "/v1/sync/media/{name}", tag = "sync", security(("token" = [])),
    params(("name" = String, Path, description = "Media file name, as in a synced media row")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 204, description = "Stored"), (status = 400, body = ErrorBody)))]
pub async fn put_media(
    auth: SyncAuth,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    auth.0
        .col()
        .lock()
        .unwrap()
        .put_synced_media(&name, &body)
        .map_err(|e| ApiError::invalid(e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/sync/push", post(push))
        .route("/v1/sync/pull", get(pull))
        .route("/v1/sync/media/{name}", get(get_media).put(put_media))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
}
