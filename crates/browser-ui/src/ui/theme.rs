//! Applies the theme setting to GPUI and to web pages' `prefers-color-scheme`.

use browser_core::settings::ThemeChoice;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

pub fn apply(choice: ThemeChoice, window: &mut Window, cx: &mut App) {
    match choice {
        ThemeChoice::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    window.refresh();
}

pub fn web_theme(choice: ThemeChoice) -> wry::Theme {
    match choice {
        ThemeChoice::System => wry::Theme::Auto,
        ThemeChoice::Light => wry::Theme::Light,
        ThemeChoice::Dark => wry::Theme::Dark,
    }
}
