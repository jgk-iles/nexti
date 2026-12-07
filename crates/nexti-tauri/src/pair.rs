//! Pairing with the user's own agent over ACP (from `nexti-acp`). The agent's
//! events are folded into a transcript here and pushed to the UI as a
//! `pair` event; agent replies are rendered from markdown.

use std::sync::mpsc::Receiver;

use nexti_acp::{Event, NextiTools, Pairing, PermissionRequest};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::AppState;
use crate::markdown;

enum Entry {
    User(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: String,
    },
    Plan(Vec<String>),
    Notice(String),
}

#[derive(Default)]
pub struct PairState {
    session: Option<Pairing>,
    agent: String,
    entries: Vec<Entry>,
    ready: bool,
    busy: bool,
    permission: Option<PermissionRequest>,
    /// Bumped per session, so a stale event thread stops touching state.
    generation: u64,
}

impl PairState {
    fn push_text(&mut self, text: &str, thought: bool) {
        match self.entries.last_mut() {
            Some(Entry::Agent(t)) if !thought => t.push_str(text),
            Some(Entry::Thought(t)) if thought => t.push_str(text),
            _ if thought => self.entries.push(Entry::Thought(text.to_owned())),
            _ => self.entries.push(Entry::Agent(text.to_owned())),
        }
    }

    fn apply(&mut self, e: Event) {
        match e {
            Event::Ready { agent } => {
                self.ready = true;
                self.entries.push(Entry::Notice(format!(
                    "{agent} is ready. Ask for cards on any topic; what it adds waits for your review in Proposals."
                )));
            }
            Event::Text(t) => self.push_text(&t, false),
            Event::Thought(t) => self.push_text(&t, true),
            Event::Tool { id, title, status } => {
                let existing = self.entries.iter_mut().rev().find_map(|en| match en {
                    Entry::Tool {
                        id: i,
                        title,
                        status,
                    } if *i == id => Some((title, status)),
                    _ => None,
                });
                match existing {
                    Some((t, s)) => {
                        *t = title;
                        *s = status;
                    }
                    None => self.entries.push(Entry::Tool { id, title, status }),
                }
            }
            Event::Plan(steps) => self.entries.push(Entry::Plan(steps)),
            Event::Permission(req) => {
                // Answered "always" before: answer the same way again.
                match (crate::agents::auto_answer(&self.agent, &req), &self.session) {
                    (Some((option, allow)), Some(s)) => {
                        s.answer_permission(req.id, Some(&option));
                        self.entries.push(Entry::Notice(format!(
                            "{} {} (you chose always; change it under Agents)",
                            if allow { "Allowed" } else { "Refused" },
                            req.title
                        )));
                    }
                    _ => self.permission = Some(req),
                }
            }
            Event::TurnEnded(reason) => {
                self.busy = false;
                self.permission = None;
                if reason == "cancelled" {
                    self.entries.push(Entry::Notice("Stopped.".into()));
                }
            }
            Event::Error(e) => {
                self.entries.push(Entry::Notice(e));
                self.busy = false;
            }
            Event::Exited => {
                self.session = None;
                self.busy = false;
                self.ready = false;
                self.permission = None;
                self.entries
                    .push(Entry::Notice(format!("{} has stopped.", self.agent)));
            }
        }
    }

