//! App-wide state shared by every window, held as a GPUI global.
//!
//! The data types come from `browser-core`; this module only makes them reachable from
//! views and keeps derived values (like the shared download folder) in sync.

use std::sync::{Arc, RwLock};

use browser_core::{
    Library, Settings,
    closed_tabs::ClosedTabs,
    passkeys::{PasskeyService, platform},
    settings::PasskeyProvider,
};
use gpui_kit::*;

use crate::engine::SharedDownloadDir;

/// Who answers WebAuthn requests, after resolving [`PasskeyProvider::Auto`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyMode {
    Hybrid,
    BuiltIn,
    System,
    Off,
}

pub struct AppState {
    pub settings: Settings,
    pub library: Library,
    pub passkeys: PasskeyService,
    /// Signed with the entitlement that lets WebKit offer system passkeys.
    pub system_passkeys_available: bool,
    pub download_dir: SharedDownloadDir,
    /// Recently closed tabs from every window, for Reopen Closed Tab.
    pub closed_tabs: ClosedTabs,
}

impl Global for AppState {}

impl AppState {
    pub fn init(cx: &mut App) {
        let settings = Settings::load();
        let download_dir = Arc::new(RwLock::new(settings.download_dir()));
        cx.set_global(Self {
            settings,
            library: Library::load(),
            passkeys: PasskeyService::platform(),
            system_passkeys_available: platform::has_system_passkey_entitlement(),
            download_dir,
            closed_tabs: ClosedTabs::default(),
        });
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn settings(cx: &App) -> &Settings {
        &cx.global::<Self>().settings
    }

    /// Changes settings, saves them and notifies every window.
    pub fn update_settings(cx: &mut App, update: impl FnOnce(&mut Settings)) {
        let state = cx.global_mut::<Self>();
        let before = state.settings.clone();
        update(&mut state.settings);
        if state.settings != before {
            state.settings.save();
            if let Ok(mut dir) = state.download_dir.write() {
                *dir = state.settings.download_dir();
            }
            if cx.has_global::<crate::blocker::Blocker>() {
                crate::blocker::sync_with_settings(cx);
            }
            if cx.has_global::<crate::agent::Agent>() {
                crate::agent::sync_with_settings(cx);
            }
        }
    }

    pub fn passkey_mode(&self) -> PasskeyMode {
        match self.settings.passkey_provider {
            PasskeyProvider::Off => PasskeyMode::Off,
            PasskeyProvider::Hybrid => PasskeyMode::Hybrid,
            PasskeyProvider::BuiltIn => PasskeyMode::BuiltIn,
            PasskeyProvider::System => PasskeyMode::System,
            PasskeyProvider::Auto if self.system_passkeys_available => PasskeyMode::System,
            PasskeyProvider::Auto => PasskeyMode::Hybrid,
        }
    }
}
