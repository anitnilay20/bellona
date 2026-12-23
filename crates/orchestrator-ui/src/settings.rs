//! Command Center settings (a GPUI global), saved as JSON in the folder the host gives
//! [`crate::Options::data_dir`]:
//!
//! ```json
//! { "view": "map_board", "needs_placement": "rail", "gamification": "light" }
//! ```
//!
//! Change them with [`update_settings`]; open views pick the change up at once. Colors
//! follow the app's theme, so there is no theme setting here.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

/// A setting whose value is one of a few choices, for dropdowns.
pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];
    fn key(self) -> &'static str;
    fn label(self) -> &'static str;

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.key() == key)
    }
}

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = ($key:literal, $label:literal)),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vdoc])* $variant,)+
        }

        impl Choice for $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];
            fn key(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }
            fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }
        }
    };
}

choice!(
    /// What the main area shows.
    View {
        Map = ("map", "Map"),
        Board = ("board", "Quest board"),
        #[default]
        MapBoard = ("map_board", "Map and board"),
        Feed = ("feed", "Feed"),
        Roster = ("roster", "Roster"),
    }
);

choice!(
    /// How the map is drawn.
    MapStyle {
        /// A 2.5D board: project tiles on a table, pieces standing on them.
        #[default]
        Tabletop = ("tabletop", "Tabletop (2.5D)"),
        Flat = ("flat", "Flat"),
    }
);

choice!(
    /// Where waiting items ("Needs you") appear.
    NeedsPlacement {
        Rail = ("rail", "Right rail"),
        Strip = ("strip", "Strip above the board"),
        /// A decision card over the canvas, only while something waits.
        #[default]
        Floating = ("floating", "Floating card"),
    }
);

choice!(
    /// Where you talk to the orchestrator.
    InputPlacement {
        #[default]
        Dock = ("dock", "Docked at the bottom"),
        Cmdk = ("cmdk", "Command palette (⌘K)"),
        Side = ("side", "Side panel"),
    }
);

choice!(
    /// How much each card and unit shows.
    Density {
        Calm = ("calm", "Calm"),
        #[default]
        Standard = ("standard", "Standard"),
        Detailed = ("detailed", "Detailed"),
    }
);

choice!(
    /// Levels, XP and emotes.
    Gamification {
        Off = ("off", "Off"),
        #[default]
        Light = ("light", "Light"),
        Full = ("full", "Full"),
    }
);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorSettings {
    pub view: View,
    pub map_style: MapStyle,
    pub needs_placement: NeedsPlacement,
    pub input: InputPlacement,
    pub density: Density,
    pub gamification: Gamification,
    /// A chime when something starts waiting on you, a rising tone when a PR merges.
    pub sound: bool,
    /// Items waiting longer than this many minutes go into the digest instead of a
    /// notification each.
    pub digest_threshold_min: u32,
    /// A reminder for an item still waiting after this many minutes.
    pub reminder_threshold_min: u32,
    /// A task no coordinator owns, still unrouted after this many minutes, goes to the
    /// orchestrator's best guess, with an Inbox item to check it (0: it waits for you).
    pub auto_route_after_min: u32,
    /// System notifications for new waiting items, failures and merges, while the app is
    /// in the background.
    pub system_notifications: bool,
    /// The local day number of the last morning recap notification (0: none yet).
    pub last_recap_day: i64,
    /// Coordinator XP, levels seen and level-up prompts (Full gamification).
    pub levels: orchestrator_core::levels::Progress,
    /// The map's legend card is open (else it sits behind the ⓘ button).
    pub legend_open: bool,
    /// Coordinators with nothing to do show on the map and in the sidebar.
    pub show_inactive: bool,
    /// The layout these settings were last moved to (see [`LAYOUT`]).
    pub layout: u32,
    /// Where these are saved (nowhere when `None`).
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Default for OrchestratorSettings {
    fn default() -> Self {
        Self {
            view: View::default(),
            map_style: MapStyle::default(),
            needs_placement: NeedsPlacement::default(),
            input: InputPlacement::default(),
            density: Density::default(),
            gamification: Gamification::default(),
            sound: false,
            digest_threshold_min: 10,
            reminder_threshold_min: 30,
            auto_route_after_min: 10,
            system_notifications: true,
            last_recap_day: 0,
            levels: Default::default(),
            legend_open: false,
            show_inactive: false,
            // 0, so a file saved before the calm layout moves to it once.
            layout: 0,
            path: None,
        }
    }
}

impl Global for OrchestratorSettings {}

/// The current layout: 1 is the calm Command Center (decision card, dock, no rail).
pub const LAYOUT: u32 = 1;

impl OrchestratorSettings {
    /// The current settings (the defaults before [`crate::init`]).
    pub fn get(cx: &App) -> &Self {
        static DEFAULT: std::sync::OnceLock<OrchestratorSettings> = std::sync::OnceLock::new();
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
        if settings.layout < LAYOUT {
            // The calm Command Center: decisions float over the canvas, the dock talks
            // to the orchestrator, idle coordinators wait behind "n idle hidden".
            settings.needs_placement = NeedsPlacement::Floating;
            settings.input = InputPlacement::Dock;
            settings.show_inactive = false;
            settings.layout = LAYOUT;
            settings.save();
        }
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
            eprintln!(
                "orchestrator settings: couldn't save {}: {err}",
                path.display()
            );
        }
    }
}

/// Changes the settings, saves them, and updates open views.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut OrchestratorSettings)) {
    let mut settings = OrchestratorSettings::get(cx).clone();
    f(&mut settings);
    if settings == *OrchestratorSettings::get(cx) {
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
        let dir = std::env::temp_dir().join(format!("orch-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = OrchestratorSettings::load(&dir);
        assert_eq!(settings.view, View::MapBoard);
        settings.view = View::Feed;
        settings.gamification = Gamification::Off;
        settings.digest_threshold_min = 5;
        settings.save();
        let text = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(text.contains("\"feed\"") && !text.contains("path"));
        let loaded = OrchestratorSettings::load(&dir);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.needs_placement, NeedsPlacement::Floating);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moves_an_old_file_to_the_calm_layout() {
        let dir = std::env::temp_dir().join(format!("orch-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{ "needs_placement": "rail", "input": "side", "sound": true }"#,
        )
        .unwrap();
        let loaded = OrchestratorSettings::load(&dir);
        assert_eq!(loaded.needs_placement, NeedsPlacement::Floating);
        assert_eq!(loaded.input, InputPlacement::Dock);
        assert!(loaded.sound && !loaded.show_inactive && loaded.layout == LAYOUT);
        // Chosen again after the move, a placement stays.
        let mut again = loaded.clone();
        again.needs_placement = NeedsPlacement::Rail;
        again.save();
        assert_eq!(
            OrchestratorSettings::load(&dir).needs_placement,
            NeedsPlacement::Rail
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choices_round_trip() {
        for v in View::ALL {
            assert_eq!(View::from_key(v.key()), Some(*v));
        }
        assert_eq!(Gamification::from_key("nope"), None);
    }
}
