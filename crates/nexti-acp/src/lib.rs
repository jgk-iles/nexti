//! Pair with the user's own agent over the Agent Client Protocol (M6).
//!
//! Nexti is the ACP *client*: it launches an agent (Claude through
//! `claude-agent-acp`, Gemini CLI, or any ACP agent) as a subprocess, opens a
//! session, and hands the agent Nexti's own MCP server (`nexti mcp`) so every
//! write the agent makes goes through the usual proposals (M6.2). The agent's
//! streamed replies, tool calls and permission requests come back as
//! [`Event`]s for the UI (M6.3, M6.4).
//!
//! Transport is newline-delimited JSON-RPC over the agent's stdio, on plain
//! threads so a GUI can poll a channel without an async runtime. Message
//! shapes come from `agent-client-protocol-schema`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use agent_client_protocol_schema::ProtocolVersion;
use agent_client_protocol_schema::v1 as acp;
use serde_json::{Value, json};

pub mod registry;

/// How to launch an agent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentSpec {
    /// Shown in the UI and recorded as the actor on its proposals.
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

impl AgentSpec {
    /// Claude, through the ACP adapter for the Claude Agent SDK. Uses the
    /// user's existing Claude Code sign-in (or `ANTHROPIC_API_KEY`).
    pub fn claude() -> Self {
        Self {
            name: "Claude".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "@agentclientprotocol/claude-agent-acp".into()],
            env: Vec::new(),
        }
    }

    /// Google's Gemini CLI in ACP mode.
    pub fn gemini() -> Self {
        Self {
            name: "Gemini".into(),
            command: "gemini".into(),
            args: vec!["--experimental-acp".into()],
            env: Vec::new(),
        }
    }

    /// Any agent from a command line, e.g. `"my-agent --acp"`. Words are
    /// split on whitespace; quote-free paths only.
    pub fn custom(name: impl Into<String>, command_line: &str) -> Option<Self> {
        let mut words = command_line.split_whitespace().map(str::to_owned);
        Some(Self {
            name: name.into(),
            command: words.next()?,
            args: words.collect(),
            env: Vec::new(),
        })
    }

    /// The agents offered by default, plus `$NEXTI_ACP_AGENT` if set.
    pub fn available() -> Vec<Self> {
        let mut out = vec![Self::claude(), Self::gemini()];
        if let Ok(cmd) = std::env::var("NEXTI_ACP_AGENT")
            && let Some(spec) = Self::custom("Custom agent", &cmd)
        {
            out.insert(0, spec);
        }
        out
    }
}

/// Nexti's MCP server as the agent should launch it.
#[derive(Debug, Clone)]
pub struct NextiTools {
    /// Absolute path of the `nexti` command.
    pub command: PathBuf,
    pub collection: PathBuf,
}

impl NextiTools {
    /// Find the `nexti` command: next to the running executable (a cargo
    /// build or an installed app bundle), else on `PATH`.
    pub fn locate(collection: PathBuf) -> Option<Self> {
        let exe = if cfg!(windows) { "nexti.exe" } else { "nexti" };
        let sibling = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(exe)))
            .filter(|p| p.is_file());
        let on_path = || {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join(exe))
                    .find(|p| p.is_file())
            })
        };
        Some(Self {
            command: sibling.or_else(on_path)?,
            collection,
        })
    }

    fn mcp_server(&self, agent: &str) -> acp::McpServer {
        acp::McpServer::Stdio(
            acp::McpServerStdio::new("nexti", self.command.clone()).args(vec![
                "--collection".into(),
                self.collection.display().to_string(),
                "mcp".into(),
                "--agent".into(),
                agent.into(),
                "--via".into(),
                "acp".into(),
            ]),
        )
    }
}

/// One choice on a permission request.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionChoice {
    pub option_id: String,
    pub label: String,
    /// "allow_once", "allow_always", "reject_once" or "reject_always".
    pub kind: String,
}

/// The agent asks before running a tool.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// Pass back to [`Pairing::answer_permission`].
    pub id: u64,
    pub title: String,
    /// What kind of action this is, for remembering "always" answers: the
    /// tool's kind (read, edit, execute, fetch…) when the agent says, else
    /// its title (an MCP tool's name, for example).
    pub key: String,
    pub choices: Vec<PermissionChoice>,
}

/// What happened in the session, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The agent started and the session is open.
    Ready {
        agent: String,
    },
    /// A piece of the agent's reply. Consecutive chunks join into one message.
    Text(String),
    /// A piece of the agent's visible reasoning.
    Thought(String),
    /// A tool call started or changed. `title` and `status` are the latest
    /// known values ("pending", "in_progress", "completed", "failed").
    Tool {
        id: String,
        title: String,
        status: String,
    },
    /// The agent's current plan, one line per step.
    Plan(Vec<String>),
    Permission(PermissionRequest),
    /// The agent finished its turn ("end_turn", "cancelled", ...).
    TurnEnded(String),
    /// Something went wrong; the text is for the user.
    Error(String),
    /// The agent process ended.
    Exited,
}

