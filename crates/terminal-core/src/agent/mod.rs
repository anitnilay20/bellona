//! Agent control: an MCP server inside the terminal, so AI agents (Claude Code, Claude
//! Desktop, any MCP client) can list terminals, run commands and read their output.
//!
//! - [`tools`]: the tool list, schemas, argument parsing into [`Command`]s and the
//!   [`Permission`] rules.
//! - [`mcp`]: the JSON-RPC methods.
//! - [`server`]: Streamable HTTP on 127.0.0.1, guarded by a bearer token.
//!
//! The app carries out commands: the server hands each one to a [`Dispatch`] function
//! and waits for the reply on the returned channel.

pub mod mcp;
pub mod server;
pub mod tools;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use rand_core::{OsRng, RngCore as _};

pub use server::Server;
pub use tools::{Command, Content, Gate, Permission, ToolOutput};

/// Hands a command to the app; the app answers once on the returned channel.
pub type Dispatch = Arc<dyn Fn(Command) -> mpsc::Receiver<ToolOutput> + Send + Sync>;

/// One more than the browser's (8777), so both can run side by side.
pub const DEFAULT_PORT: u16 = 8778;

/// The name agents see the server under.
pub const SERVER_NAME: &str = "gpui-terminal";

/// Where the token is kept by default: the platform's app data folder.
pub fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support").join(SERVER_NAME)
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or(home)
            .join(SERVER_NAME)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join(SERVER_NAME)
    }
}

fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-token")
}

/// The bearer token agents must send, created on first use.
pub fn load_or_create_token(data_dir: &Path) -> std::io::Result<String> {
    if let Ok(token) = std::fs::read_to_string(token_path(data_dir)) {
        let token = token.trim();
        if token.len() >= 32 {
            return Ok(token.to_string());
        }
    }
    new_token(data_dir)
}

/// Replaces the token, so agents set up with the old one stop working.
pub fn new_token(data_dir: &Path) -> std::io::Result<String> {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(data_dir)?;
    let path = token_path(data_dir);
    // Created private, so the token is never readable by others, even briefly.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&path)?, token.as_bytes())?;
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

/// The command that adds this terminal to Claude Code.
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

    #[test]
    fn tokens_are_private_and_kept() {
        let dir =
            std::env::temp_dir().join(format!("gpui-terminal-token-test-{}", std::process::id()));
        let token = load_or_create_token(&dir).unwrap();
        assert_eq!(token.len(), 48);
        assert_eq!(load_or_create_token(&dir).unwrap(), token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(token_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_ne!(new_token(&dir).unwrap(), token);
        let _ = std::fs::remove_dir_all(dir);
    }
}
