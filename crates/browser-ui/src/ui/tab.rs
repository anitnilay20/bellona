//! A browser tab: either a web page or one of the browser's own pages.

use gpui_kit::*;
use gpui_webview::WebView;

use super::{load_progress::LoadProgress, settings_page::SettingsPage};
use crate::engine::TabId;

/// The address shown for the settings page; typing it opens settings.
pub const SETTINGS_URL: &str = "gpui://settings";

pub enum TabContent {
    Web(Entity<WebView>),
    Settings(Entity<SettingsPage>),
}

pub struct Tab {
    pub id: TabId,
    pub content: TabContent,
    pub title: String,
    pub url: String,
    pub loading: bool,
    /// The load-progress bar, while it is showing.
    pub progress: Option<LoadProgress>,
    pub zoom: f64,
    /// A URL held back until the content blocker's rules are ready (at startup).
    pub deferred_url: Option<String>,
}

impl Tab {
    pub fn webview(&self) -> Option<&Entity<WebView>> {
        match &self.content {
            TabContent::Web(w) => Some(w),
            TabContent::Settings(_) => None,
        }
    }

    pub fn is_settings(&self) -> bool {
        matches!(self.content, TabContent::Settings(_))
    }

    pub fn label(&self) -> SharedString {
        if self.is_settings() {
            "Settings".into()
        } else if !self.title.trim().is_empty() {
            self.title.clone().into()
        } else if self.url.is_empty() {
            "New Tab".into()
        } else {
            browser_core::omnibox::display_host(&self.url).into()
        }
    }
}
