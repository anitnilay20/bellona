use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeRegistry, ThemeSet};
use gpui_kit::{App, SharedString};

pub const DEFAULT_THEME_NAME: &str = "Bellona Dark";
const BELLONA_DARK_JSON: &str = include_str!("../../themes/bellona-dark.json");

/// Initializes `gpui-kit`'s global `Theme` from `themes/bellona-dark.json`
/// and watches `./themes` for optional live JSON theme overrides.
pub fn init(cx: &mut App) {
    if let Ok(set) = serde_json::from_str::<ThemeSet>(BELLONA_DARK_JSON)
        && let Some(cfg) = set.themes.into_iter().next()
    {
        apply_theme(&Rc::new(cfg), cx);
    }

    let themes_dir = PathBuf::from("./themes");
    if themes_dir.is_dir() {
        let watch_name = SharedString::from(DEFAULT_THEME_NAME);
        if let Err(err) = ThemeRegistry::watch_dir(themes_dir, cx, move |cx| {
            if let Some(cfg) = ThemeRegistry::global(cx).themes().get(&watch_name).cloned() {
                apply_theme(&cfg, cx);
            }
        }) {
            eprintln!("Failed to watch themes directory: {err}");
        }
    }
}

/// Applies any `gpui-kit` `ThemeConfig` JSON theme onto the active global `Theme`.
pub fn apply_theme(cfg: &Rc<ThemeConfig>, cx: &mut App) {
    Theme::change(cfg.mode, None, cx);
    Theme::update(cx, |current| current.apply_config(cfg));
}
