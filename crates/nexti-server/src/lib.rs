//! Nexti server. The REST API and the MCP endpoint are peers over the same
//! core operations; our own clients use only this public API.
//!
//! `/v1` and `/mcp` need a bearer token. Each token has scopes (read, add,
//! edit, review) and may be limited to some decks. Its writes are made as
//! that token, so they arrive as proposals unless the user turns on Auto
//! mode for it. Tokens come from `nexti token create`, `/v1/auth/login`, or
//! OAuth (how remote MCP clients sign in). The OpenAPI spec is at
//! `/v1/openapi.json`.

pub mod accounts;
mod api;
mod auth;
mod oauth;
mod sync;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use nexti_store::Collection;

pub use accounts::Accounts;
pub use api::ApiDoc;
pub use auth::RateLimit;

/// Shared state: accounts and their collections, the rate limiter and
/// OAuth's short-lived state.
#[derive(Clone)]
pub struct AppState {
    pub(crate) accounts: Arc<Accounts>,
    pub(crate) limit: Arc<RateLimit>,
    pub(crate) oauth: Arc<oauth::OAuth>,
}

impl AppState {
    pub fn new(accounts: Accounts, limit: RateLimit) -> Self {
        Self {
            accounts: Arc::new(accounts),
            limit: Arc::new(limit),
            oauth: Arc::new(oauth::OAuth::default()),
        }
    }

    /// A single-user server for one collection file, without sign-in.
    pub fn open(path: &Path, limit: RateLimit) -> anyhow::Result<Self> {
        Ok(Self::new(
            Accounts::single(Collection::open(path)?, None),
            limit,
        ))
    }
}

/// The whole HTTP app: `/v1` REST, `/mcp` (remote MCP over Streamable
/// HTTP) and the OAuth endpoints remote MCP clients use to sign in.
pub fn app(state: AppState) -> Router {
    let mut hosts: Vec<String> = ["localhost", "127.0.0.1", "[::1]"]
        .into_iter()
        .map(String::from)
        .collect();
    // Public deployments name their host(s), e.g. "nexti.example.com".
    if let Ok(public) = std::env::var("NEXTI_PUBLIC_HOST") {
        hosts.extend(public.split(',').map(|h| h.trim().to_owned()));
    }
    // NEXTI_PUBLIC_URL=https://nexti.example.com implies that host.
    if let Ok(url) = std::env::var("NEXTI_PUBLIC_URL")
        && let Some(rest) = url.split("://").nth(1)
    {
        let host = rest.split('/').next().unwrap_or_default();
        let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
        if !host.is_empty() {
            hosts.push(host.to_owned());
        }
    }
    let accounts = state.accounts.clone();
    let resolve: nexti_mcp::Resolver =
        Arc::new(move |secret: &str| accounts.resolve(secret).map_err(|e| e.to_string()));
    let mcp = nexti_mcp::http::service(nexti_mcp::NextiMcp::remote_with(resolve), hosts);
    let mcp = Router::new()
        .nest_service("/mcp", mcp)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::require_token,
        ));
    api::router()
        .merge(oauth::router())
        .merge(sync::router())
        .with_state(state)
        .merge(mcp)
}
