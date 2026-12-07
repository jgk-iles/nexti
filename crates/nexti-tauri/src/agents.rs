//! Which ACP agents the user can pair with: the built-in choices, agents
//! added from the ACP Registry, and custom command lines. Added agents are
//! kept per computer (they are programs installed here), in the app's
//! config folder, not in the collection.

use std::path::PathBuf;

use nexti_acp::AgentSpec;
use nexti_acp::registry::{self, Listing};
use serde::Serialize;

type CmdResult<T> = Result<T, String>;

fn dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "nexti").map(|d| d.config_dir().to_owned())
}

fn saved_path() -> Option<PathBuf> {
    dir().map(|d| d.join("agents.json"))
}

fn saved() -> Vec<AgentSpec> {
    saved_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(agents: &[AgentSpec]) -> CmdResult<()> {
    let path = saved_path().ok_or("no config folder on this computer")?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(agents).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// Every agent offered on the pairing screen: added ones first, then the
/// built-in choices (without duplicates by name).
pub fn all() -> Vec<AgentSpec> {
    let mut out = saved();
    for a in AgentSpec::available() {
        if !out.iter().any(|s| s.name == a.name) {
            out.push(a);
        }
    }
    out
}

#[derive(Serialize)]
pub struct RegistryView {
    agents: Vec<Listing>,
    /// Names of agents already added.
    added: Vec<String>,
}

/// The ACP Registry (cached for a day).
#[tauri::command(async)]
pub fn agents_registry() -> CmdResult<RegistryView> {
    let cache = dir()
        .ok_or("no config folder on this computer")?
        .join("acp-registry.json");
    let mut agents: Vec<Listing> = registry::load(&cache)?
        .agents
        .iter()
        .map(|e| e.listing())
        .collect();
    agents.sort_by_key(|a| a.name.to_lowercase());
    Ok(RegistryView {
        agents,
        added: all().into_iter().map(|a| a.name).collect(),
    })
}

/// Agents the user added (built-in ones are not listed).
#[tauri::command]
pub fn agents_saved() -> Vec<AgentSpec> {
    saved()
}

#[tauri::command]
pub fn agent_add(spec: AgentSpec) -> CmdResult<()> {
    let mut agents = saved();
    agents.retain(|a| a.name != spec.name);
    agents.push(spec);
    save(&agents)
}

/// A custom agent from a command line, e.g. `my-agent --acp`.
#[tauri::command]
pub fn agent_add_custom(name: String, command: String) -> CmdResult<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err("give the agent a name".into());
    }
    let spec = AgentSpec::custom(name, &command).ok_or("type the command that starts the agent")?;
    agent_add(spec)
}

#[tauri::command]
pub fn agent_remove(name: String) -> CmdResult<()> {
    let mut agents = saved();
    agents.retain(|a| a.name != name);
    save(&agents)
}

// ---------- remembered permission answers ----------

/// agent name -> action key -> "allow" or "reject"
type Remembered = std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

fn permissions_path() -> Option<PathBuf> {
    dir().map(|d| d.join("permissions.json"))
}

fn remembered() -> Remembered {
    permissions_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_remembered(r: &Remembered) {
    if let Some(path) = permissions_path() {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(text) = serde_json::to_string_pretty(r) {
            let _ = std::fs::write(path, text);
        }
    }
}

/// The option to answer with automatically, if the user said "always"
/// for this kind of action by this agent before.
pub fn auto_answer(agent: &str, req: &nexti_acp::PermissionRequest) -> Option<(String, bool)> {
    let decision = remembered().get(agent)?.get(&req.key)?.clone();
    let allow = decision == "allow";
    let prefix = if allow { "allow" } else { "reject" };
    let choice = req
        .choices
        .iter()
        .find(|c| c.kind == format!("{prefix}_always"))
        .or_else(|| req.choices.iter().find(|c| c.kind.starts_with(prefix)))?;
    Some((choice.option_id.clone(), allow))
}

/// Remember an "always" answer.
pub fn remember(agent: &str, req: &nexti_acp::PermissionRequest, option_id: &str) {
    let Some(choice) = req.choices.iter().find(|c| c.option_id == option_id) else {
        return;
    };
    let decision = match choice.kind.as_str() {
        "allow_always" => "allow",
        "reject_always" => "reject",
        _ => return,
    };
    let mut r = remembered();
    r.entry(agent.to_owned())
        .or_default()
        .insert(req.key.clone(), decision.into());
    save_remembered(&r);
}

#[derive(Serialize)]
pub struct RememberedView {
    agent: String,
    /// (action, "allow" or "reject")
    answers: Vec<(String, String)>,
}

#[tauri::command]
pub fn agent_permissions() -> Vec<RememberedView> {
    remembered()
        .into_iter()
        .map(|(agent, m)| RememberedView {
            agent,
            answers: m.into_iter().collect(),
        })
        .collect()
}

/// Forget an agent's remembered answers, so it asks again.
#[tauri::command]
pub fn agent_forget_permissions(name: String) {
    let mut r = remembered();
    r.remove(&name);
    save_remembered(&r);
}
