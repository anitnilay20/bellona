//! The keyboard focus ring for Bellona's own focusable parts (handoff 2.3): a 2 px
//! outline in `accent-text` (the theme's `ring`), 2 px outside the element.
//!
//! The ring is the wrapper's own border, so it needs no overlay: the wrapper adds a
//! 2 px border and a 2 px gap around the element and pulls itself back by the same
//! 4 px, so the element keeps its size and place. Shown only for keyboard focus
//! (`focus_visible`), never after a click.

use gpui_kit::component::Theme;
use gpui_kit::{App, InteractiveElement, Pixels, Styled, px, transparent_black};

/// Ring width.
pub const WIDTH: f32 = 2.0;
/// Gap between the element and the ring.
pub const OFFSET: f32 = 2.0;

/// Wraps a focusable element (it must `track_focus`) in the focus ring. `radius` is
/// the element's own corner radius; the ring follows it at the offset.
pub fn focus_ring<E: InteractiveElement + Styled>(el: E, radius: Pixels, cx: &App) -> E {
    let ring = Theme::global(cx).ring;
    let out = px(WIDTH + OFFSET);
    el.m(-out)
        .p(px(OFFSET))
        .border(px(WIDTH))
        .border_color(transparent_black())
        .rounded(radius + out)
        .focus_visible(move |s| s.border_color(ring))
}
