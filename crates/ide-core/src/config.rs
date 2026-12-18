//! Language server settings, kept in a JSON file the user can also edit by hand:
//!
//! ```json
//! {
//!   "language_servers": {
//!     "rust-analyzer": { "enabled": true, "path": "~/bin/rust-analyzer" },
//!     "pyright": { "enabled": false },
//!     "gopls": { "args": ["-remote=auto"], "settings": { "gopls": { "staticcheck": true } } }
//!   },
//!   "agent": { "enabled": true, "port": 8779, "permission": "ask" }
//! }
//! ```

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::agent::{self, Permission};

/// One server's settings. Missing fields keep the defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerSettings {
    /// Start the server for its languages.
    pub enabled: bool,
    /// The program, instead of looking the default name up on `PATH`. `~` is the home
    /// folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Arguments, instead of the default ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Sent as `initializationOptions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization_options: Option<Value>,
    /// Answers the server's `workspace/configuration` requests (by section, so
    /// `{"rust-analyzer": {"check": {"command": "clippy"}}}` answers "rust-analyzer").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
            args: None,
            initialization_options: None,
            settings: None,
        }
    }
}

impl ServerSettings {
    /// The value for a `workspace/configuration` section ("rust-analyzer.check"), or null.
    pub fn section(&self, section: Option<&str>) -> Value {
        let Some(settings) = &self.settings else {
            return Value::Null;
        };
        let Some(section) = section.filter(|s| !s.is_empty()) else {
            return settings.clone();
        };
        section
            .split('.')
            .try_fold(settings, |value, key| value.get(key))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// The MCP server for AI agents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// Run the server. Off by default.
    pub enabled: bool,
    /// 0: any free port.
    pub port: u16,
    /// What agents may do without asking.
    pub permission: Permission,
}

impl AgentConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: agent::DEFAULT_PORT,
            permission: Permission::Ask,
        }
    }
}

/// Everything in the settings file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language_servers: BTreeMap<String, ServerSettings>,
    #[serde(skip_serializing_if = "AgentConfig::is_default")]
    pub agent: AgentConfig,
}

impl Config {
    /// Reads the file; a missing or broken file gives the defaults (and the error, for
    /// broken ones, so the UI can say so).
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(config) => (config, None),
                Err(err) => (Self::default(), Some(format!("{}: {err}", path.display()))),
            },
            Err(_) => (Self::default(), None),
        }
    }

    /// Writes the file (through a temporary file, so a crash never leaves half of it).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        json.push(b'\n');
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    /// A server's settings (the defaults when it has none).
    pub fn server(&self, id: &str) -> ServerSettings {
        self.language_servers.get(id).cloned().unwrap_or_default()
    }

    /// Changes a server's settings, dropping the entry when it's back to the defaults.
    pub fn update_server(&mut self, id: &str, f: impl FnOnce(&mut ServerSettings)) {
        let mut settings = self.server(id);
        f(&mut settings);
        if settings == ServerSettings::default() {
            self.language_servers.remove(id);
        } else {
            self.language_servers.insert(id.to_string(), settings);
        }
    }
}

/// Where the IDE keeps its settings: `~/Library/Application Support/gpui-ide` on macOS,
/// `$XDG_CONFIG_HOME/gpui-ide` (or `~/.config/gpui-ide`) on Linux, `%APPDATA%\gpui-ide`
/// on Windows.
pub fn default_data_dir() -> PathBuf {
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    };
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/gpui-ide")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(home)
            .join("gpui-ide")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config"))
            .join("gpui-ide")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_partial_settings_and_drops_defaults() {
        let config: Config =
            serde_json::from_value(json!({"language_servers": {"gopls": {"enabled": false}}}))
                .unwrap();
        assert!(!config.server("gopls").enabled);
        assert!(config.server("rust-analyzer").enabled);

        let mut config = config;
        config.update_server("gopls", |s| s.enabled = true);
        assert!(config.language_servers.is_empty());
        config.update_server("clangd", |s| s.path = Some("/opt/clangd".into()));
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            json!({"language_servers": {"clangd": {"enabled": true, "path": "/opt/clangd"}}})
        );
    }

    #[test]
    fn answers_configuration_sections() {
        let settings = ServerSettings {
            settings: Some(json!({"rust-analyzer": {"check": {"command": "clippy"}}})),
            ..Default::default()
        };
        assert_eq!(
            settings.section(Some("rust-analyzer.check.command")),
            json!("clippy")
        );
        assert_eq!(
            settings.section(Some("rust-analyzer")),
            json!({"check": {"command": "clippy"}})
        );
        assert_eq!(settings.section(Some("nope")), Value::Null);
        assert_eq!(ServerSettings::default().section(Some("x")), Value::Null);
    }

    #[test]
    fn saves_and_loads() {
        let path = std::env::temp_dir().join(format!(
            "gpui-ide-config-{}/settings.json",
            std::process::id()
        ));
        let mut config = Config::default();
        config.update_server("pyright", |s| s.enabled = false);
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).0, config);
        std::fs::write(&path, "{ nope").unwrap();
        let (loaded, err) = Config::load(&path);
        assert_eq!(loaded, Config::default());
        assert!(err.is_some());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