type Reply = Result<Value, Value>;

struct Shared {
    stdin: Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    /// Permission requests waiting for the user: our id -> JSON-RPC id.
    permissions: Mutex<HashMap<u64, Value>>,
    session: Mutex<Option<String>>,
    tools: Mutex<HashMap<String, (String, String)>>,
    events: Sender<Event>,
}

impl Shared {
    fn send(&self, msg: &Value) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().unwrap();
        writeln!(stdin, "{msg}")?;
        stdin.flush()
    }

    fn request(&self, method: &str, params: Value) -> Receiver<Reply> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.send(&msg)
            && let Some(tx) = self.pending.lock().unwrap().remove(&id)
        {
            let _ = tx.send(Err(
                json!({"message": format!("agent is not running: {e}")}),
            ));
        }
        rx
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }
}

/// A running pairing session. Dropping it stops the agent.
pub struct Pairing {
    shared: Arc<Shared>,
    child: Arc<Mutex<Child>>,
    preamble: Mutex<Option<String>>,
    pub agent: String,
}

impl Pairing {
    /// Launch `spec`, initialize, and open a session in `cwd` with Nexti's
    /// tools attached. Returns at once; [`Event::Ready`] or [`Event::Error`]
    /// follows on the channel.
    pub fn start(
        spec: &AgentSpec,
        cwd: &Path,
        tools: Option<&NextiTools>,
    ) -> std::io::Result<(Self, Receiver<Event>)> {
        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args)
            .envs(spec.env.iter().cloned())
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("could not start {} (`{}`): {e}", spec.name, spec.command),
            )
        })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (events, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::default(),
            permissions: Mutex::default(),
            session: Mutex::default(),
            tools: Mutex::default(),
            events,
        });

        // The last lines of stderr explain most startup failures.
        let stderr_tail = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let tail = stderr_tail.clone();
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let mut t = tail.lock().unwrap();
                    t.push(line);
                    if t.len() > 20 {
                        t.remove(0);
                    }
                }
            });
        }
        {
            let shared = shared.clone();
            let tail = stderr_tail.clone();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    // Agents sometimes log to stdout; skip anything that isn't JSON.
                    if let Ok(msg) = serde_json::from_str::<Value>(&line) {
                        handle_message(&shared, msg);
                    }
                }
                // Fail anything still waiting.
                for (_, tx) in shared.pending.lock().unwrap().drain() {
                    let _ = tx.send(Err(json!({"message": "the agent exited"})));
                }
                let tail = tail.lock().unwrap().join("\n");
                if !tail.trim().is_empty() {
                    shared.emit(Event::Error(format!("The agent stopped:\n{tail}")));
                }
                shared.emit(Event::Exited);
            });
        }

        // Handshake on its own thread so the caller isn't blocked.
        {
            let shared = shared.clone();
            let name = spec.name.clone();
            let cwd = cwd.to_owned();
            let mcp = tools.map(|t| t.mcp_server(&name));
            thread::spawn(move || {
                if let Err(e) = handshake(&shared, &name, &cwd, mcp) {
                    shared.emit(Event::Error(e));
                }
            });
        }

        let preamble = tools.map(|_| PREAMBLE.to_owned());
        Ok((
            Self {
                shared,
                child: Arc::new(Mutex::new(child)),
                preamble: Mutex::new(preamble),
                agent: spec.name.clone(),
            },
            rx,
        ))
    }

    /// Send the user's message. The reply streams back as events, ending
    /// with [`Event::TurnEnded`].
    pub fn prompt(&self, text: &str) {
        self.prompt_with_context(text, None);
    }

    /// Send the user's message with a note on where they are in the app
    /// (e.g. writing a note in the Add screen), as its own block before
    /// their words.
    pub fn prompt_with_context(&self, text: &str, context: Option<&str>) {
        let Some(session) = self.shared.session.lock().unwrap().clone() else {
            self.shared
                .emit(Event::Error("The agent isn't ready yet.".into()));
            return;
        };
        let mut blocks = Vec::new();
        if let Some(pre) = self.preamble.lock().unwrap().take() {
            blocks.push(acp::ContentBlock::Text(acp::TextContent::new(pre)));
        }
        if let Some(c) = context {
            blocks.push(acp::ContentBlock::Text(acp::TextContent::new(c)));
        }
        blocks.push(acp::ContentBlock::Text(acp::TextContent::new(text)));
        let req = acp::PromptRequest::new(acp::SessionId::new(session), blocks);
        let rx = self
            .shared
            .request("session/prompt", serde_json::to_value(req).unwrap());
        let shared = self.shared.clone();
        thread::spawn(move || match rx.recv() {
            Ok(Ok(v)) => {
                let reason = v
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn")
                    .to_owned();
                shared.emit(Event::TurnEnded(reason));
            }
            Ok(Err(e)) => {
                shared.emit(Event::Error(error_text(&e)));
                shared.emit(Event::TurnEnded("error".into()));
            }
            Err(_) => {}
        });
    }

    /// Ask the agent to stop the current turn.
    pub fn cancel(&self) {
        // Any open permission question is answered "cancelled".
        let open: Vec<u64> = self
            .shared
            .permissions
            .lock()
            .unwrap()
            .keys()
            .copied()
            .collect();
        for id in open {
            self.answer_permission(id, None);
        }
        if let Some(session) = self.shared.session.lock().unwrap().clone() {
            let _ = self.shared.send(&json!({
                "jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": session}
            }));
        }
    }

    /// Answer a permission request with one of its choices, or `None` to
    /// dismiss it.
    pub fn answer_permission(&self, id: u64, option_id: Option<&str>) {
        let Some(rpc_id) = self.shared.permissions.lock().unwrap().remove(&id) else {
            return;
        };
        let outcome = match option_id {
            Some(o) => acp::RequestPermissionOutcome::Selected(
                acp::SelectedPermissionOutcome::new(o.to_owned()),
            ),
            None => acp::RequestPermissionOutcome::Cancelled,
        };
        let result = serde_json::to_value(acp::RequestPermissionResponse::new(outcome)).unwrap();
        let _ = self
            .shared
            .send(&json!({"jsonrpc": "2.0", "id": rpc_id, "result": result}));
    }

    pub fn is_running(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Context sent ahead of the user's first message.
const PREAMBLE: &str = "You are pairing with the user inside Nexti, their spaced-repetition app \
(an Anki successor with FSRS scheduling). Help them write good flashcards: atomic, one fact per \
card, clear wording, cloze where it fits. Use the `nexti` MCP tools (list_decks, list_note_types, \
search_notes, preview_card, add_notes, create_deck, update_note) to work on their collection. add_notes creates a deck that does not exist yet, so put new topics in a sensibly named subdeck when the user asks. Anything you add \
or change becomes a proposal the user accepts or rejects in the panel beside this chat, so say \
briefly what you proposed. Check for duplicates with search_notes before adding.";

fn handshake(
    shared: &Shared,
    name: &str,
    cwd: &Path,
    mcp: Option<acp::McpServer>,
) -> Result<(), String> {
    let wait = |rx: Receiver<Reply>, what: &str| -> Result<Value, String> {
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(format!("{name} {what} failed: {}", error_text(&e))),
            Err(_) => Err(format!("{name} did not answer ({what})")),
        }
    };
    let init = acp::InitializeRequest::new(ProtocolVersion::V1)
        .client_info(acp::Implementation::new("nexti", env!("CARGO_PKG_VERSION")));
    let init = wait(
        shared.request("initialize", serde_json::to_value(init).unwrap()),
        "start-up",
    )?;
    let mut new = acp::NewSessionRequest::new(cwd.to_owned());
    if let Some(m) = mcp {
        new = new.mcp_servers(vec![m]);
    }
    let session = match wait(
        shared.request("session/new", serde_json::to_value(&new).unwrap()),
        "session",
    ) {
        Ok(v) => v,
        Err(e) if e.contains("uth") => {
            let methods = init
                .get("authMethods")
                .and_then(Value::as_array)
                .map(|m| {
                    m.iter()
                        .filter_map(|m| m.get("name").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            return Err(format!(
                "{e}\nSign in to {name} first (for Claude, run `claude` once in a terminal and log in). {methods}"
            ));
        }
        Err(e) => return Err(e),
    };
    let id = session
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or("the agent returned no session id")?;
    *shared.session.lock().unwrap() = Some(id.to_owned());
    shared.emit(Event::Ready {
        agent: name.to_owned(),
    });
    Ok(())
}

fn error_text(e: &Value) -> String {
    let msg = e.get("message").and_then(Value::as_str).unwrap_or("error");
    match e.get("data") {
        Some(Value::String(d)) => format!("{msg}: {d}"),
        Some(d) if !d.is_null() => format!("{msg}: {d}"),
        _ => msg.to_owned(),
    }
}

fn handle_message(shared: &Shared, msg: Value) {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id").cloned();
    match (method, id) {
        // A response to one of our requests.
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else { return };
            if let Some(tx) = shared.pending.lock().unwrap().remove(&id) {
                let reply = match msg.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = tx.send(reply);
            }
        }
        // A notification.
        (Some("session/update"), None) => {
            if let Some(params) = msg.get("params") {
                handle_update(shared, params);
            }
        }
        (Some(_), None) => {}
        // A request from the agent.
        (Some("session/request_permission"), Some(rpc_id)) => {
            let params = msg.get("params").cloned().unwrap_or_default();
            match serde_json::from_value::<acp::RequestPermissionRequest>(params) {
                Ok(req) => {
                    let our_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
                    shared.permissions.lock().unwrap().insert(our_id, rpc_id);
                    let known = shared
                        .tools
                        .lock()
                        .unwrap()
                        .get(&*req.tool_call.tool_call_id.0)
                        .map(|t| t.0.clone());
                    let title = req
                        .tool_call
                        .fields
                        .title
                        .clone()
                        .or(known)
                        .unwrap_or_else(|| "Use a tool".into());
                    let kind = req
                        .tool_call
                        .fields
                        .kind
                        .and_then(|k| serde_json::to_value(k).ok())
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .filter(|k| k != "other");
                    let key = kind.unwrap_or_else(|| title.clone());
                    let choices = req
                        .options
                        .iter()
                        .map(|o| PermissionChoice {
                            option_id: o.option_id.0.to_string(),
                            label: o.name.clone(),
                            kind: serde_json::to_value(o.kind)
                                .ok()
                                .and_then(|v| v.as_str().map(str::to_owned))
                                .unwrap_or_default(),
                        })
                        .collect();
                    shared.emit(Event::Permission(PermissionRequest {
                        id: our_id,
                        title,
                        key,
                        choices,
                    }));
                }
                Err(e) => {
                    let _ = shared.send(&json!({"jsonrpc": "2.0", "id": rpc_id,
                        "error": {"code": -32602, "message": format!("invalid params: {e}")}}));
                }
            }
        }
        // We advertise no file system or terminal access.
        (Some(m), Some(rpc_id)) => {
            let _ = shared.send(&json!({"jsonrpc": "2.0", "id": rpc_id,
                "error": {"code": -32601, "message": format!("Nexti does not support {m}")}}));
        }
        (None, None) => {}
    }
}

fn status_str(s: &acp::ToolCallStatus) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn handle_update(shared: &Shared, params: &Value) {
    let Ok(n) = serde_json::from_value::<acp::SessionNotification>(params.clone()) else {
        return; // an update kind this version doesn't know
    };
    let text = |c: &acp::ContentChunk| match &c.content {
        acp::ContentBlock::Text(t) => Some(t.text.clone()),
        _ => None,
    };
    match n.update {
        acp::SessionUpdate::AgentMessageChunk(c) => {
            if let Some(t) = text(&c) {
                shared.emit(Event::Text(t));
            }
        }
        acp::SessionUpdate::AgentThoughtChunk(c) => {
            if let Some(t) = text(&c) {
                shared.emit(Event::Thought(t));
            }
        }
        acp::SessionUpdate::ToolCall(t) => {
            let id = t.tool_call_id.0.to_string();
            let status = status_str(&t.status);
            shared
                .tools
                .lock()
                .unwrap()
                .insert(id.clone(), (t.title.clone(), status.clone()));
            shared.emit(Event::Tool {
                id,
                title: t.title,
                status,
            });
        }
        acp::SessionUpdate::ToolCallUpdate(u) => {
            let id = u.tool_call_id.0.to_string();
            let mut tools = shared.tools.lock().unwrap();
            let entry = tools
                .entry(id.clone())
                .or_insert_with(|| ("Tool".into(), "pending".into()));
            if let Some(t) = u.fields.title {
                entry.0 = t;
            }
            if let Some(s) = u.fields.status {
                entry.1 = status_str(&s);
            }
            let (title, status) = entry.clone();
            drop(tools);
            shared.emit(Event::Tool { id, title, status });
        }
        acp::SessionUpdate::Plan(p) => {
            shared.emit(Event::Plan(
                p.entries.into_iter().map(|e| e.content).collect(),
            ));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_agent_command_lines() {
        let s = AgentSpec::custom("Mine", "  my-agent --acp  -v ").unwrap();
        assert_eq!(s.command, "my-agent");
        assert_eq!(s.args, ["--acp", "-v"]);
        assert!(AgentSpec::custom("Empty", "   ").is_none());
    }

    #[test]
    fn missing_agent_is_a_clear_error() {
        let spec = AgentSpec::custom("Ghost", "definitely-not-an-installed-agent").unwrap();
        let err = Pairing::start(&spec, Path::new("."), None).err().unwrap();
        assert!(err.to_string().contains("could not start Ghost"), "{err}");
    }
}
