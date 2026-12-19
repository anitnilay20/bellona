use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config_dir::config_root;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub source_label: String,
    pub source_path: PathBuf,
}

fn default_true() -> bool {
    true
}

/// Scans project (`.mcp.json`, `.bellona/mcp.json`) and global (`~/.bellona/mcp.json`)
/// MCP server registries (#22).
pub fn discover_mcp_servers(repo_root: Option<&Path>, disabled: &[String]) -> Vec<McpServerEntry> {
    let mut seen = BTreeMap::<String, McpServerEntry>::new();
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();

    if let Some(root) = repo_root {
        candidates.push((
            "Project (.bellona/mcp.json)",
            root.join(".bellona").join("mcp.json"),
        ));
        candidates.push(("Project (.mcp.json)", root.join(".mcp.json")));
    }
    if let Some(global) = config_root() {
        candidates.push(("Global (~/.bellona/mcp.json)", global.join("mcp.json")));
    }

    for (label, path) in candidates {
        if !path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for mut entry in parse_mcp_json_str(&raw, label, &path) {
            if disabled.iter().any(|d| d == &entry.name) {
                entry.enabled = false;
            }
            seen.entry(entry.name.clone()).or_insert(entry);
        }
    }

    seen.into_values().collect()
}

pub fn parse_mcp_json_str(raw: &str, label: &str, path: &Path) -> Vec<McpServerEntry> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let servers_obj = val
        .get("mcpServers")
        .and_then(Value::as_object)
        .or_else(|| val.get("servers").and_then(Value::as_object));
    let Some(map) = servers_obj else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, spec) in map {
        let Some(cmd) = spec.get("command").and_then(Value::as_str) else {
            continue;
        };
        let args: Vec<String> = spec
            .get("args")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let env: HashMap<String, String> = spec
            .get("env")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let disabled_flag = spec
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push(McpServerEntry {
            name: name.clone(),
            command: cmd.to_string(),
            args,
            env,
            enabled: !disabled_flag,
            source_label: label.to_string(),
            source_path: path.to_path_buf(),
        });
    }
    out
}

/// Adds or updates an MCP server definition inside `<target_dir>/mcp.json` (or `.mcp.json`).
pub fn save_mcp_server_to_file(
    file_path: &Path,
    name: &str,
    command: &str,
    args: &[String],
    env: &HashMap<String, String>,
) -> Result<()> {
    let mut root: Value = if file_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(file_path)
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
    {
        v
    } else {
        json!({ "mcpServers": {} })
    };

    if !root.get("mcpServers").is_some_and(Value::is_object) {
        root["mcpServers"] = json!({});
    }
    root["mcpServers"][name] = json!({
        "command": command,
        "args": args,
        "env": env,
    });

    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(file_path, serde_json::to_string_pretty(&root)?)?;
    Ok(())
}

/// Builds a `--mcp-config` JSON payload containing only enabled MCP servers attached to a role
/// (or all enabled servers if `role_allowlist` is empty).
pub fn build_role_mcp_config_json(
    entries: &[McpServerEntry],
    role_allowlist: &[String],
) -> Option<String> {
    let mut map = serde_json::Map::new();
    for e in entries {
        if !e.enabled {
            continue;
        }
        if !role_allowlist.is_empty() && !role_allowlist.iter().any(|a| a == &e.name) {
            continue;
        }
        map.insert(
            e.name.clone(),
            json!({
                "command": e.command,
                "args": e.args,
                "env": e.env,
            }),
        );
    }
    if map.is_empty() {
        None
    } else {
        Some(json!({ "mcpServers": map }).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_and_scopes_mcp_servers_by_role() {
        let tmp = tempfile::tempdir().unwrap();
        let mcp_file = tmp.path().join(".mcp.json");
        save_mcp_server_to_file(
            &mcp_file,
            "postgres",
            "npx",
            &["-y".into(), "@modelcontextprotocol/server-postgres".into()],
            &HashMap::new(),
        )
        .unwrap();
        save_mcp_server_to_file(&mcp_file, "sentry", "sentry-mcp", &[], &HashMap::new()).unwrap();

        let discovered = discover_mcp_servers(Some(tmp.path()), &["sentry".into()]);
        let pg = discovered.iter().find(|e| e.name == "postgres").unwrap();
        let st = discovered.iter().find(|e| e.name == "sentry").unwrap();
        assert!(pg.enabled);
        assert!(!st.enabled);

        let scoped = build_role_mcp_config_json(&discovered, &["postgres".into()]).unwrap();
        assert!(scoped.contains("postgres"));
        assert!(!scoped.contains("sentry"));
    }
}
