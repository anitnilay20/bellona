//! User preferences, persisted as `settings.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Bing,
    Brave,
    Ecosia,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 5] = [
        Self::DuckDuckGo,
        Self::Google,
        Self::Bing,
        Self::Brave,
        Self::Ecosia,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::Brave => "Brave Search",
            Self::Ecosia => "Ecosia",
        }
    }

    /// The search URL, to which the URL-encoded query is appended.
    pub fn query_url(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Google => "https://www.google.com/search?q=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::Brave => "https://search.brave.com/search?q=",
            Self::Ecosia => "https://www.ecosia.org/search?q=",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Match system",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartupBehavior {
    #[default]
    HomePage,
    RestoreSession,
}

impl StartupBehavior {
    pub const ALL: [StartupBehavior; 2] = [Self::HomePage, Self::RestoreSession];

    pub fn label(self) -> &'static str {
        match self {
            Self::HomePage => "Open the home page",
            Self::RestoreSession => "Continue where you left off",
        }
    }
}

/// Which authenticator answers `navigator.credentials.create/get` for passkeys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasskeyProvider {
    /// System passkeys when the app is signed with the browser passkey entitlement,
    /// mobile device (FIDO2 Hybrid / caBLE v2 QR) otherwise.
    #[default]
    Auto,
    /// Mobile device via FIDO2 Hybrid / caBLE v2 (QR code + Bluetooth proximity).
    Hybrid,
    /// GPUI Browser's own authenticator: keys in the macOS Keychain, Touch ID to verify.
    BuiltIn,
    /// WebKit's native WebAuthn (iCloud Keychain, security keys, phones). Needs the
    /// `com.apple.developer.web-browser.public-key-credential` entitlement.
    System,
    /// Pages see no passkey support from the browser.
    Off,
}

impl PasskeyProvider {
    pub const ALL: [PasskeyProvider; 5] = [
        Self::Auto,
        Self::Hybrid,
        Self::BuiltIn,
        Self::System,
        Self::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic (System if signed, else Mobile QR)",
            Self::Hybrid => "Mobile device (FIDO2 Hybrid QR)",
            Self::BuiltIn => "Built-in (Keychain + Touch ID)",
            Self::System => "System (iCloud Keychain, needs signed app)",
            Self::Off => "Off",
        }
    }
}

macro_rules! key_enum {
    ($ty:ty) => {
        impl $ty {
            /// Stable identifier used by settings dropdowns.
            pub fn key(self) -> String {
                serde_json::to_value(self)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default()
            }

            pub fn from_key(key: &str) -> Option<Self> {
                serde_json::from_value(serde_json::Value::String(key.to_string())).ok()
            }
        }
    };
}
key_enum!(SearchEngine);
key_enum!(ThemeChoice);
key_enum!(StartupBehavior);
key_enum!(PasskeyProvider);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub homepage: String,
    pub search_engine: SearchEngine,
    pub startup: StartupBehavior,
    pub theme: ThemeChoice,
    pub show_bookmarks_bar: bool,
    /// Zoom applied to new tabs, as a factor (1.0 = 100%).
    pub default_zoom: f64,
    /// Links that ask for a new window open in a background tab.
    pub open_new_tabs_in_background: bool,
    pub swipe_navigation: bool,
    pub save_history: bool,
    /// Empty means the system Downloads folder.
    pub download_dir: String,
    pub developer_tools: bool,
    pub passkey_provider: PasskeyProvider,
    /// Ask for Touch ID / the Mac password for every passkey, not only when a site requires it.
    pub passkey_always_verify: bool,
    /// Block ads (EasyList and the built-in list).
    pub block_ads: bool,
    /// Block trackers (EasyPrivacy).
    pub block_trackers: bool,
    /// Sites where ad and tracker blocking is off.
    pub adblock_allowlist: Vec<String>,
    /// Ask the search engine for suggestions while typing in the address bar.
    pub search_suggestions: bool,
    /// Run the MCP server that lets AI agents control the browser.
    pub agent_enabled: bool,
    /// Port of the agent MCP server on 127.0.0.1.
    pub agent_port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            homepage: "https://duckduckgo.com/".into(),
            search_engine: SearchEngine::default(),
            startup: StartupBehavior::default(),
            theme: ThemeChoice::default(),
            show_bookmarks_bar: true,
            default_zoom: 1.0,
            open_new_tabs_in_background: false,
            swipe_navigation: true,
            save_history: true,
            download_dir: String::new(),
            developer_tools: true,
            passkey_provider: PasskeyProvider::default(),
            passkey_always_verify: true,
            block_ads: true,
            block_trackers: true,
            adblock_allowlist: Vec::new(),
            search_suggestions: true,
            agent_enabled: false,
            agent_port: crate::agent::DEFAULT_PORT,
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        paths::data_file("settings.json")
    }

    pub fn load() -> Self {
        paths::load_json(&Self::path())
    }

    pub fn save(&self) {
        if let Err(err) = paths::save_json(&Self::path(), self) {
            eprintln!("failed to save settings: {err}");
        }
    }

    pub fn blocker_config(&self) -> crate::adblock::BlockerConfig {
        crate::adblock::BlockerConfig {
            ads: self.block_ads,
            trackers: self.block_trackers,
            allowlist: self.adblock_allowlist.clone(),
        }
    }

    pub fn download_dir(&self) -> PathBuf {
        let custom = self.download_dir.trim();
        if !custom.is_empty() {
            let expanded = custom
                .strip_prefix("~/")
                .and_then(|rest| dirs::home_dir().map(|h| h.join(rest)));
            return expanded.unwrap_or_else(|| PathBuf::from(custom));
        }
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(std::env::temp_dir)
    }

    pub fn homepage_url(&self) -> String {
        crate::omnibox::resolve(&self.homepage, self.search_engine)
            .unwrap_or_else(|| Settings::default().homepage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_keys_round_trip() {
        for p in PasskeyProvider::ALL {
            assert_eq!(PasskeyProvider::from_key(&p.key()), Some(p));
        }
        assert_eq!(SearchEngine::DuckDuckGo.key(), "duck-duck-go");
    }

    #[test]
    fn unknown_fields_fall_back_to_defaults() {
        let s: Settings = serde_json::from_str(r#"{"homepage":"example.com"}"#).unwrap();
        assert_eq!(s.homepage, "example.com");
        assert!(s.show_bookmarks_bar);
    }
}
