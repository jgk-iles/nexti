//! Nexti server. The REST API and the MCP endpoint are peers over the same
//! core operations; our own clients use only this public API.
//!
//! `/v1` needs a bearer token (`nexti token create`). Each token has scopes
//! (read, add, edit, review) and may be limited to some decks. Its writes
//! are made as that token, so they arrive as proposals unless the user
//! turns on Auto mode for it. The OpenAPI spec is at `/v1/openapi.json`.

mod api;
mod auth;

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use nexti_store::Collection;

pub use api::ApiDoc;
pub use auth::RateLimit;

/// Shared state: the collection and the rate limiter.
#[derive(Clone)]
pub struct AppState {
    pub(crate) col: Arc<Mutex<Collection>>,
    pub(crate) limit: Arc<RateLimit>,
}

impl AppState {
    pub fn new(col: Collection, limit: RateLimit) -> Self {
        Self {
            col: Arc::new(Mutex::new(col)),
            limit: Arc::new(limit),
        }
    }

    pub fn open(path: &Path, limit: RateLimit) -> anyhow::Result<Self> {
        Ok(Self::new(Collection::open(path)?, limit))
    }
}

/// The whole HTTP app.
pub fn app(state: AppState) -> Router {
    api::router().with_state(state)
}
