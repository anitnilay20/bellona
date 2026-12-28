//! The shared pieces every orchestrator screen is built from (spec §10 step 3): the health
//! line, the digest, the waiting-item card (compact and full), the quest card, the board's
//! post card, the
//! coordinator node and worker unit, the context header and the rule row.
//!
//! Each is a `RenderOnce` element built from the snapshot. The words come from
//! `orchestrator_core::text` and the colors from `orchestrator_core::derive` tokens, so
//! every screen says and shows the same thing. Callbacks are optional: without one, the
//! control is drawn but does nothing.

mod context_header;
mod coordinator;
mod digest;
mod health;
mod need_card;
mod post_card;
mod quest_card;
mod rule_row;

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{derive::Token, palette};

use crate::settings::{Density, Gamification, OrchestratorSettings};

pub use context_header::{ContextHeader, WorkerHeader};
pub use coordinator::{CoordinatorAvatar, CoordinatorNode, WorkerUnit, units};
pub use digest::DigestBar;
pub use health::HealthLine;
pub use need_card::{NeedCard, NeedCardMode};
pub use post_card::PostCard;
pub use quest_card::QuestCard;
pub use rule_row::RuleRow;

/// A click handler.
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
/// A handler that takes a switch's new state.
pub type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// A handler that takes an index (an option, a rule's new state…).
pub type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What the gamification level and density allow (spec §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gates {
    /// Emote glyphs (`!`, `⚠`, …); Off draws a plain dot.
    pub glyphs: bool,
    /// Lv badges, XP bars and the `boss` badge.
    pub levels: bool,
    /// Health / Stamina / Fuel bars.
    pub stats: bool,
    pub streak: bool,
    /// Idle motion and pops. Never while the system asks for reduced motion.
    pub motion: bool,
    /// Calm density hides secondary actions (Reply…).
    pub calm: bool,
    pub detailed: bool,
}

impl Gates {
    pub fn new(gamification: Gamification, density: Density, reduce_motion: bool) -> Self {
        let full = gamification == Gamification::Full;
        Self {
            glyphs: gamification != Gamification::Off,
            levels: full,
            stats: full,
            streak: gamification != Gamification::Off,
            motion: full && !reduce_motion,
            calm: density == Density::Calm,
            detailed: density == Density::Detailed,
        }
    }

    /// From the current settings and [`ReduceMotion`].
    pub fn get(cx: &App) -> Self {
        let s = OrchestratorSettings::get(cx);
        let reduce = cx.try_global::<ReduceMotion>().is_some_and(|r| r.0);
        Self::new(s.gamification, s.density, reduce)
    }
}

/// Set by the host from the system's "Reduce motion" setting; nothing animates while it
/// is on.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReduceMotion(pub bool);

impl Global for ReduceMotion {}

impl ReduceMotion {
    /// The system setting: macOS "Reduce motion" (false elsewhere).
    pub fn system() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self(
                objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .accessibilityDisplayShouldReduceMotion(),
            )
        }
        #[cfg(not(target_os = "macos"))]
        Self(false)
    }
}

/// A theme color for a design token.
pub fn color(token: Token, theme: &Theme) -> Hsla {
    match token {
        Token::Foreground => theme.foreground,
        Token::SidebarForeground => theme.sidebar_foreground,
        Token::MutedForeground => theme.muted_foreground,
        Token::Popover => theme.popover,
        Token::Border => theme.border,
        Token::Ok => status(theme.success, theme.success_foreground, theme),
        Token::OkBackground => status(theme.success, theme.success_foreground, theme).opacity(0.15),
        Token::Warn => status(theme.warning, theme.warning_foreground, theme),
        Token::Bad => status(theme.danger, theme.danger_foreground, theme),
        Token::Info => status(theme.info, theme.info_foreground, theme),
    }
}

/// A status color that reads as text and marks. Themes differ: in some the base color is
/// the vivid one and `*_foreground` is the text on it (white or black); in others (Bellona
/// Dark) the base is a see-through tint and `*_foreground` is the vivid one. Takes
/// whichever is colored, solid and stands out more from the background.
fn status(base: Hsla, foreground: Hsla, theme: &Theme) -> Hsla {
    let bg = theme.background.l;
    let stands_out = |c: Hsla| (c.l - bg).abs();
    let tint = base.a < 0.5;
    if foreground.s > 0.3 && (tint || stands_out(foreground) > stands_out(base)) {
        foreground
    } else {
        base
    }
}

