use std::path::PathBuf;

use bellona_core::settings::BellonaSettings;
use gpui_kit::Global;

/// Global settings state backed by `BellonaSettings` on disk.
pub struct SettingsStore {
    pub settings: BellonaSettings,
    path: PathBuf,
}

impl Global for SettingsStore {}

impl SettingsStore {
    pub fn load_or_default() -> Self {
        let path = BellonaSettings::default_path();
        let settings = match BellonaSettings::load(&path) {
            Ok(settings) => {
                tracing::info!(
                    path = %path.display(),
                    projects = settings.projects.len(),
                    agents = settings.agents.len(),
                    "Loaded Bellona settings"
                );
                settings
            }
            Err(err) => {
                tracing::error!(
                    path = %path.display(),
                    error = %err,
                    "Failed to load Bellona settings; using defaults"
                );
                BellonaSettings::default()
            }
        };
        Self { settings, path }
    }

    pub fn save(&self) {
        if let Err(err) = self.settings.save(&self.path) {
            tracing::error!(
                path = %self.path.display(),
                error = %err,
                "Failed to save Bellona settings"
            );
        }
    }

    pub fn update(&mut self, f: impl FnOnce(&mut BellonaSettings)) {
        f(&mut self.settings);
        self.save();
    }
}
