//! Nexti server. The REST API and the MCP endpoint are peers over the same
//! core operations; our own clients use only this public API.

use axum::{Json, Router, routing::get};
use serde::Serialize;

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
}

async fn health() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

fn app() -> Router {
    Router::new().route("/health", get(health))
    // M3: /v1/... REST routes with an OpenAPI spec
    // M4: /mcp remote MCP endpoint (Streamable HTTP + OAuth)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let addr = std::env::var("NEXTI_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("nexti-server listening on {addr}");
    axum::serve(listener, app()).await?;
    Ok(())
}
