//! Chat settings shared by every chat in the app (a GPUI global), saved as JSON in the
//! folder the host gives [`crate::Options::data_dir`]:
//!
//! ```json
//! { "notifications": true, "permission_mode": "plan", "effort": "high" }
//! ```
//!
//! Change them with [`update_settings`]; open chats pick the change up at once.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

/// Effort levels offered as the default (a model may accept fewer).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatSettings {
    /// A system notification and a Dock badge when the agent finishes or needs you while
    /// the window is in the background.
    pub notifications: bool,
    /// The permission mode a new chat starts in (`default`, `acceptEdits`, `plan`), for
    /// agents that have modes. `None`: the agent's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// The effort a new chat starts with (`low` … `max`), for agents that have it.
    /// `None`: the model's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Where these are saved (nowhere when `None`).
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            notifications: true,
            permission_mode: None,
            effort: None,
            path: None,
        }
    }
}

impl Global for ChatSettings {}

impl ChatSettings {
    /// The current settings (the defaults before [`crate::init`]).
    pub fn get(cx: &App) -> &Self {
        static DEFAULT: std::sync::OnceLock<ChatSettings> = std::sync::OnceLock::new();
        cx.try_global::<Self>()
            .unwrap_or_else(|| DEFAULT.get_or_init(Self::default))
    }

    /// Reads `settings.json` in `dir` (the defaults when it's missing or unreadable), and
    /// saves changes there.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        let mut settings: Self = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        settings.path = Some(path);
        settings
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
            std::fs::write(path, text)
        };
        if let Err(err) = write() {
            eprintln!("chat settings: couldn't save {}: {err}", path.display());
        }
    }
}

/// Changes the settings, saves them, and updates open chats.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut ChatSettings)) {
    let mut settings = ChatSettings::get(cx).clone();
    f(&mut settings);
    if settings == *ChatSettings::get(cx) {
        return;
    }
    settings.save();
    cx.set_global(settings);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("chat-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = ChatSettings::load(&dir);
        assert_eq!(
            settings,
            ChatSettings {
                path: settings.path.clone(),
                ..Default::default()
            }
        );
        settings.notifications = false;
        settings.permission_mode = Some("plan".into());
        settings.effort = Some("high".into());
        settings.save();
        let text = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(text.contains("\"plan\"") && !text.contains("path"));
        assert_eq!(ChatSettings::load(&dir), settings);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
