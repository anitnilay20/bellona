//! The setup screens' sizes and surfaces (spec: radii island 16 · panel 14 · card 13 ·
//! control 10 · pill 8 · badge 6), on top of the app theme so Latte works too.

use gpui_kit::component::Theme;
use gpui_kit::*;
use orchestrator_core::derive::Token;
use orchestrator_ui::components::color;

pub const R_ISLAND: f32 = 16.;
pub const R_PANEL: f32 = 14.;
pub const R_CARD: f32 = 13.;
pub const R_CONTROL: f32 = 10.;
pub const R_PILL: f32 = 8.;
pub const R_BADGE: f32 = 6.;

/// Dark text on an identity colour (monograms, pieces).
pub const ON_IDENTITY: u32 = 0x08080a;

pub fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn ok(theme: &Theme) -> Hsla {
    color(Token::Ok, theme)
}
pub fn warn(theme: &Theme) -> Hsla {
    color(Token::Warn, theme)
}
pub fn bad(theme: &Theme) -> Hsla {
    color(Token::Bad, theme)
}
pub fn info(theme: &Theme) -> Hsla {
    color(Token::Info, theme)
}

/// The tinted fill behind a status colour: the theme's own dark tint when it has one
/// (Bellona Dark), else the colour at low opacity.
pub fn tint(base: Hsla, vivid: Hsla, theme: &Theme) -> Hsla {
    let dark_theme = theme.background.l < 0.5;
    if dark_theme && base.l < 0.3 && base.s > 0.05 {
        base
    } else {
        vivid.opacity(0.14)
    }
}

pub fn ok_bg(theme: &Theme) -> Hsla {
    tint(theme.success, ok(theme), theme)
}
pub fn warn_bg(theme: &Theme) -> Hsla {
    tint(theme.warning, warn(theme), theme)
}
pub fn bad_bg(theme: &Theme) -> Hsla {
    tint(theme.danger, bad(theme), theme)
}
pub fn info_bg(theme: &Theme) -> Hsla {
    tint(theme.info, info(theme), theme)
}

/// A card: muted surface, border, card radius.
pub fn card(theme: &Theme) -> Div {
    div()
        .rounded(px(R_CARD))
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
}

/// A section title and its one-line explanation.
pub fn heading(title: impl Into<SharedString>, sub: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(title.into()),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(sub.into()),
        )
}

/// Muted small text.
pub fn note(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text.into())
}

/// Text in the mono font.
pub fn mono(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .child(text.into())
}

/// A keyboard hint chip (`esc`, `⏎`, `⌘O`).
pub fn kbd(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex_none()
        .px_1()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.border)
        .text_color(theme.muted_foreground)
        .text_size(px(10.))
        .child(text.into())
}

/// A small pill: tinted fill, coloured text.
pub fn pill(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .h(px(18.))
        .px_1p5()
        .flex()
        .items_center()
        .rounded(px(R_PILL))
        .bg(bg)
        .text_color(fg)
        .text_size(px(10.5))
        .whitespace_nowrap()
        .child(text.into())
}
