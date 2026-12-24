//! The first paint (handoff 6.2): the product icon, 112 px and centred, plays Launch
//! once, then the splash fades away over the app. A click dismisses it early. Not
//! shown under reduce motion.

use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use crate::logo::BellonaLogo;

/// How long the splash holds: the logo's Launch.
const HOLD: Duration = Duration::from_millis(2200);
/// Then it fades out over this long.
const FADE: Duration = Duration::from_millis(360);

pub struct Splash {
    logo: Entity<BellonaLogo>,
    started: Instant,
    done: bool,
}

impl Splash {
    /// A splash for this window, or `None` under reduce motion. Fire
    /// [`crate::logo::launch`] as it opens so its logo plays Launch.
    pub fn new(window: &mut Window, cx: &mut App) -> Option<Entity<Self>> {
        if !crate::motion::allowed(cx) {
            return None;
        }
        Some(cx.new(|cx| Self {
            logo: cx.new(|cx| BellonaLogo::new(px(112.), window, cx)),
            started: Instant::now(),
            done: false,
        }))
    }
}

impl Render for Splash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let age = self.started.elapsed();
        if self.done || age >= HOLD + FADE {
            self.done = true;
            return div().into_any_element();
        }
        window.request_animation_frame();
        let opacity = match age.checked_sub(HOLD) {
            Some(t) => 1.0 - crate::motion::e_out(t.as_secs_f32() / FADE.as_secs_f32()),
            None => 1.0,
        };
        div()
            .id("splash")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background)
            .opacity(opacity)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.done = true;
                    cx.notify();
                }),
            )
            .child(self.logo.clone())
            .into_any_element()
    }
}
