//! Pair with an agent from the terminal, without the desktop app: useful for
//! trying a real agent against a collection, and for agents testing Nexti.
//!
//! ```text
//! cargo build -p nexti-cli
//! cargo run -p nexti-acp --example pair -- <collection> "make 5 cards about X" ["follow-up" ...]
//! ```
//!
//! Uses `$NEXTI_ACP_AGENT` if set, else Claude. Each argument after the
//! collection is sent as one prompt, after the previous turn ends. Every
//! permission request is answered with its first "allow" choice.

use std::path::PathBuf;

use nexti_acp::{AgentSpec, Event, NextiTools, Pairing};

fn main() {
    let mut args = std::env::args().skip(1);
    let collection = PathBuf::from(args.next().expect("usage: pair <collection> <prompt>..."));
    let prompts: Vec<String> = args.collect();
    let spec = AgentSpec::available().remove(0);
    let tools = NextiTools::locate(std::fs::canonicalize(&collection).unwrap())
        .expect("build nexti-cli first so `nexti` sits next to this example or on PATH");
    let cwd = std::env::temp_dir().join("nexti-pair");
    std::fs::create_dir_all(&cwd).unwrap();
    let (session, rx) = Pairing::start(&spec, &cwd, Some(&tools)).unwrap();
    let mut prompts = prompts.into_iter();
    let mut in_text = false;
    for event in rx {
        if !matches!(event, Event::Text(_)) && in_text {
            println!();
            in_text = false;
        }
        match event {
            Event::Ready { agent } => {
                eprintln!("[{agent} ready]");
                match prompts.next() {
                    Some(p) => {
                        eprintln!("> {p}");
                        session.prompt(&p);
                    }
                    None => break,
                }
            }
            Event::Text(t) => {
                print!("{t}");
                in_text = true;
            }
            Event::Thought(_) => {}
            Event::Tool { title, status, .. } => eprintln!("[tool] {status}: {title}"),
            Event::Plan(steps) => eprintln!("[plan] {}", steps.join(" | ")),
            Event::Permission(req) => {
                let choice = req.choices.iter().find(|c| c.kind.starts_with("allow"));
                eprintln!(
                    "[permission] {} -> {}",
                    req.title,
                    choice.map_or("dismiss", |c| c.label.as_str())
                );
                session.answer_permission(req.id, choice.map(|c| c.option_id.as_str()));
            }
            Event::TurnEnded(reason) => {
                eprintln!("[turn ended: {reason}]");
                match prompts.next() {
                    Some(p) => {
                        eprintln!("> {p}");
                        session.prompt(&p);
                    }
                    None => break,
                }
            }
            Event::Error(e) => eprintln!("[error] {e}"),
            Event::Exited => break,
        }
    }
}