    fn view(&self) -> PairView {
        PairView {
            active: self.session.is_some(),
            agent: self.agent.clone(),
            ready: self.ready,
            busy: self.busy,
            permission: self.permission.as_ref().map(|p| PermissionView {
                title: p.title.clone(),
                choices: p
                    .choices
                    .iter()
                    .map(|c| ChoiceView {
                        id: c.option_id.clone(),
                        label: c.label.clone(),
                        kind: c.kind.clone(),
                    })
                    .collect(),
            }),
            entries: fold_tools(self.entries.iter().map(|e| match e {
                Entry::User(t) => EntryView::User { text: t.clone() },
                Entry::Agent(t) => EntryView::Agent {
                    html: markdown::to_html(t),
                },
                Entry::Thought(t) => EntryView::Thought { text: t.clone() },
                Entry::Tool { title, status, .. } => EntryView::Tool {
                    title: title.clone(),
                    status: status.clone(),
                    repeats: 1,
                },
                Entry::Plan(steps) => EntryView::Plan {
                    steps: steps.clone(),
                },
                Entry::Notice(t) => EntryView::Notice { text: t.clone() },
            })),
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ChoiceView {
    id: String,
    label: String,
    kind: String,
}

#[derive(Serialize, Clone)]
pub struct PermissionView {
    title: String,
    choices: Vec<ChoiceView>,
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryView {
    User {
        text: String,
    },
    Agent {
        html: String,
    },
    Thought {
        text: String,
    },
    Tool {
        title: String,
        status: String,
        /// Finished calls of the same tool folded into this line.
        repeats: usize,
    },
    Plan {
        steps: Vec<String>,
    },
    Notice {
        text: String,
    },
}

/// Fold finished calls of the same tool that sit next to each other into one
/// line, so five searches in a row read as "search ×5".
fn fold_tools(entries: impl Iterator<Item = EntryView>) -> Vec<EntryView> {
    let mut out: Vec<EntryView> = Vec::new();
    for e in entries {
        if let (
            Some(EntryView::Tool {
                title: t0,
                status: s0,
                repeats,
            }),
            EntryView::Tool {
                title: t1,
                status: s1,
                ..
            },
        ) = (out.last_mut(), &e)
            && t0 == t1
            && s0 == "completed"
            && s1 == "completed"
        {
            *repeats += 1;
            continue;
        }
        out.push(e);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(title: &str, status: &str) -> EntryView {
        EntryView::Tool {
            title: title.into(),
            status: status.into(),
            repeats: 1,
        }
    }

    #[test]
    fn folds_repeated_finished_tools() {
        let out = fold_tools(
            vec![
                tool("search", "completed"),
                tool("search", "completed"),
                tool("search", "in_progress"),
                tool("add", "completed"),
                tool("add", "completed"),
            ]
            .into_iter(),
        );
        let got: Vec<_> = out
            .iter()
            .map(|e| match e {
                EntryView::Tool {
                    title,
                    status,
                    repeats,
                } => format!("{title} {status} {repeats}"),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            got,
            [
                "search completed 2",
                "search in_progress 1",
                "add completed 2"
            ]
        );
    }
}

#[derive(Serialize, Clone)]
pub struct PairView {
    active: bool,
    agent: String,
    ready: bool,
    busy: bool,
    permission: Option<PermissionView>,
    entries: Vec<EntryView>,
}

fn emit(app: &AppHandle, pair: &PairState) {
    let _ = app.emit("pair", pair.view());
}

#[derive(Serialize)]
pub struct AgentChoice {
    name: String,
    detail: String,
}

#[tauri::command]
pub fn pair_agents() -> Vec<AgentChoice> {
    crate::agents::all()
        .into_iter()
        .map(|s| AgentChoice {
            detail: format!("{} {}", s.command, s.args.join(" ")),
            name: s.name,
        })
        .collect()
}

#[tauri::command]
pub fn pair_state(state: State<AppState>) -> PairView {
    state.pair.lock().unwrap().view()
}

#[tauri::command]
pub fn pair_start(app: AppHandle, state: State<AppState>, index: usize) -> Result<(), String> {
    let spec = crate::agents::all()
        .into_iter()
        .nth(index)
        .ok_or("no such agent")?;
    let collection = state.inner.lock().unwrap().path.clone();
    let tools = NextiTools::locate(collection.clone());
    // A folder of its own, so a coding agent doesn't wander the user's files.
    let cwd = collection
        .parent()
        .map(|d| d.join("pairing"))
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&cwd);

    let mut pair = state.pair.lock().unwrap();
    pair.entries.clear();
    pair.session = None;
    pair.generation += 1;
    if tools.is_none() {
        pair.entries.push(Entry::Notice(
            "The `nexti` command wasn't found, so the agent can talk but not add cards. \
             Install it with `cargo install --path crates/nexti-cli`."
                .into(),
        ));
    }
    match Pairing::start(&spec, &cwd, tools.as_ref()) {
        Ok((session, rx)) => {
            pair.entries
                .push(Entry::Notice(format!("Starting {}…", spec.name)));
            pair.agent = spec.name;
            pair.session = Some(session);
            pair.ready = false;
            pair.busy = false;
            pair.permission = None;
            forward(app.clone(), rx, pair.generation);
        }
        Err(e) => pair.entries.push(Entry::Notice(e.to_string())),
    }
    emit(&app, &pair);
    Ok(())
}

/// Fold the agent's events into the transcript as they arrive.
fn forward(app: AppHandle, rx: Receiver<Event>, generation: u64) {
    std::thread::spawn(move || {
        while let Ok(e) = rx.recv() {
            let state = app.state::<AppState>();
            let mut pair = state.pair.lock().unwrap();
            if pair.generation != generation {
                return;
            }
            let exited = matches!(e, Event::Exited);
            pair.apply(e);
            emit(&app, &pair);
            if exited {
                return;
            }
        }
    });
}

#[tauri::command]
pub fn pair_send(app: AppHandle, state: State<AppState>, text: String, context: Option<String>) {
    let mut pair = state.pair.lock().unwrap();
    let text = text.trim().to_owned();
    if text.is_empty() || pair.busy || !pair.ready {
        return;
    }
    if let Some(s) = &pair.session {
        // Where the user is (e.g. writing a note in the Add screen) goes to
        // the agent with the message, but not into the transcript.
        s.prompt_with_context(&text, context.as_deref().filter(|c| !c.is_empty()));
        pair.entries.push(Entry::User(text));
        pair.busy = true;
        emit(&app, &pair);
    }
}

#[tauri::command]
pub fn pair_cancel(state: State<AppState>) {
    if let Some(s) = &state.pair.lock().unwrap().session {
        s.cancel();
    }
}

#[tauri::command]
pub fn pair_answer(app: AppHandle, state: State<AppState>, option: Option<String>) {
    let mut pair = state.pair.lock().unwrap();
    if let Some(req) = pair.permission.take()
        && let Some(s) = &pair.session
    {
        if let Some(o) = option.as_deref() {
            crate::agents::remember(&pair.agent, &req, o);
        }
        s.answer_permission(req.id, option.as_deref());
    }
    emit(&app, &pair);
}

#[tauri::command]
pub fn pair_stop(app: AppHandle, state: State<AppState>) {
    let mut pair = state.pair.lock().unwrap();
    let agent = pair.agent.clone();
    pair.session = None;
    pair.generation += 1;
    pair.permission = None;
    pair.busy = false;
    pair.ready = false;
    pair.entries
        .push(Entry::Notice(format!("Stopped {agent}.")));
    emit(&app, &pair);
}
