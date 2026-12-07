//! `nexti`: the command line. It works on the same local collection the
//! desktop app uses, through the same core, store and import crates.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, Store, media_dir_for};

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
    /// Export to an Anki package (.apkg), or with --full to Nexti's open
    /// format (a zip of JSON, a SQLite copy and the media).
    Export {
        /// The file to write.
        out: PathBuf,
        /// Only this deck and its subdecks.
        #[arg(long)]
        deck: Option<String>,
        /// Leave out due dates and review history (every card new), for
        /// sharing a deck.
        #[arg(long)]
        no_scheduling: bool,
        /// Leave out media files.
        #[arg(long)]
        no_media: bool,
        /// Nexti's full export instead of an .apkg.
        #[arg(long)]
        full: bool,
    },
    /// List decks with what is due today (new, learning, review).
    Decks,
    /// Train FSRS on your review history for a preset (default: the default
    /// preset) and show how much better it predicts your memory.
    Optimize {
        /// Preset name.
        #[arg(long)]
        preset: Option<String>,
        /// Save the new parameters.
        #[arg(long)]
        save: bool,
    },
    /// Set the desired retention (0.70 to 0.99) of a preset.
    Retention {
        value: f32,
        #[arg(long)]
        preset: Option<String>,
    },
    /// Retention, workload forecast and card counts.
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Explain in plain language why a card is due when it is.
    Why { card_id: String },
    /// The change log: what changed, who changed it, and whether it can be
    /// undone.
    History {
        /// How many changes to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Undo changes by id (from `nexti history`), or the last N with --last.
    Undo {
        /// Change ids.
        ids: Vec<String>,
        /// Undo the newest N changes that can be undone.
        #[arg(long)]
        last: Option<usize>,
    },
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
        /// Serve over Streamable HTTP on this loopback address (e.g.
        /// 127.0.0.1:7879; endpoint /mcp) instead of stdin/stdout.
        #[arg(long)]
        http: Option<std::net::SocketAddr>,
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
    /// API tokens for the REST API (nexti-server) and remote agents.
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Sync with a Nexti server. With no action, syncs now.
    Sync {
        #[command(subcommand)]
        action: Option<SyncAction>,
    },
}

#[derive(Subcommand)]
enum SyncAction {
    /// Sign in to a server and connect this collection to it; the next
    /// sync uploads it. The password comes from NEXTI_PASSWORD or stdin.
    Connect {
        /// The server's address, e.g. https://nexti.example.com
        server: String,
        /// Your user name (leave out on a single-user server).
        #[arg(long, default_value = "")]
        user: String,
        /// A name for this device's token.
        #[arg(long, default_value = "nexti command line")]
        device: String,
    },
    /// Where this collection syncs and when it last did.
    Status,
    /// Stop syncing (nothing is deleted).
    Disconnect,
}

