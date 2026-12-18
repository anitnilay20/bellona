//! Terminal colors from the app's GPUI Kit theme.

use alacritty_terminal::vte::ansi::Rgb;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use terminal_core::Palette;

/// The ANSI colors of the built-in dark or light palette (tuned for contrast), with the
/// theme's background, foreground and caret, so the terminal sits in the app's look.
pub fn palette(cx: &App) -> Palette {
    let theme = cx.theme();
    let base = if theme.is_dark() {
        Palette::dark()
    } else {
        Palette::light()
    };
    Palette {
        foreground: rgb(theme.foreground),
        background: rgb(theme.background),
        cursor: rgb(theme.caret),
        ..base
    }
}

pub fn rgb(color: Hsla) -> Rgb {
    let c = color.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    Rgb {
        r: byte(c.r),
        g: byte(c.g),
        b: byte(c.b),
    }
}

pub fn hsla(color: Rgb) -> Hsla {
    Rgba {
        r: color.r as f32 / 255.,
        g: color.g as f32 / 255.,
        b: color.b as f32 / 255.,
        a: 1.,
    }
    .into()
}
