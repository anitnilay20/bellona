//! Agent control: an MCP server inside the browser, so AI agents (Claude Code, Claude
//! Desktop, any MCP client) can open tabs, read pages, click, type and take screenshots.
//!
//! - [`tools`]: the tool list, schemas and argument parsing into [`tools::Command`]s.
//! - [`mcp`]: the JSON-RPC methods.
//! - [`server`]: Streamable HTTP on 127.0.0.1, guarded by a bearer token.
//!
//! The app carries out commands: the server hands each one to a [`Dispatch`] function
//! and waits for the reply on the returned channel.

pub mod mcp;
pub mod server;
pub mod tools;

use std::{path::PathBuf, sync::Arc, sync::mpsc};

use rand_core::{OsRng, RngCore as _};

pub use server::Server;
pub use tools::{Command, Content, ToolOutput};

/// Hands a command to the app; the app answers once on the returned channel.
pub type Dispatch = Arc<dyn Fn(Command) -> mpsc::Receiver<ToolOutput> + Send + Sync>;

pub const DEFAULT_PORT: u16 = 8777;

/// The name agents see the server under.
pub const SERVER_NAME: &str = "gpui-browser";

fn token_path() -> PathBuf {
    crate::paths::data_file("agent-token")
}

/// The bearer token agents must send, created on first use.
pub fn load_or_create_token() -> std::io::Result<String> {
    if let Ok(token) = std::fs::read_to_string(token_path()) {
        let token = token.trim();
        if token.len() >= 32 {
            return Ok(token.to_string());
        }
    }
    new_token()
}

/// Replaces the token, so agents set up with the old one stop working.
pub fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let path = token_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, &token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(token)
}

pub fn endpoint(port: u16) -> String {
    format!("http://127.0.0.1:{port}{}", server::PATH)
}

/// The command that adds this browser to Claude Code.
pub fn claude_code_command(port: u16, token: &str) -> String {
    format!(
        "claude mcp add --transport http {SERVER_NAME} {} --header \"Authorization: Bearer {token}\"",
        endpoint(port)
    )
}

/// An `mcpServers` entry for clients configured with JSON.
pub fn json_config(port: u16, token: &str) -> String {
    let config = serde_json::json!({
        "mcpServers": {
            SERVER_NAME: {
                "type": "http",
                "url": endpoint(port),
                "headers": { "Authorization": format!("Bearer {token}") },
            }
        }
    });
    serde_json::to_string_pretty(&config).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_snippets_name_the_endpoint_and_token() {
        let cmd = claude_code_command(9000, "abc");
        assert!(cmd.contains("http://127.0.0.1:9000/mcp"));
        assert!(cmd.contains("Bearer abc"));
        let config: serde_json::Value = serde_json::from_str(&json_config(9000, "abc")).unwrap();
        assert_eq!(
            config["mcpServers"][SERVER_NAME]["url"],
            "http://127.0.0.1:9000/mcp"
        );
    }
}
