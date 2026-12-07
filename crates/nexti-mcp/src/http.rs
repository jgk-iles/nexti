//! MCP over Streamable HTTP: a tower service to mount in an axum router
//! (the server's remote endpoint, or `nexti mcp --http` on localhost).

use std::sync::Arc;

use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::NextiMcp;

/// A Streamable HTTP service handing each session a clone of `server`.
/// `allowed_hosts` guards against DNS rebinding: loopback names for local
/// use, the public host name for a server.
pub fn service(
    server: NextiMcp,
    allowed_hosts: Vec<String>,
) -> StreamableHttpService<NextiMcp, LocalSessionManager> {
    let mut config = StreamableHttpServerConfig::default();
    config.allowed_hosts = allowed_hosts;
    StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    )
}

/// Serve the user's own collection over Streamable HTTP on a loopback
/// address (no auth: like the stdio server, it is for this computer only).
/// The MCP endpoint is `http://<addr>/mcp`.
pub fn serve_local(
    collection: std::path::PathBuf,
    agent_name: Option<String>,
    via: nexti_core::AgentChannel,
    addr: std::net::SocketAddr,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        addr.ip().is_loopback(),
        "the local MCP server has no authentication, so it only listens on loopback (127.0.0.1 or ::1); use nexti-server with a token for remote access"
    );
    let server = NextiMcp::new(collection, agent_name, via);
    let hosts = vec![
        "localhost".into(),
        "127.0.0.1".into(),
        "[::1]".into(),
        format!("localhost:{}", addr.port()),
        format!("127.0.0.1:{}", addr.port()),
        format!("[::1]:{}", addr.port()),
    ];
    let app = axum::Router::new().nest_service("/mcp", service(server, hosts));
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            eprintln!("Nexti MCP server on http://{}/mcp", listener.local_addr()?);
            axum::serve(listener, app).await?;
            Ok(())
        })
}
