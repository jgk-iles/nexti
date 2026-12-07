use std::path::PathBuf;

use nexti_server::{ApiDoc, AppState, RateLimit, app};
use utoipa::OpenApi;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    if std::env::args().nth(1).as_deref() == Some("--openapi") {
        println!("{}", ApiDoc::openapi().to_pretty_json()?);
        return Ok(());
    }
    let collection = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("NEXTI_COLLECTION"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("usage: nexti-server <collection> (or set NEXTI_COLLECTION)")
        })?;
    let per_minute = std::env::var("NEXTI_RATE_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let state = AppState::open(&collection, RateLimit::per_minute(per_minute))?;
    let addr = std::env::var("NEXTI_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        "nexti-server listening on {addr} for {}",
        collection.display()
    );
    axum::serve(listener, app(state)).await?;
    Ok(())
}
