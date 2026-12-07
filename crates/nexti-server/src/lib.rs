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

/// The whole HTTP app: `/v1` REST and `/mcp` (remote MCP, Streamable
/// HTTP). Both need an API token.
pub fn app(state: AppState) -> Router {
    let mut hosts: Vec<String> = ["localhost", "127.0.0.1", "[::1]"]
        .into_iter()
        .map(String::from)
        .collect();
    // Public deployments name their host(s), e.g. "nexti.example.com".
    if let Ok(public) = std::env::var("NEXTI_PUBLIC_HOST") {
        hosts.extend(public.split(',').map(|h| h.trim().to_owned()));
    }
    let mcp = nexti_mcp::http::service(nexti_mcp::NextiMcp::remote(state.col.clone()), hosts);
    let mcp = Router::new()
        .nest_service("/mcp", mcp)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::require_token,
        ));
    api::router().with_state(state).merge(mcp)
}