#[derive(Subcommand)]
enum TokenAction {
    /// Create a token and print its secret (shown once).
    Create {
        /// A name to recognise it by.
        name: String,
        /// What it may do: read, add, edit, review (comma-separated).
        #[arg(long, value_delimiter = ',', default_value = "read")]
        scopes: Vec<String>,
        /// Limit it to these decks and their subdecks (comma-separated).
        #[arg(long, value_delimiter = ',')]
        decks: Vec<String>,
        /// Apply its writes at once instead of as proposals.
        #[arg(long)]
        auto: bool,
    },
    /// List tokens.
    List,
    /// Revoke a token by id.
    Revoke { id: String },
    /// Turn Auto mode on or off for a token.
    Auto { id: String, on: String },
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
        Command::Export {
            out,
            deck,
            no_scheduling,
            no_media,
            full,
        } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let summary = if full {
                anyhow::ensure!(
                    deck.is_none(),
                    "--full exports everything; leave out --deck"
                );
                nexti_import::export_full(col.store(), col.media_dir(), &out)?
            } else {
                let deck = deck
                    .map(|d| col.deck_by_name(&d).map(|d| d.id))
                    .transpose()?;
                let opts = nexti_import::ExportOptions {
                    deck,
                    scheduling: !no_scheduling,
                    media: !no_media,
                };
                nexti_import::export_apkg(col.store(), col.media_dir(), &out, &opts)?
            };
            println!(
                "Wrote {}: {} notes, {} cards, {} reviews, {} media files.",
                out.display(),
                summary.notes,
                summary.cards,
                summary.reviews,
                summary.media
            );
            if !summary.missing_media.is_empty() {
                eprintln!(
                    "Missing from the media folder (left out): {}",
                    summary.missing_media.join(", ")
                );
            }
        }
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
        Command::Optimize { preset, save } => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let id = preset_id(&col, preset.as_deref())?;
            let out = col.optimize_preset(id, save, nexti_core::Actor::User)?;
            println!("Preset: {}", out.preset);
            println!("Trained on {} reviews", out.items);
            println!(
                "Log loss {:.4} -> {:.4}, RMSE {:.2}% -> {:.2}%",
                out.log_loss_before,
                out.log_loss_after,
                out.rmse_before * 100.0,
                out.rmse_after * 100.0
            );
            println!(
                "{}",
                if out.saved {
                    "Saved."
                } else {
                    "Not saved (run again with --save)."
                }
            );
        }
        Command::Retention { value, preset } => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let id = preset_id(&col, preset.as_deref())?;
            col.set_desired_retention(id, value, nexti_core::Actor::User)?;
            println!("Desired retention set to {:.0}%.", value * 100.0);
        }
        Command::Stats { json } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let st = col.stats(time::OffsetDateTime::now_utc())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "Cards: {} new, {} learning, {} review, {} suspended",
                    st.cards_new, st.cards_learning, st.cards_review, st.cards_suspended
                );
                match st.retention_30d {
                    Some(r) => println!(
                        "Retention (last 30 days): {:.1}% over {} reviews",
                        r * 100.0,
                        st.reviews_30d
                    ),
                    None => println!("Retention: no reviews in the last 30 days"),
                }
                for (name, r) in &st.targets {
                    println!("Target for {name}: {:.0}%", r * 100.0);
                }
                println!(
                    "Today: {} reviews in {:.1} minutes",
                    st.reviews_today, st.minutes_today
                );
                let week: Vec<String> = st.forecast.iter().take(7).map(u32::to_string).collect();
                println!("Due next 7 days: {}", week.join(" "));
                println!("Due next 30 days: {}", st.forecast.iter().sum::<u32>());
            }
        }
        Command::Why { card_id } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let id = nexti_core::CardId(uuid::Uuid::parse_str(&card_id).context("not a card id")?);
            println!("{}", col.why_due(id, time::OffsetDateTime::now_utc())?);
        }
        Command::Sync { action } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let col = std::sync::Mutex::new(col);
            match action {
                Some(SyncAction::Connect {
                    server,
                    user,
                    device,
                }) => {
                    let password = match std::env::var("NEXTI_PASSWORD") {
                        Ok(p) => p,
                        Err(_) => {
                            eprint!("Password: ");
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line)?;
                            line.trim_end_matches(['\r', '\n']).to_owned()
                        }
                    };
                    nexti_sync::connect(&col, &server, &user, &password, &device)?;
                    println!("Connected to {server}. Syncing…");
                    let r = nexti_sync::sync(&col)?;
                    print_sync(&r);
                }
                Some(SyncAction::Status) => {
                    // Bind first: a guard in the match scrutinee would stay
                    // locked through the arms and deadlock below.
                    let target = col.lock().unwrap().sync_target()?;
                    match target {
                        None => println!("Not connected. Use `nexti sync connect <server>`."),
                        Some(t) => {
                            let pending = col.lock().unwrap().sync_pending()?.len();
                            println!("Server: {}", t.server);
                            match t.last_sync_ms.and_then(|ms| {
                                time::OffsetDateTime::from_unix_timestamp_nanos(
                                    ms as i128 * 1_000_000,
                                )
                                .ok()
                            }) {
                                Some(at) => println!(
                                    "Last sync: {}",
                                    at.format(&time::format_description::well_known::Rfc3339)?
                                ),
                                None => println!("Last sync: never"),
                            }
                            println!("Changes waiting to go up: {pending}");
                        }
                    }
                }
                Some(SyncAction::Disconnect) => {
                    col.lock().unwrap().sync_disconnect()?;
                    println!("Disconnected. The collection stays as it is.");
                }
                None => {
                    let r = nexti_sync::sync(&col)?;
                    print_sync(&r);
                }
            }
        }
        Command::Token { action } => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            match action {
                TokenAction::Create {
                    name,
                    scopes,
                    decks,
                    auto,
                } => {
                    let scopes = scopes
                        .iter()
                        .map(|s| {
                            nexti_store::Scope::parse(s).with_context(|| {
                                format!("unknown scope {s:?}; use read, add, edit or review")
                            })
                        })
                        .collect::<Result<_>>()?;
                    for d in &decks {
                        col.deck_by_name(d)?;
                    }
                    let (info, secret) = col.create_token(&name, scopes, decks)?;
                    if auto {
                        col.set_auto_mode(&info.actor(), true)?;
                    }
                    println!("{secret}");
                    eprintln!(
                        "Token {} created. Keep the secret above safe: it is not shown again.",
                        info.id
                    );
                }
                TokenAction::List => {
                    let tokens = col.tokens()?;
                    if tokens.is_empty() {
                        println!(
                            "No tokens. Create one with `nexti token create NAME --scopes read,add`."
                        );
                    }
                    for t in tokens {
                        let scopes: Vec<_> = t
                            .scopes
                            .iter()
                            .map(|s| format!("{s:?}").to_lowercase())
                            .collect();
                        let decks = if t.decks.is_empty() {
                            "all decks".to_owned()
                        } else {
                            t.decks.join(", ")
                        };
                        let auto = if col.auto_mode(&t.actor())? {
                            ", auto"
                        } else {
                            ""
                        };
                        println!(
                            "{}  {:<20} {} · {decks}{auto}",
                            t.id,
                            t.name,
                            scopes.join(",")
                        );
                    }
                }
                TokenAction::Revoke { id } => {
                    anyhow::ensure!(col.revoke_token(&id)?, "no token {id}");
                    println!("Revoked {id}.");
                }
                TokenAction::Auto { id, on } => {
                    let on = matches!(on.as_str(), "on" | "true" | "yes");
                    let actor = nexti_core::Actor::Token { token_id: id };
                    col.set_auto_mode(&actor, on)?;
                    println!("Auto mode {}.", if on { "on" } else { "off" });
                }
            }
        }
        Command::History { limit, json } => {
            let col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let entries = col.history(limit)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else if entries.is_empty() {
                println!("No changes yet.");
            }
            if !json {
                for e in entries {
                    let at = e.at;
                    println!(
                        "{}  {:04}-{:02}-{:02} {:02}:{:02}Z  {:<8} {:<20} {}{}",
                        e.id.0,
                        at.year(),
                        u8::from(at.month()),
                        at.day(),
                        at.hour(),
                        at.minute(),
                        e.status,
                        e.actor,
                        e.summary,
                        if e.undoable { "" } else { "  (can't undo)" }
                    );
                }
            }
        }
        Command::Undo { ids, last } => {
            let mut col = Collection::open(&collection)
                .with_context(|| format!("opening collection {}", collection.display()))?;
            let mut ids = ids
                .iter()
                .map(|s| {
                    uuid::Uuid::parse_str(s)
                        .map(nexti_core::ChangeId)
                        .context("not a change id")
                })
                .collect::<Result<Vec<_>>>()?;
            if let Some(n) = last {
                ids.extend(col.last_undoable(n)?);
            }
            anyhow::ensure!(!ids.is_empty(), "give change ids or --last N");
            let set = col.undo_change_set(&ids, nexti_core::Actor::User)?;
            let out = col.submit(
                set,
                nexti_core::ops::WriteMode::Apply,
                time::OffsetDateTime::now_utc(),
            )?;
            for line in out.summary {
                println!("{line}");
            }
        }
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
        Command::Mcp { agent, via, http } => {
            let via = match via.as_str() {
                "acp" => nexti_core::AgentChannel::Acp,
                "mcp" => nexti_core::AgentChannel::Mcp,
                other => anyhow::bail!("--via must be mcp or acp, not {other:?}"),
            };
            match http {
                Some(addr) => nexti_mcp::http::serve_local(collection, agent, via, addr)?,
                None => nexti_mcp::serve_stdio(collection, agent, via)?,
            }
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
                        nexti_mcp::actor_name(&p.change.actor)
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

/// A preset by name; `None` means the default preset.
fn preset_id(col: &Collection, name: Option<&str>) -> Result<Option<nexti_core::DeckConfigId>> {
    let Some(name) = name else { return Ok(None) };
    let configs = col.store().deck_configs()?;
    configs
        .iter()
        .find(|c| c.name == name)
        .map(|c| Some(c.id))
        .ok_or_else(|| {
            let names: Vec<_> = configs.iter().map(|c| c.name.as_str()).collect();
            anyhow::anyhow!("no preset named {name:?}; presets: {names:?}")
        })
}

fn default_collection() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("NEXTI_COLLECTION") {
        return Ok(path.into());
    }
    let dirs = directories::ProjectDirs::from("", "", "nexti")
        .context("could not find a home folder; pass --collection")?;
    Ok(dirs.data_dir().join("collection.nexti"))
}

fn print_sync(r: &nexti_sync::SyncReport) {
    println!(
        "Synced: {} sent, {} received, {} files up, {} files down.",
        r.pushed, r.pulled, r.media_up, r.media_down
    );
    if r.kept_server > 0 {
        println!(
            "{} of your changes were older than the server's and were kept in history only.",
            r.kept_server
        );
    }
}
