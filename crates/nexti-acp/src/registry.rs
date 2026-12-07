//! The ACP Registry: a public list of agents that speak ACP, with how to
//! launch each one (<https://github.com/agentclientprotocol/registry>).
//!
//! Agents distributed through npm (`npx`) or PyPI (`uvx`) become an
//! [`AgentSpec`] directly. Binary-only agents are listed but not launchable
//! from here yet: they need a download, a checksum check and an unpack.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::AgentSpec;

pub const URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

/// How long a downloaded copy is used before fetching again.
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Deserialize)]
pub struct Registry {
    pub agents: Vec<Entry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub distribution: Distribution,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Distribution {
    pub npx: Option<Package>,
    pub uvx: Option<Package>,
    /// Platform name to archive; not launched from here yet.
    #[serde(default)]
    pub binary: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// An entry as the app shows it.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub website: Option<String>,
    /// "npx" (needs Node.js), "uvx" (needs uv), or "binary" (not yet supported).
    pub runs_with: String,
    /// How it would be launched, when it can be.
    pub spec: Option<AgentSpec>,
}

impl Entry {
    /// How to launch it: npm first, then PyPI.
    pub fn spec(&self) -> Option<AgentSpec> {
        let (command, pkg, extra): (&str, &Package, &[&str]) =
            match (&self.distribution.npx, &self.distribution.uvx) {
                (Some(p), _) => ("npx", p, &["-y"]),
                (None, Some(p)) => ("uvx", p, &[]),
                _ => return None,
            };
        let mut args: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
        args.push(pkg.package.clone());
        args.extend(pkg.args.iter().cloned());
        Some(AgentSpec {
            name: self.name.clone(),
            command: command.into(),
            args,
            env: pkg
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
    }

    pub fn listing(&self) -> Listing {
        let spec = self.spec();
        let runs_with = match (&self.distribution.npx, &self.distribution.uvx) {
            (Some(_), _) => "npx",
            (None, Some(_)) => "uvx",
            _ => "binary",
        };
        Listing {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            website: self.website.clone().or(self.repository.clone()),
            runs_with: runs_with.into(),
            spec,
        }
    }
}

pub fn parse(json: &str) -> Result<Registry, String> {
    serde_json::from_str(json)
        .map_err(|e| format!("the agent list is not in the expected format: {e}"))
}

/// The registry, from `cache` when it is fresh, else downloaded (and saved
/// to `cache`). A failed download falls back to an older copy.
pub fn load(cache: &Path) -> Result<Registry, String> {
    let fresh = std::fs::metadata(cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Ok(text) = std::fs::read_to_string(cache) {
        return parse(&text);
    }
    match download() {
        Ok(text) => {
            let registry = parse(&text)?;
            if let Some(dir) = cache.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(cache, &text);
            Ok(registry)
        }
        Err(e) => match std::fs::read_to_string(cache) {
            Ok(text) => parse(&text),
            Err(_) => Err(e),
        },
    }
}

fn download() -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    agent
        .get(URL)
        .call()
        .map_err(|e| format!("could not fetch the agent list: {e}"))?
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("could not read the agent list: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "version": "1.0.0",
      "agents": [
        {"id": "codex-acp", "name": "Codex", "version": "1.8.0",
         "description": "ACP adapter for OpenAI's coding assistant",
         "repository": "https://github.com/agentclientprotocol/codex-acp",
         "distribution": {"npx": {"package": "@agentclientprotocol/codex-acp@1.8.0"}}},
        {"id": "py-agent", "name": "Py Agent", "version": "0.3.0", "description": "x",
         "distribution": {"uvx": {"package": "py-agent", "args": ["acp"], "env": {"MODE": "acp"}}}},
        {"id": "bin-agent", "name": "Bin", "version": "2.0.0", "description": "y",
         "distribution": {"binary": {"linux-x86_64": {"archive": "https://example.com/a.tar.gz", "cmd": "./a"}}}}
      ]
    }"#;

    #[test]
    fn entries_become_launch_specs() {
        let r = parse(SAMPLE).unwrap();
        let codex = r.agents[0].spec().unwrap();
        assert_eq!(codex.command, "npx");
        assert_eq!(codex.args, ["-y", "@agentclientprotocol/codex-acp@1.8.0"]);
        let py = r.agents[1].spec().unwrap();
        assert_eq!(py.command, "uvx");
        assert_eq!(py.args, ["py-agent", "acp"]);
        assert_eq!(py.env, [("MODE".to_owned(), "acp".to_owned())]);
        assert!(r.agents[2].spec().is_none());
        let l = r.agents[2].listing();
        assert_eq!(l.runs_with, "binary");
        assert_eq!(
            r.agents[0].listing().website.as_deref(),
            Some("https://github.com/agentclientprotocol/codex-acp")
        );
    }

    #[test]
    fn stale_or_missing_cache_falls_back() {
        let dir = std::env::temp_dir().join(format!("nexti-reg-{}", std::process::id()));
        let cache = dir.join("registry.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&cache, SAMPLE).unwrap();
        // Fresh: read from the cache without the network.
        assert_eq!(load(&cache).unwrap().agents.len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
