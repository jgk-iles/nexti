use std::io::BufRead;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use nexti_server::{Accounts, ApiDoc, AppState, RateLimit, app};
use nexti_store::Collection;
use utoipa::OpenApi;

/// Nexti server: REST API, remote MCP and sign-in.
///
/// One user: `nexti-server <collection>` (set NEXTI_PASSWORD to allow
/// signing in from apps and remote agents). Several users: `nexti-server
/// --data <dir>` and add users with `nexti-server user add <name> --data
/// <dir>`.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// A collection file, for a single-user server.
    collection: Option<PathBuf>,
    /// A data folder, for a server with accounts (one collection per user).
    #[arg(long, env = "NEXTI_DATA_DIR")]
    data: Option<PathBuf>,
    /// Address to listen on.
    #[arg(long, env = "NEXTI_ADDR", default_value = "127.0.0.1:7878")]
    addr: String,
    /// Requests a minute per token.
    #[arg(long, env = "NEXTI_RATE_LIMIT", default_value_t = 300)]
    rate_limit: u32,
    /// Print the OpenAPI document and exit.
    #[arg(long)]
    openapi: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Manage users of a server with accounts (needs --data).
    User {
        #[command(subcommand)]
        action: UserAction,
    },
}

#[derive(Subcommand)]
enum UserAction {
    /// Add a user. The password comes from NEXTI_PASSWORD, else the first
    /// line of standard input.
    Add { name: String },
    /// List users.
    List,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();
    if cli.openapi {
        println!("{}", ApiDoc::openapi().to_pretty_json()?);
        return Ok(());
    }
    let accounts = match (&cli.data, &cli.collection) {
        (Some(dir), None) => Accounts::multi(dir)?,
        (None, Some(path)) => Accounts::single(
            Collection::open(path)?,
            std::env::var("NEXTI_PASSWORD").ok(),
        ),
        (None, None) => match std::env::var_os("NEXTI_COLLECTION") {
            Some(path) => Accounts::single(
                Collection::open(&PathBuf::from(path))?,
                std::env::var("NEXTI_PASSWORD").ok(),
            ),
            None => anyhow::bail!(
                "give a collection file (one user) or --data <dir> (accounts); see --help"
            ),
        },
        (Some(_), Some(_)) => anyhow::bail!("give either a collection file or --data, not both"),
    };
    if let Some(Command::User { action }) = cli.command {
        match action {
            UserAction::Add { name } => {
                let password = match std::env::var("NEXTI_PASSWORD") {
                    Ok(p) => p,
                    Err(_) => {
                        eprintln!("Password for {name}:");
                        let mut line = String::new();
                        std::io::stdin().lock().read_line(&mut line)?;
                        line.trim_end_matches(['\r', '\n']).to_owned()
                    }
                };
                accounts.add_user(&name, &password)?;
                println!("Added {name}.");
            }
            UserAction::List => {
                for u in accounts.users()? {
                    println!("{}  {}", u.id, u.name);
                }
            }
        }
        return Ok(());
    }
    let state = AppState::new(accounts, RateLimit::per_minute(cli.rate_limit));
    let listener = tokio::net::TcpListener::bind(&cli.addr).await?;
    tracing::info!("nexti-server listening on {}", cli.addr);
    eprintln!(
        "Nexti server on http://{}  (REST /v1, MCP /mcp)",
        listener.local_addr()?
    );
    axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// Ctrl-C, or SIGTERM from `docker stop` / systemd.
async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    eprintln!("Shutting down.");
}
