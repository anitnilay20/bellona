use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeConfig, ThemeRegistry, ThemeSet};
use gpui_kit::{App, Pixels, SharedString, px, rgb};

pub const DEFAULT_THEME_NAME: &str = "Bellona Dark";
pub const ISLAND_GAP: Pixels = px(8.0);

#[derive(Clone, Copy)]
pub struct ThemePreset {
    pub name: &'static str,
    pub mode_label: &'static str,
    pub bg_hex: u32,
    pub surface_hex: u32,
    pub fg_hex: u32,
    pub primary_hex: u32,
    pub accent_hex: u32,
    pub json: &'static str,
}

impl ThemePreset {
    pub fn swatches(self) -> [gpui_kit::Rgba; 4] {
        [
            rgb(self.bg_hex),
            rgb(self.surface_hex),
            rgb(self.primary_hex),
            rgb(self.accent_hex),
        ]
    }
}

pub const BUILTIN_THEMES: &[ThemePreset] = &[
    ThemePreset {
        name: "Bellona Dark",
        mode_label: "Dark",
        bg_hex: 0x141416,
        surface_hex: 0x222226,
        fg_hex: 0xededf0,
        primary_hex: 0x9b6dff,
        accent_hex: 0x56e0c8,
        json: include_str!("../../themes/bellona-dark.json"),
    },
    ThemePreset {
        name: "Bellona Graphite",
        mode_label: "Dark",
        bg_hex: 0x121413,
        surface_hex: 0x212422,
        fg_hex: 0xecece8,
        primary_hex: 0x9b6dff,
        accent_hex: 0x56e0c8,
        json: include_str!("../../themes/bellona-graphite.json"),
    },
    ThemePreset {
        name: "Bellona Slate",
        mode_label: "Dark",
        bg_hex: 0x0f1217,
        surface_hex: 0x1c222b,
        fg_hex: 0xe8ecf2,
        primary_hex: 0x9b6dff,
        accent_hex: 0x56e0c8,
        json: include_str!("../../themes/bellona-slate.json"),
    },
    ThemePreset {
        name: "Bellona Light",
        mode_label: "Light",
        bg_hex: 0xf5f5f3,
        surface_hex: 0xffffff,
        fg_hex: 0x1d1d1b,
        primary_hex: 0x7c4de8,
        accent_hex: 0x0e8f78,
        json: include_str!("../../themes/bellona-light.json"),
    },
    ThemePreset {
        name: "Catppuccin Mocha",
        mode_label: "Dark",
        bg_hex: 0x1e1e2e,
        surface_hex: 0x313244,
        fg_hex: 0xcdd6f4,
        primary_hex: 0xcba6f7,
        accent_hex: 0x89b4fa,
        json: include_str!("../../themes/catppuccin-mocha.json"),
    },
    ThemePreset {
        name: "Catppuccin Latte",
        mode_label: "Light",
        bg_hex: 0xeff1f5,
        surface_hex: 0xdce0e8,
        fg_hex: 0x4c4f69,
        primary_hex: 0x8839ef,
        accent_hex: 0x1e66f5,
        json: include_str!("../../themes/catppuccin-latte.json"),
    },
    ThemePreset {
        name: "Material Dark",
        mode_label: "Dark",
        bg_hex: 0x121212,
        surface_hex: 0x242424,
        fg_hex: 0xeeffff,
        primary_hex: 0x82aaff,
        accent_hex: 0xc3e88d,
        json: include_str!("../../themes/material-dark.json"),
    },
    ThemePreset {
        name: "Tokyo Night",
        mode_label: "Dark",
        bg_hex: 0x1a1b26,
        surface_hex: 0x24283b,
        fg_hex: 0xc0caf5,
        primary_hex: 0x7aa2f7,
        accent_hex: 0x9ece6a,
        json: include_str!("../../themes/tokyo-night.json"),
    },
];

/// Initializes `gpui-kit`'s global `Theme` from `themes/bellona-dark.json`
/// and watches `./themes` for optional live JSON theme overrides.
pub fn init(cx: &mut App) {
    let _ = apply_theme_by_name(DEFAULT_THEME_NAME, cx);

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

/// Applies a built-in preset or registered `ThemeRegistry` theme by name and refreshes windows.
pub fn apply_theme_by_name(name: &str, cx: &mut App) -> bool {
    if let Some(preset) = BUILTIN_THEMES.iter().find(|p| p.name == name)
        && let Ok(set) = serde_json::from_str::<ThemeSet>(preset.json)
        && let Some(cfg) = set.themes.into_iter().next()
    {
        apply_theme(&Rc::new(cfg), cx);
        cx.refresh_windows();
        return true;
    }
    let key = SharedString::from(name.to_string());
    if let Some(cfg) = ThemeRegistry::global(cx).themes().get(&key).cloned() {
        apply_theme(&cfg, cx);
        cx.refresh_windows();
        return true;
    }
    false
}

/// Applies any `gpui-kit` `ThemeConfig` JSON theme onto the active global `Theme`.
pub fn apply_theme(cfg: &Rc<ThemeConfig>, cx: &mut App) {
    let (ui_font, code_font) = crate::fonts::chosen(cx);
    Theme::change(cfg.mode, None, cx);
    Theme::update(cx, |current| {
        current.apply_config(cfg);
        current.font_family = ui_font;
        current.mono_font_family = code_font;
        current.scrollbar_mode = ScrollbarMode::Hover;
    });
    bellona_components::press::set_theme(Theme::global(cx));
}
