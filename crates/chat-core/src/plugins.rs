//! Plugins and MCP servers.
//!
//! Plugins come from `claude plugin list --json` and are turned on and off with
//! `claude plugin enable|disable`; a running session picks the change up through the
//! `reload_plugins` control request. MCP servers come from the `mcp_status` control
//! request. Its reply carries each server's whole config, auth headers included: only the
//! name, status and scope are kept.

use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use super::env;

#[derive(Clone, Debug, PartialEq)]
pub struct PluginInfo {
    /// `name@marketplace`.
    pub id: String,
    pub name: String,
    pub summary: String,
    pub enabled: bool,
    /// Set by the organization: can't be changed here.
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpServer {
    pub name: String,
    /// `connected`, `pending`, `failed`, `needs-auth` or `disabled`.
    pub status: String,
    pub scope: String,
}

impl McpServer {
    /// It failed to connect. (Servers waiting for a sign-in aren't counted: claude.ai
    /// connectors the user never set up wait like that, and there can be dozens.)
    pub fn needs_attention(&self) -> bool {
        self.status == "failed"
    }

    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "connected" => "Connected",
            "pending" => "Connecting…",
            "failed" => "Failed",
            "needs-auth" => "Needs sign-in",
            "disabled" => "Off",
            other => other,
        }
    }
}

pub fn parse_plugins(json: &Value) -> Vec<PluginInfo> {
    let s = |p: &Value, k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut plugins: Vec<PluginInfo> = json
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let id = s(p, "id");
                    if id.is_empty() {
                        return None;
                    }
                    let name = Some(s(p, "displayName"))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| id.split('@').next().unwrap_or(&id).to_string());
                    Some(PluginInfo {
                        name,
                        summary: s(p, "summary"),
                        enabled: p.get("enabled").and_then(Value::as_bool).unwrap_or(false),
                        locked: p.get("lock").and_then(Value::as_str).is_some(),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    plugins.sort_by_key(|p| p.name.to_lowercase());
    plugins
}

/// Reads `mcpServers` from an `mcp_status` or `reload_plugins` reply.
pub fn parse_mcp(reply: &Value) -> Vec<McpServer> {
    let s = |p: &Value, k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    reply
        .get("mcpServers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|m| McpServer {
                    name: s(m, "name"),
                    status: s(m, "status"),
                    scope: s(m, "scope"),
                })
                .filter(|m| !m.name.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn claude(program: Option<&Path>) -> Result<std::path::PathBuf> {
    let name = program.map_or("claude".into(), |p| p.to_string_lossy());
    env::find_program(&name).with_context(|| format!("`{name}` wasn't found"))
}

/// The installed plugins (runs `claude plugin list --json`, with the agent's environment
/// variables; takes a second or two).
pub fn list(
    program: Option<&Path>,
    vars: &[(String, String)],
    cwd: &Path,
) -> Result<Vec<PluginInfo>> {
    let out = Command::new(claude(program)?)
        .args(["plugin", "list", "--json"])
        .current_dir(cwd)
        .env("PATH", env::path_var())
        .envs(vars.iter().map(|(k, v)| (k, v)))
        .env_remove("CLAUDECODE")
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(parse_plugins(&serde_json::from_slice(&out.stdout)?))
}

/// Turns a plugin on or off in the user's Claude Code settings.
pub fn set_enabled(
    program: Option<&Path>,
    vars: &[(String, String)],
    cwd: &Path,
    id: &str,
    enabled: bool,
) -> Result<()> {
    let out = Command::new(claude(program)?)
        .args(["plugin", if enabled { "enable" } else { "disable" }, id])
        .current_dir(cwd)
        .env("PATH", env::path_var())
        .envs(vars.iter().map(|(k, v)| (k, v)))
        .env_remove("CLAUDECODE")
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let out = String::from_utf8_lossy(&out.stdout);
        bail!(
            "{}",
            if err.trim().is_empty() {
                out.trim()
            } else {
                err.trim()
            }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_plugins_and_servers() {
        let plugins = parse_plugins(&json!([
            {"id": "zeta@market", "enabled": true},
            {"id": "cc-plugin-verbs@builtin", "displayName": "Spinner verbs", "summary": "Words", "enabled": false},
            {"id": "sec@builtin", "displayName": "Security", "enabled": true, "lock": "on"},
        ]));
        assert_eq!(
            plugins.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Security", "Spinner verbs", "zeta"]
        );
        assert!(plugins[0].locked && !plugins[1].enabled && plugins[2].enabled);

        let servers = parse_mcp(&json!({"mcpServers": [
            {"name": "docs", "status": "failed", "scope": "user", "config": {"headers": {"Authorization": "Bearer secret"}}},
            {"name": "db", "status": "connected"},
        ]}));
        assert_eq!(servers.len(), 2);
        assert!(servers[0].needs_attention() && !servers[1].needs_attention());
        assert!(!format!("{servers:?}").contains("secret"));
    }
}
