use gpui_kit::{Rgba, rgb};
use std::sync::{OnceLock, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeId {
    BellonaDark,
    CatppuccinMocha,
    MaterialDark,
}

impl ThemeId {
    pub fn all() -> &'static [ThemeId] {
        &[
            ThemeId::BellonaDark,
            ThemeId::CatppuccinMocha,
            ThemeId::MaterialDark,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::BellonaDark => "Bellona Dark",
            ThemeId::CatppuccinMocha => "Catppuccin Mocha",
            ThemeId::MaterialDark => "Material Dark",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeId::BellonaDark => ThemeId::CatppuccinMocha,
            ThemeId::CatppuccinMocha => ThemeId::MaterialDark,
            ThemeId::MaterialDark => ThemeId::BellonaDark,
        }
    }

    pub fn palette(self) -> ThemePalette {
        match self {
            ThemeId::BellonaDark => ThemePalette {
                bg_frame: rgb(0x09090b),
                bg_base: rgb(0x121215),
                bg_sidebar: rgb(0x141417),
                bg_card: rgb(0x19191d),
                bg_elevated: rgb(0x212127),
                bg_hover: rgb(0x1e1e24),
                border_subtle: rgb(0x222228),
                border_card: rgb(0x2b2b33),
                text_primary: rgb(0xf4f4f5),
                text_secondary: rgb(0xa1a1aa),
                text_muted: rgb(0x71717a),
                text_dim: rgb(0x52525b),
                signal_crimson: rgb(0xb8405e),
                signal_crimson_fg: rgb(0xf43f5e),
                signal_crimson_bg: rgb(0x331b22),
                signal_green: rgb(0x4ade80),
                signal_green_bg: rgb(0x16291e),
                signal_amber: rgb(0xfbbf24),
                accent_blue: rgb(0x60a5fa),
            },
            ThemeId::CatppuccinMocha => ThemePalette {
                bg_frame: rgb(0x11111b),
                bg_base: rgb(0x1e1e2e),
                bg_sidebar: rgb(0x181825),
                bg_card: rgb(0x24273a),
                bg_elevated: rgb(0x313244),
                bg_hover: rgb(0x2a2b3d),
                border_subtle: rgb(0x313244),
                border_card: rgb(0x45475a),
                text_primary: rgb(0xcdd6f4),
                text_secondary: rgb(0xbac2de),
                text_muted: rgb(0xa6adc8),
                text_dim: rgb(0x6c7086),
                signal_crimson: rgb(0xf38ba8),
                signal_crimson_fg: rgb(0xf38ba8),
                signal_crimson_bg: rgb(0x38212d),
                signal_green: rgb(0xa6e3a1),
                signal_green_bg: rgb(0x1f3327),
                signal_amber: rgb(0xf9e2af),
                accent_blue: rgb(0x89b4fa),
            },
            ThemeId::MaterialDark => ThemePalette {
                bg_frame: rgb(0x0f111a),
                bg_base: rgb(0x141724),
                bg_sidebar: rgb(0x121521),
                bg_card: rgb(0x1b1f30),
                bg_elevated: rgb(0x252a40),
                bg_hover: rgb(0x21263a),
                border_subtle: rgb(0x262b40),
                border_card: rgb(0x323954),
                text_primary: rgb(0xeeffff),
                text_secondary: rgb(0xb2ccd6),
                text_muted: rgb(0x717cb4),
                text_dim: rgb(0x4b5278),
                signal_crimson: rgb(0xf07178),
                signal_crimson_fg: rgb(0xff5370),
                signal_crimson_bg: rgb(0x381d28),
                signal_green: rgb(0xc3e88d),
                signal_green_bg: rgb(0x1e3325),
                signal_amber: rgb(0xffcb6b),
                accent_blue: rgb(0x82aaff),
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg_frame: Rgba,
    pub bg_base: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_card: Rgba,
    pub bg_elevated: Rgba,
    pub bg_hover: Rgba,
    pub border_subtle: Rgba,
    pub border_card: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_dim: Rgba,
    pub signal_crimson: Rgba,
    pub signal_crimson_fg: Rgba,
    pub signal_crimson_bg: Rgba,
    pub signal_green: Rgba,
    pub signal_green_bg: Rgba,
    pub signal_amber: Rgba,
    pub accent_blue: Rgba,
}

static ACTIVE_THEME: OnceLock<RwLock<ThemeId>> = OnceLock::new();

fn theme_lock() -> &'static RwLock<ThemeId> {
    ACTIVE_THEME.get_or_init(|| RwLock::new(ThemeId::BellonaDark))
}

pub fn active_theme() -> ThemeId {
    *theme_lock().read().unwrap()
}

pub fn set_theme(id: ThemeId) {
    *theme_lock().write().unwrap() = id;
}

pub fn palette() -> ThemePalette {
    active_theme().palette()
}
