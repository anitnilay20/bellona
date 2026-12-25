//! Scale, faked (handoff 5.3: press 0.96, menus from 0.94, drag 0.98, drop 1.04).
//!
//! GPUI scales glyphs and SVGs but not a box, so here a box "scales" by moving its
//! edges: each edge moves `(1 - s) / 2` of the box's size. The margin takes up what
//! the box gives (or lends back when `s > 1`), so nothing around it moves, and the
//! padding gives the same room back, so the content stays where it was. Text keeps
//! its size; at these scales that is a pixel or two.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui_kit::{IntoElement, SharedString, Styled, canvas, px};

/// Clickables on press: buttons, icon buttons, rail buttons, sidebar rows, chips,
/// menu items.
pub const PRESS: f32 = 0.96;
/// A menu as it opens; it grows to 1 from the corner it opened from.
pub const MENU_FROM: f32 = 0.94;
/// A board card left behind while it is dragged.
pub const DRAGGED: f32 = 0.98;

/// How far each edge moves, in px (x, y), to draw a `w` × `h` box at scale `s`.
/// Positive is inward.
pub fn shift(s: f32, w: f32, h: f32) -> (f32, f32) {
    ((1.0 - s) * w / 2.0, (1.0 - s) * h / 2.0)
}

/// A box to scale: its size, its padding, and how its size is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Width and height, px. A guess is fine: it only sets how far the edges move.
    pub size: (f32, f32),
    /// Padding: left, right, top, bottom.
    pub pad: [f32; 4],
    /// The width is set (`w`), not taken from the content or the parent.
    pub fixed_w: bool,
    /// The height is set (`h`), not taken from the content.
    pub fixed_h: bool,
    /// The width comes from the parent (`w_full`): it goes back to `auto`, so the
    /// margins can take their room.
    pub stretch: bool,
}

impl Shape {
    /// A box sized by its content and padding.
    pub fn padded(size: (f32, f32), pad: [f32; 4]) -> Self {
        Self {
            size,
            pad,
            fixed_w: false,
            fixed_h: false,
            stretch: false,
        }
    }

    /// A box with a set width and height (an icon button).
    pub fn fixed(w: f32, h: f32) -> Self {
        Self {
            size: (w, h),
            pad: [0.0; 4],
            fixed_w: true,
            fixed_h: true,
            stretch: false,
        }
    }

    /// The height is set (`h`).
    pub fn fixed_h(mut self) -> Self {
        self.fixed_h = true;
        self
    }

    /// The width comes from the parent (`w_full`).
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }
}

/// Draws `el`, shaped like `shape`, at scale `s`: the edges move in (or out), the
/// margins take up the difference, and the content stays put. Use it in an
/// `active` style for the press, or straight on the element while it animates.
pub fn apply<S: Styled>(el: S, shape: &Shape, s: f32) -> S {
    let (w, h) = shape.size;
    let (dx, dy) = shift(s, w, h);
    let [l, r, t, b] = shape.pad;
    // Shrinking can't take more than the padding has, or the content would move.
    let dx = if shape.fixed_w { dx } else { dx.min(l.min(r)) };
    let dy = if shape.fixed_h { dy } else { dy.min(t.min(b)) };
    let el = el.ml(px(dx)).mr(px(dx)).mt(px(dy)).mb(px(dy));
    let el = if shape.fixed_w {
        el.w(px(w - 2.0 * dx))
    } else {
        let el = if shape.stretch { el.w_auto() } else { el };
        el.pl(px(l - dx)).pr(px(r - dx))
    };
    if shape.fixed_h {
        el.h(px(h - 2.0 * dy))
    } else {
        el.pt(px(t - dy)).pb(px(b - dy))
    }
}

thread_local! {
    /// Each measured element's size last frame, by key.
    static SIZES: RefCell<HashMap<SharedString, (f32, f32)>> = Default::default();
}

/// An invisible child that remembers its parent's size under `key`, for
/// [`last_size`] next frame. The parent should be `relative` or positioned.
pub fn measure(key: impl Into<SharedString>) -> impl IntoElement {
    let key = key.into();
    canvas(
        move |bounds, _, _| {
            let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            SIZES.with(|s| s.borrow_mut().insert(key, size));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The size [`measure`] saw for `key` last frame.
pub fn last_size(key: &str) -> Option<(f32, f32)> {
    SIZES.with(|s| s.borrow().get(key).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_moves_each_edge_two_percent() {
        let (dx, dy) = shift(PRESS, 100.0, 32.0);
        assert!((dx - 2.0).abs() < 1e-4 && (dy - 0.64).abs() < 1e-4);
    }

    #[test]
    fn growing_moves_the_edges_out() {
        let (dx, dy) = shift(1.04, 200.0, 50.0);
        assert!((dx + 4.0).abs() < 1e-4 && (dy + 1.0).abs() < 1e-4);
    }

    #[test]
    fn full_size_changes_nothing() {
        assert_eq!(shift(1.0, 120.0, 40.0), (0.0, 0.0));
    }
}
