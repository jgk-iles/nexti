//! `nexti`: the command line. It works on the same local collection the
//! desktop app uses, through the same core, store and import crates.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, Store, media_dir_for};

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
