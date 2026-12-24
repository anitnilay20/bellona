//! Every clickable in Bellona shows a pointer, lights up on hover and dips
//! when pressed. [`Pressable`] adds that to any element with an id, reading
//! the colours from the current theme.
//!
//! The colours live in a thread-local that the app refreshes whenever it
//! applies a theme ([`set_theme`]): hover and active styles are built while
//! an element is created, where no `App` is at hand.

use std::cell::Cell;

use gpui_kit::component::Theme;
use gpui_kit::{Hsla, InteractiveElement, StatefulInteractiveElement, Styled, hsla};

#[derive(Clone, Copy)]
struct Tokens {
    hover: Hsla,
    press: Hsla,
    sfg: Hsla,
    mfg: Hsla,
}

thread_local! {
    static TOKENS: Cell<Tokens> = const {
        Cell::new(Tokens {
            hover: hsla(240.0 / 360.0, 0.06, 0.18, 1.0),
            press: hsla(240.0 / 360.0, 0.06, 0.22, 1.0),
            sfg: hsla(240.0 / 360.0, 0.05, 0.73, 1.0),
            mfg: hsla(240.0 / 360.0, 0.04, 0.54, 1.0),
        })
    };
}

/// Takes the hover and press colours from `theme`. Call after every theme change.
pub fn set_theme(theme: &Theme) {
    let hover = theme.accent;
    let press = hover.blend(theme.foreground.opacity(0.08));
    // `sfg` sits halfway between the text and muted colours in every theme.
    let mfg = theme.muted_foreground;
    let sfg = mfg.blend(theme.foreground.opacity(0.5));
    TOKENS.with(|t| {
        t.set(Tokens {
            hover,
            press,
            sfg,
            mfg,
        })
    });
}

/// The secondary text colour (`sfg`), for ghost button labels.
pub fn secondary_fg() -> Hsla {
    TOKENS.with(|t| t.get().sfg)
}

/// The muted text colour (`mfg`), for icon buttons.
pub fn muted_fg() -> Hsla {
    TOKENS.with(|t| t.get().mfg)
}

/// The hover fill clickables use now (`s3`).
pub fn hover_bg() -> Hsla {
    TOKENS.with(|t| t.get().hover)
}

/// The pressed fill clickables use now.
pub fn press_bg() -> Hsla {
    TOKENS.with(|t| t.get().press)
}

/// Pointer, hover and press for clickables.
pub trait Pressable: InteractiveElement + StatefulInteractiveElement + Styled + Sized {
    /// Pointer cursor, the hover fill and the pressed fill.
    fn pressable(self) -> Self {
        let (hover, press) = (hover_bg(), press_bg());
        self.cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
    }

    /// Pointer cursor and the pressed fill, for an element that already has
    /// its own hover style.
    fn press(self) -> Self {
        let press = press_bg();
        self.cursor_pointer()
            .active(move |s| s.bg(press).opacity(0.92))
    }
}

impl<E: InteractiveElement + StatefulInteractiveElement + Styled + Sized> Pressable for E {}

/// An eased hover for a component: the fill to paint now, easing between
/// `rest` and `hover` over `T_FAST`, plus the listener to hang on the
/// element's `on_hover`. `rest` of `None` is the hover colour faded out.
/// Under reduce motion the fill changes at once.
pub fn eased_hover(
    id: &gpui_kit::ElementId,
    rest: Option<Hsla>,
    hover: Hsla,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> (
    Hsla,
    impl Fn(&bool, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) {
    let key = |name: &'static str| {
        gpui_kit::ElementId::NamedChild(std::sync::Arc::new(id.clone()), name.into())
    };
    let state = window.use_keyed_state(key("hovered"), cx, |_, _| false);
    let hovered = *state.read(cx);
    let rest = rest.unwrap_or(hover.opacity(0.0));
    let fill = gpui_kit::base::transition(
        key("hover-fill"),
        if hovered { hover } else { rest },
        gpui_kit::base::motion::Transition::new(crate::motion::T_FAST).ease(crate::motion::ease),
        window,
        cx,
    );
    let listener = move |on: &bool, _: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
        let on = *on;
        state.update(cx, |v, cx| {
            if *v != on {
                *v = on;
                cx.notify();
            }
        });
    };
    (fill, listener)
}
