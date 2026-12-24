//! Bellona's own fonts: Inter for the interface and JetBrains Mono for code,
//! paths and logs, bundled with the app. Fira Sans and Fira Code ship too and
//! can be picked in Appearance. All four are under the SIL Open Font License
//! 1.1; the licenses sit beside the files in `assets/fonts`.
//!
//! A font named in settings is used only when the machine has it: GPUI
//! panics on the first line it lays out in a family it cannot find, so a
//! typo or an uninstalled font falls back to the bundled one.

use std::borrow::Cow;

use gpui_kit::{App, SharedString, font};

use crate::settings::SettingsStore;

/// The interface font Bellona ships with.
pub const UI_FONT: &str = "Inter";
/// The code font Bellona ships with.
pub const CODE_FONT: &str = "JetBrains Mono";
/// The other bundled interface font, selectable in Appearance.
pub const ALT_UI_FONT: &str = "Fira Sans";
/// The other bundled code font, selectable in Appearance.
pub const ALT_CODE_FONT: &str = "Fira Code";
/// The platform's own interface font.
pub const SYSTEM_UI_FONT: &str = ".SystemUIFont";
/// The platform's own code font.
pub const SYSTEM_CODE_FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

/// A family nothing installs: what it resolves to is the text system's
/// stand-in for a missing family.
const MISSING: &str = "bellona-font-that-is-not-installed";

/// Adds the bundled fonts to the text system. Call once, before any text is laid out.
pub fn register(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraSans-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraSans-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraSans-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraSans-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraCode-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraCode-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraCode-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/FiraCode-Bold.ttf")),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("Could not load Bellona's fonts: {err}");
    }
}

/// The interface and code fonts to use now: the ones chosen in settings when
/// the machine has them, else the bundled ones.
pub fn chosen(cx: &App) -> (SharedString, SharedString) {
    let settings = cx.try_global::<SettingsStore>().map(|s| &s.settings);
    let ui = settings.and_then(|s| s.ui_font.as_deref());
    let code = settings.and_then(|s| s.code_font.as_deref());
    (pick(cx, ui, UI_FONT), pick(cx, code, CODE_FONT))
}

fn pick(cx: &App, wanted: Option<&str>, bundled: &'static str) -> SharedString {
    match wanted.map(str::trim) {
        Some(name) if name == SYSTEM_UI_FONT => SYSTEM_UI_FONT.into(),
        Some(name) if !name.is_empty() && installed(cx, name) => name.to_string().into(),
        _ => bundled.into(),
    }
}

/// Whether `family` is on this machine or bundled. A family that is not
/// installed resolves to the same stand-in a made-up one does.
pub fn installed(cx: &App, family: &str) -> bool {
    let text = cx.text_system();
    text.resolve_font(&font(family)) != text.resolve_font(&font(MISSING))
}

/// Puts the chosen fonts on the current theme and redraws.
pub fn apply(cx: &mut App) {
    let (ui, code) = chosen(cx);
    gpui_kit::component::Theme::update(cx, |theme| {
        theme.font_family = ui;
        theme.mono_font_family = code;
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bundled_fonts_are_real_font_files() {
        for bytes in [
            &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..],
            &include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..],
            &include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")[..],
            &include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf")[..],
            &include_bytes!("../assets/fonts/FiraSans-Regular.ttf")[..],
            &include_bytes!("../assets/fonts/FiraSans-Bold.ttf")[..],
            &include_bytes!("../assets/fonts/FiraCode-Regular.ttf")[..],
            &include_bytes!("../assets/fonts/FiraCode-Bold.ttf")[..],
        ] {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "a TrueType file");
            assert!(bytes.len() > 100_000);
        }
    }
}
