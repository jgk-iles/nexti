//! `nexti`: the command line. It works on the same local collection the
//! desktop app uses, through the same core, store and import crates.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, Store, media_dir_for};

mod mcp;
mod test_agent;

#[derive(Parser)]
#[command(
    name = "nexti",
    version,
    about = "Nexti spaced repetition, from the command line"
)]
struct Cli {
    /// Collection file. Defaults to $NEXTI_COLLECTION, else the platform data
    /// folder (e.g. ~/.local/share/nexti/collection.nexti).
    #[arg(long, global = true, value_name = "PATH")]
    collection: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import an Anki .apkg or .colpkg, with a fidelity report of anything
    /// skipped or changed.
    Import {
        /// The package to import.
        file: PathBuf,
        /// Show the report without changing the collection.
        #[arg(long)]
        dry_run: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List decks with what is due today (new, learning, review).
    Decks,
    /// Find notes with Anki search syntax, e.g. `nexti search "deck:French is:due"`.
    Search {
        query: String,
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// Show cards instead of notes.
        #[arg(long)]
        cards: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Run a local MCP server on stdin/stdout, for Claude and other agents.
    /// Their changes arrive as proposals you accept.
    Mcp {
        /// Name to record on the agent's proposals (default: the name the
        /// MCP client reports).
        #[arg(long)]
        agent: Option<String>,
        /// How the agent is connected: mcp (default) or acp (pairing in
        /// the app, which launches this server for its agent).
        #[arg(long, default_value = "mcp")]
        via: String,
    },
    /// Show or change how typed answers are marked.
    Typing {
        /// forgiving (default: ignores case and punctuation, accepts small
        /// typos and alternatives) or exact (Anki's comparison).
        #[arg(long)]
        mode: Option<String>,
        /// lenient (accent slips accepted with a note), strict (accent
        /// slips are wrong) or ignore.
        #[arg(long)]
        accents: Option<String>,
    },
    /// A scripted ACP agent for testing the pairing panel.
    #[command(hide = true)]
    AcpTestAgent,
    /// List changes agents proposed, or accept/reject them.
    Proposals {
        #[command(subcommand)]
        action: Option<ProposalAction>,
    },
}

#[derive(Subcommand)]
enum ProposalAction {
    /// Apply a proposal (or `all`).
    Accept {
        id: String,
        /// Only these items (numbers from `nexti proposals`, e.g. 1,3);
        /// the rest keep waiting.
        #[arg(long, value_delimiter = ',')]
        items: Vec<usize>,
    },
    /// Discard a proposal (or `all`).
    Reject {
        id: String,
        /// Only these items (numbers from `nexti proposals`); the rest keep
        /// waiting.
        #[arg(long, value_delimiter = ',')]
        items: Vec<usize>,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    if matches!(cli.command, Command::AcpTestAgent) {
        test_agent::run();
        return Ok(());
    }
    let collection = match cli.collection {
        Some(path) => path,
        None => default_collection()?,
    };
    match cli.command {
        Command::Import {
            file,
            dry_run,
            json,
        } => {
            if let Some(dir) = collection.parent()
                && !dir.as_os_str().is_empty()
            {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            let mut store = Store::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let report = import_package(
                &file,
                &mut store,
                &media_dir_for(&collection),
                ImportOptions { dry_run },
            )
            .with_context(|| format!("importing {}", file.display()))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{report}");
                if !dry_run {
                    println!("\nCollection: {}", collection.display());
                }
            }
        }
        Command::Typing { mode, accents } => {
            use nexti_core::typing::{AccentRule, TypingMode};
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let mut opts = col.typing_options()?;
            if let Some(m) = mode {
                opts.mode = match m.as_str() {
                    "forgiving" => TypingMode::Forgiving,
                    "exact" => TypingMode::Exact,
                    _ => anyhow::bail!("--mode must be forgiving or exact"),
                };
            }
            if let Some(a) = accents {
                opts.accents = match a.as_str() {
                    "lenient" => AccentRule::Lenient,
                    "strict" => AccentRule::Strict,
                    "ignore" => AccentRule::Ignore,
                    _ => anyhow::bail!("--accents must be lenient, strict or ignore"),
                };
            }
            col.set_typing_options(opts)?;
            println!(
                "Typed answers: mode {}, accents {}",
                serde_json::to_string(&opts.mode)?.trim_matches('"'),
                serde_json::to_string(&opts.accents)?.trim_matches('"')
            );
        }
        Command::Decks => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let decks = col.deck_list(time::OffsetDateTime::now_utc())?;
            if decks.is_empty() {
                println!("No decks yet. Import one with: nexti import <file.apkg>");
            }
            println!("{:<40} {:>5} {:>5} {:>5}", "deck", "new", "learn", "due");
            for d in decks {
                let name = d.name.rsplit("::").next().unwrap_or(&d.name);
                let label = format!("{}{name}", "  ".repeat(d.depth));
                let c = d.counts;
                println!("{label:<40} {:>5} {:>5} {:>5}", c.new, c.learning, c.review);
            }
        }
        Command::AcpTestAgent => unreachable!(),
        Command::Search {
            query,
            json,
            cards,
            limit,
        } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            if cards {
                let found = col.search_cards(&query, time::OffsetDateTime::now_utc())?;
                let total = found.len();
                let found: Vec<_> = found.into_iter().take(limit).collect();
                if json {
                    println!("{}", serde_json::to_string_pretty(&found)?);
                } else {
                    for c in &found {
                        println!("{}  {:?}  due {:?}", c.id, c.state, c.due.map(|d| d.date()));
                    }
                    println!("{total} card(s)");
                }
            } else {
                let found = col.search_notes(&query, limit)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&found)?);
                } else {
                    for n in &found {
                        let first = n
                            .fields
                            .values()
                            .find(|v| !v.trim().is_empty())
                            .cloned()
                            .unwrap_or_default();
                        let first = nexti_core::render::strip_html(&first);
                        let first: String = first.chars().take(70).collect();
                        println!("{}  [{}]  {first}", n.id, n.note_type);
                    }
                    println!("{} note(s)", found.len());
                }
            }
        }
        Command::Mcp { agent, via } => {
            let via = match via.as_str() {
                "acp" => nexti_core::AgentChannel::Acp,
                "mcp" => nexti_core::AgentChannel::Mcp,
                other => anyhow::bail!("--via must be mcp or acp, not {other:?}"),
            };
            mcp::serve(collection, agent, via)?
        }
        Command::Proposals { action } => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let pending = col.proposals()?;
            let Some(action) = action else {
                if pending.is_empty() {
                    println!("No proposals waiting.");
                }
                for p in pending {
                    println!(
                        "{}  from {}",
                        p.change.id.0,
                        mcp::actor_name(&p.change.actor)
                    );
                    for item in &p.items {
                        println!("  {:>3}. {}", item.index + 1, item.summary);
                        if item.kind == "add_note" || item.kind == "update_note" {
                            for f in item
                                .fields
                                .iter()
                                .filter(|f| !f.value.is_empty() || f.old.is_some())
                            {
                                match &f.old {
                                    Some(old) => {
                                        println!("         {}: {old} → {}", f.name, f.value)
                                    }
                                    None => println!("         {}: {}", f.name, f.value),
                                }
                            }
                        }
                    }
                }
                return Ok(());
            };
            let (id, accept, items) = match &action {
                ProposalAction::Accept { id, items } => (id, true, items),
                ProposalAction::Reject { id, items } => (id, false, items),
            };
            if !items.is_empty() {
                anyhow::ensure!(id != "all", "--items needs one proposal id, not all");
                let uuid = uuid::Uuid::parse_str(id).context("not a proposal id")?;
                let id = nexti_core::ChangeId(uuid);
                // Shown numbered from 1.
                let indices: Vec<usize> = items.iter().map(|n| n.saturating_sub(1)).collect();
                anyhow::ensure!(!items.contains(&0), "items are numbered from 1");
                if accept {
                    col.accept_items(id, &indices, time::OffsetDateTime::now_utc())?;
                } else {
                    col.reject_items(id, &indices)?;
                }
                let verb = if accept { "Accepted" } else { "Rejected" };
                println!(
                    "{verb} {} item(s); the rest are still waiting.",
                    items.len()
                );
                return Ok(());
            }
            let ids: Vec<_> = if id == "all" {
                pending.iter().map(|p| p.change.id).collect()
            } else {
                let uuid = uuid::Uuid::parse_str(id).context("not a proposal id")?;
                vec![nexti_core::ChangeId(uuid)]
            };
            let now = time::OffsetDateTime::now_utc();
            for id in &ids {
                if accept {
                    col.accept(*id, now)?;
                } else {
                    col.reject(*id)?;
                }
            }
            let verb = if accept { "Accepted" } else { "Rejected" };
            println!("{verb} {} proposal(s).", ids.len());
        }
    }
    Ok(())
}

fn default_collection() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("NEXTI_COLLECTION") {
        return Ok(path.into());
    }
    let dirs = directories::ProjectDirs::from("", "", "nexti")
        .context("could not find a home folder; pass --collection")?;
    Ok(dirs.data_dir().join("collection.nexti"))
}