fn palette_theme(theme: &Theme) -> palette::Theme {
    if theme.is_dark() {
        palette::Theme::Dark
    } else {
        palette::Theme::Latte
    }
}

/// A coordinator's identity color in the current theme (muted for unknown ids).
pub fn identity(id: &str, theme: &Theme) -> Hsla {
    palette::coordinator_color(id, palette_theme(theme))
        .map(|hex| rgb(hex).into())
        .unwrap_or(theme.muted_foreground)
}

/// An agent's identity color in the current theme.
pub fn agent_color(id: &str, theme: &Theme) -> Hsla {
    palette::agent_color(id, palette_theme(theme))
        .map(|hex| rgb(hex).into())
        .unwrap_or(theme.muted_foreground)
}

/// The one solid-yellow chip, "n waiting on you": the needs-you colour with dark
/// text on it, semibold. Every other status chip is tinted ([`pill`]).
pub fn waiting_chip(text: impl Into<SharedString>, theme: &Theme) -> Div {
    waiting_chip_with(text.into(), theme)
}

/// [`waiting_chip`] around any content (a rolling count and its words).
pub fn waiting_chip_with(content: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(24.))
        .px(px(9.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .bg(color(Token::Warn, theme))
        .text_color(rgb(0x1f1600))
        .child(content)
}

/// A status pill: tinted fill, colored text and a 7 px dot. Neutral tones use the
/// muted surface and no dot.
pub fn pill(text: impl Into<SharedString>, tone: Token, theme: &Theme) -> Div {
    pill_with(text.into(), tone, theme)
}

/// [`pill`] around any content (a rolling count and its words). Inline in a
/// row: 20 px tall, radius 8, 11 px text.
pub fn pill_with(content: impl IntoElement, tone: Token, theme: &Theme) -> Div {
    tinted(content, tone, theme)
        .gap(px(5.))
        .h(px(20.))
        .px(px(7.))
        .text_size(px(11.))
}

/// A status chip for a top bar or filter row: 24 px tall, radius 8, 12 px
/// medium text, tinted, with a 7 px dot.
pub fn status_chip_with(content: impl IntoElement, tone: Token, theme: &Theme) -> Div {
    tinted(content, tone, theme)
        .gap(px(6.))
        .h(px(24.))
        .px(px(9.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
}

/// The shared look of [`pill_with`] and [`status_chip_with`].
fn tinted(content: impl IntoElement, tone: Token, theme: &Theme) -> Div {
    let c = color(tone, theme);
    let neutral = matches!(
        tone,
        Token::Foreground | Token::SidebarForeground | Token::MutedForeground | Token::Border
    );
    div()
        .flex()
        .items_center()
        .when(!neutral, |el| {
            el.child(div().flex_none().size(px(7.)).rounded_full().bg(c))
        })
        .flex_none()
        .rounded(px(8.))
        .whitespace_nowrap()
        .text_color(c)
        .bg(if neutral {
            theme.muted
        } else {
            c.opacity(0.14)
        })
        .child(content)
}

/// A count that rolls when it changes, followed by its words: "3 waiting on you".
pub fn rolling_label(key: &str, n: usize, words: &str, cx: &App) -> Div {
    gpui_kit::component::h_flex()
        .gap(px(3.5))
        .items_center()
        .child(bellona_components::motion::rolling_count(
            key,
            n,
            px(16.),
            cx,
        ))
        .child(words.to_string())
}

/// A small mono chip on the muted surface (paths, branches, rule forms).
pub fn mono_chip(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .py(px(1.))
        .rounded(px(6.))
        .bg(theme.muted)
        .text_xs()
        .font_family(theme.mono_font_family.clone())
        .text_color(theme.muted_foreground)
        .whitespace_nowrap()
        .child(text.into())
}

/// A horizontal bar, `pct` filled (0–100).
pub fn bar(pct: u8, width: Pixels, fill: Hsla, theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(width)
        .h(px(4.))
        .rounded_full()
        .bg(theme.muted)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(fill)
                .w(width * (pct.min(100) as f32 / 100.)),
        )
}

pub(crate) fn theme(cx: &App) -> Theme {
    cx.theme().clone()
}

/// A tooltip builder for `.tooltip(…)` on a stateful div.
pub(crate) fn tip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}
