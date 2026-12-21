//! The Command Center over the design's fixtures, with the scenario picker and the
//! Simulate button. No real agents run.
//!
//! ```text
//! cargo run -p orchestrator-ui --features fixtures --example command_center -- [quiet|normal|busy|fire | --gallery]
//!     [--view map|board|map_board|feed|roster] [--map tabletop|flat] [--game off|light|full]
//!     [--density calm|standard|detailed] [--needs rail|strip|floating] [--input dock|cmdk|side]
//!     [--screen inbox | quest:<id> | coordinator:<id> | worker:<coordinator>/<worker>]
//! ```
//!
//! The flags set this run's settings only; nothing is saved.

use orchestrator_ui::orchestrator_core::fixtures::Scenario;
use orchestrator_ui::settings::{
    Choice as _, Density, Gamification, InputPlacement, MapStyle, NeedsPlacement, View,
    update_settings,
};

/// `--screen`'s value as a screen.
fn screen() -> orchestrator_ui::Screen {
    use orchestrator_ui::Screen;
    let Some(value) = flag("--screen") else {
        return Screen::Home;
    };
    match value.split_once(':') {
        Some(("quest", id)) => Screen::Quest(id.into()),
        Some(("coordinator", id)) => Screen::Coordinator(id.into()),
        Some(("worker", path)) => match path.split_once('/') {
            Some((c, w)) => Screen::Worker {
                coordinator: c.into(),
                worker: w.into(),
            },
            None => Screen::Home,
        },
        _ if value == "inbox" => Screen::Inbox,
        _ => Screen::Home,
    }
}

/// The value after `--name`.
fn flag(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let gallery = std::env::args().any(|a| a == "--gallery");
    let scenario = match std::env::args().nth(1).as_deref() {
        Some("quiet") => Scenario::Quiet,
        Some("busy") => Scenario::Busy,
        Some("fire") => Scenario::Fire,
        _ => Scenario::Normal,
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            orchestrator_ui::init(orchestrator_ui::Options::new("Command Center"), cx);
            update_settings(cx, |s| {
                if let Some(v) = flag("--view").and_then(|k| View::from_key(&k)) {
                    s.view = v;
                }
                if let Some(v) = flag("--map").and_then(|k| MapStyle::from_key(&k)) {
                    s.map_style = v;
                }
                if let Some(v) = flag("--game").and_then(|k| Gamification::from_key(&k)) {
                    s.gamification = v;
                }
                if let Some(v) = flag("--density").and_then(|k| Density::from_key(&k)) {
                    s.density = v;
                }
                if let Some(v) = flag("--needs").and_then(|k| NeedsPlacement::from_key(&k)) {
                    s.needs_placement = v;
                }
                if let Some(v) = flag("--input").and_then(|k| InputPlacement::from_key(&k)) {
                    s.input = v;
                }
            });
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            cx.activate(true);
            if gallery {
                orchestrator_ui::gallery::open_gallery_window(cx);
            } else {
                orchestrator_ui::open_fixtures_window_at(scenario, screen(), cx);
            }
        });
}
