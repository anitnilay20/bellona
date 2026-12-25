//! Bellona's motion system: the timing tokens, easings and small helpers every
//! screen shares, so things settle the same way everywhere.
//!
//! Every helper here honours the OS "reduce motion" setting (GPUI's
//! `App::reduce_motion`, which gpui-kit fills from the system at start):
//! with it on, a transition lands on its target at once and a loop stands
//! still.

use std::time::Duration;

use gpui_kit::{App, Window};

/// Hover, press, toggles, colour changes.
pub const T_FAST: Duration = Duration::from_millis(140);
/// Menus, rows, panels, small entrances.
pub const T_BASE: Duration = Duration::from_millis(260);
/// Cards, dock, lanes.
pub const T_ARRIVE: Duration = Duration::from_millis(440);
/// Menus open a little quicker than `T_BASE`.
pub const T_MENU: Duration = Duration::from_millis(160);

/// `cubic-bezier(.22, 1, .36, 1)`: the default ease-out.
pub fn e_out(t: f32) -> f32 {
    bezier(0.22, 1.0, 0.36, 1.0, t)
}

/// `cubic-bezier(.3, 1.18, .5, 1)`: a soft spring for arrivals only. Its
/// overshoot stays under 2 %.
pub fn e_spring(t: f32) -> f32 {
    bezier(0.3, 1.18, 0.5, 1.0, t)
}

/// `cubic-bezier(.5, 0, .2, 1)`: the logo's launch and barrel roll.
pub fn e_launch(t: f32) -> f32 {
    bezier(0.5, 0.0, 0.2, 1.0, t)
}

/// Plain CSS `ease`, for hover colour changes.
pub fn ease(t: f32) -> f32 {
    bezier(0.25, 0.1, 0.25, 1.0, t)
}

/// Smooth in-and-out, for breathing loops.
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A CSS cubic-bezier timing function: solves x(s) = t for s, returns y(s).
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t == 0.0 || t == 1.0 {
        return t;
    }
    let curve = |a: f32, b: f32, s: f32| {
        let inv = 1.0 - s;
        3.0 * inv * inv * s * a + 3.0 * inv * s * s * b + s * s * s
    };
    let slope = |a: f32, b: f32, s: f32| {
        let inv = 1.0 - s;
        3.0 * inv * inv * a + 6.0 * inv * s * (b - a) + 3.0 * s * s * (1.0 - b)
    };
    let mut s = t;
    for _ in 0..8 {
        let dx = curve(x1, x2, s) - t;
        if dx.abs() < 1e-5 {
            return curve(y1, y2, s);
        }
        let d = slope(x1, x2, s);
        if d.abs() < 1e-6 {
            break;
        }
        s = (s - dx / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        s = (lo + hi) / 2.0;
        if curve(x1, x2, s) < t {
            lo = s;
        } else {
            hi = s;
        }
    }
    curve(y1, y2, s)
}

/// Whether motion is allowed now: the OS setting is off.
pub fn allowed(cx: &App) -> bool {
    !cx.reduce_motion()
}

/// Whether an ambient loop may run: motion is allowed and the window is the
/// one in front. Loops stop while the window is unfocused or hidden.
pub fn ambient(window: &Window, cx: &App) -> bool {
    allowed(cx) && window.is_window_active()
}

/// A loop's phase in `[0, 1)` for a `period`, offset by `offset`, from a
/// clock that only moves while the app is running. Asks for the next frame
/// so the loop keeps going; callers check [`ambient`] first.
pub fn phase(window: &mut Window, period: Duration, offset: Duration) -> f32 {
    window.request_animation_frame();
    let now = clock();
    let p = period.as_secs_f32().max(0.001);
    ((now + offset.as_secs_f32()) / p).fract()
}

/// Seconds since the first call: a steady clock for loops.
pub fn clock() -> f32 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// Progress in `[0, 1]` of a one-shot that started at `started` (from
/// [`clock`]) and lasts `length`; asks for frames until it is done. Under
/// reduce motion it is done at once.
pub fn once(window: &mut Window, cx: &App, started: f32, length: Duration) -> f32 {
    if !allowed(cx) {
        return 1.0;
    }
    let t = ((clock() - started) / length.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
    if t < 1.0 {
        window.request_animation_frame();
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_start_at_zero_and_land_on_one() {
        for f in [e_out, e_spring, e_launch, ease, ease_in_out] {
            assert!(f(0.0).abs() < 1e-4);
            assert!((f(1.0) - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn the_spring_overshoots_barely() {
        let peak = (0..=200)
            .map(|i| e_spring(i as f32 / 200.0))
            .fold(0.0, f32::max);
        assert!(peak > 1.0 && peak < 1.03, "peak {peak}");
    }

    #[test]
    fn ease_out_is_ahead_of_linear() {
        assert!(e_out(0.3) > 0.5);
    }
}

/// Fades `el` in while it rises `rise` px over `length`, after `delay`, with
/// `ease`. Plays once per `id`; a new id plays it again (a screen change, a
/// new card). Under reduce motion it simply appears.
/// A small element appearing (a legend, an empty state, a chips row, a drop slot):
/// fades in and rises 8 px over `t-base` with `e-out` (handoff 5.3). Instant under
/// reduce motion.
pub fn appear<E>(el: E, id: impl Into<gpui_kit::ElementId>, cx: &App) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + 'static,
{
    arrive(el, id, 8.0, T_BASE, Duration::ZERO, e_out, cx)
}

/// A highlight appearing in place: fades in over `t-base`, no movement.
pub fn fade<E>(el: E, id: impl Into<gpui_kit::ElementId>, cx: &App) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + 'static,
{
    arrive(el, id, 0.0, T_BASE, Duration::ZERO, e_out, cx)
}

pub fn arrive<E>(
    el: E,
    id: impl Into<gpui_kit::ElementId>,
    rise: f32,
    length: Duration,
    delay: Duration,
    ease: fn(f32) -> f32,
    cx: &App,
) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + 'static,
{
    move_in(el, id, (0.0, rise), length, delay, ease, cx)
}

/// Fades `el` in while it slides `from` px (x, y) back to its place.
pub fn move_in<E>(
    el: E,
    id: impl Into<gpui_kit::ElementId>,
    from: (f32, f32),
    length: Duration,
    delay: Duration,
    ease: fn(f32) -> f32,
    cx: &App,
) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + 'static,
{
    use gpui_kit::{Animation, AnimationExt as _, IntoElement as _, px};
    if !allowed(cx) {
        return el.into_any_element();
    }
    let total = length + delay;
    let lead = delay.as_secs_f32() / total.as_secs_f32().max(0.001);
    el.with_animation(id, Animation::new(total), move |el, delta| {
        let p = if delta <= lead {
            0.0
        } else {
            ((delta - lead) / (1.0 - lead)).clamp(0.0, 1.0)
        };
        let e = ease(p);
        el.relative()
            .left(px(from.0 * (1.0 - e)))
            .top(px(from.1 * (1.0 - e)))
            .opacity(e.clamp(0.0, 1.0))
    })
    .into_any_element()
}

/// A view's frame clock for ambient loops: asks for a redraw about 20 times
/// a second while a loop is on screen, instead of every display frame, so a
/// slow breathing dot does not redraw the window at 60 or 120 fps.
#[derive(Default)]
pub struct Ticker {
    pending: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Ticker {
    /// Redraws `view` in about 50 ms, unless a redraw is already on its way.
    pub fn tick<V: 'static>(&self, window: &Window, cx: &mut gpui_kit::Context<V>) {
        if !ambient(window, cx) || self.pending.replace(true) {
            return;
        }
        let pending = self.pending.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            pending.set(false);
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}

/// "Agent is thinking": three 6 px dots, each rising 3 px and brightening in
/// turn, on a 1.8 s loop 0.2 s apart. Used instead of a spinner in chats.
/// Under reduce motion the dots stand still.
pub fn thinking_dots(
    id: impl Into<gpui_kit::SharedString>,
    color: gpui_kit::Hsla,
    cx: &App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        Animation, AnimationExt as _, IntoElement as _, ParentElement as _, Styled as _, div, px,
    };
    let id: gpui_kit::SharedString = id.into();
    let still = !allowed(cx);
    div()
        .flex()
        .items_end()
        .gap(px(4.0))
        .h(px(12.0))
        .children((0..3).map(move |i| {
            let dot = div().size(px(6.0)).rounded_full().bg(color.opacity(0.45));
            if still {
                return dot.into_any_element();
            }
            dot.with_animation(
                gpui_kit::SharedString::from(format!("{id}-{i}")),
                Animation::new(Duration::from_millis(1800)).repeat(),
                move |el, delta| {
                    let t = delta * 1.8 - 0.2 * i as f32;
                    let k = if (0.0..0.6).contains(&t) {
                        (std::f32::consts::PI * t / 0.6).sin()
                    } else {
                        0.0
                    };
                    el.relative()
                        .top(px(-3.0 * k))
                        .bg(color.opacity(0.45 + 0.55 * k))
                },
            )
            .into_any_element()
        }))
        .into_any_element()
}

/// A menu opening: fades in and grows from 0.94 to full size, 160 ms, `e_out`, from
/// the corner it opened from (the top when it drops down, the bottom when it opens
/// upward). GPUI can't scale a box, so the surface grows instead: the content pulls
/// its far edges in by the missing 6 % (negative margins, from its size last frame),
/// so the popover around it starts smaller and grows to fit, while the content stays
/// where it lands and fades in. No exit delay: a closed menu is simply gone.
pub fn menu<E>(
    el: E,
    id: impl Into<gpui_kit::ElementId>,
    upward: bool,
    cx: &App,
) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + gpui_kit::ParentElement + 'static,
{
    use gpui_kit::{Animation, AnimationExt as _, IntoElement as _, px};
    if !allowed(cx) {
        return el.into_any_element();
    }
    let id: gpui_kit::ElementId = id.into();
    let key = gpui_kit::SharedString::from(format!("menu-{id}"));
    let size = crate::scale::last_size(&key);
    el.child(crate::scale::measure(key))
        .with_animation(id, Animation::new(T_MENU), move |el, d| {
            let e = e_out(d);
            let el = el.opacity(e.clamp(0.0, 1.0));
            let Some((w, h)) = size else {
                return el;
            };
            let s = crate::scale::MENU_FROM + (1.0 - crate::scale::MENU_FROM) * e;
            let (gx, gy) = ((1.0 - s) * w, (1.0 - s) * h);
            let el = el.mr(px(-gx));
            if upward {
                el.mt(px(-gy))
            } else {
                el.mb(px(-gy))
            }
        })
        .into_any_element()
}

thread_local! {
    /// Each rolling count's (shown value, previous value, change number).
    static ROLLS: std::cell::RefCell<std::collections::HashMap<String, (String, String, u64)>> =
        Default::default();
}

/// A number that rolls when it changes: the old value rolls up and out, the
/// new one rolls in from below, `T_BASE`, `e_out`, no colour flash. `key`
/// names the count (one per place it shows); `line` is the text's line
/// height. Under reduce motion, or the first time, it simply shows.
pub fn rolling_count(
    key: &str,
    value: impl ToString,
    line: gpui_kit::Pixels,
    cx: &App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        Animation, AnimationExt as _, IntoElement as _, ParentElement as _, Styled as _, div, px,
    };
    let value = value.to_string();
    let (prev, generation) = ROLLS.with(|r| {
        let mut r = r.borrow_mut();
        let entry = r
            .entry(key.to_string())
            .or_insert_with(|| (value.clone(), value.clone(), 0));
        if entry.0 != value {
            entry.1 = std::mem::replace(&mut entry.0, value.clone());
            entry.2 += 1;
        }
        (entry.1.clone(), entry.2)
    });
    if generation == 0 || !allowed(cx) {
        return div().child(value).into_any_element();
    }
    let h = f32::from(line);
    div()
        .relative()
        .h(line)
        .overflow_hidden()
        .child(div().relative().child(value).with_animation(
            gpui_kit::SharedString::from(format!("roll-in-{key}-{generation}")),
            Animation::new(T_BASE),
            move |el, d| el.top(px(h * (1.0 - e_out(d)))),
        ))
        .child(div().absolute().left_0().child(prev).with_animation(
            gpui_kit::SharedString::from(format!("roll-out-{key}-{generation}")),
            Animation::new(T_BASE),
            move |el, d| {
                let e = e_out(d);
                el.top(px(-h * e)).opacity(1.0 - e)
            },
        ))
        .into_any_element()
}

/// A running worker's dot: breathes 1 → 1.16 → 1 in size and 1 → 0.78 → 1 in
/// opacity over 3.4 s, ease-in-out, starting `offset` into the loop (so
/// neighbours do not pulse together). It sits in a box 1.16× its size so the
/// layout never moves. Still while ambient loops may not run.
pub fn breathing_dot(
    id: impl Into<gpui_kit::ElementId>,
    color: gpui_kit::Hsla,
    size: gpui_kit::Pixels,
    offset: Duration,
    window: &Window,
    cx: &App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        Animation, AnimationExt as _, IntoElement as _, ParentElement as _, Styled as _, div, px,
    };
    let s = f32::from(size);
    let frame = div()
        .flex_none()
        .size(px(s * 1.16))
        .flex()
        .items_center()
        .justify_center();
    let dot = div().size(size).rounded_full().bg(color);
    if !ambient(window, cx) {
        return frame.child(dot).into_any_element();
    }
    let period = 3.4f32;
    let shift = offset.as_secs_f32() / period;
    frame
        .child(dot.with_animation(
            id,
            Animation::new(Duration::from_secs_f32(period)).repeat(),
            move |el, d| {
                let t = (d + shift).fract();
                let k = ease_in_out(1.0 - (2.0 * t - 1.0).abs());
                el.size(px(s * (1.0 + 0.16 * k))).opacity(1.0 - 0.22 * k)
            },
        ))
        .into_any_element()
}

/// A slow float: `el` rises `amp` px and settles back over `period`,
/// ease-in-out, starting `offset` into the loop. The needs-you marker bobs
/// (3 px, 3.6 s) and the map plate floats (5 px, 7 s). Still while ambient
/// loops may not run.
pub fn float<E>(
    el: E,
    id: impl Into<gpui_kit::ElementId>,
    amp: f32,
    period: Duration,
    offset: Duration,
    window: &Window,
    cx: &App,
) -> gpui_kit::AnyElement
where
    E: gpui_kit::IntoElement + gpui_kit::Styled + 'static,
{
    use gpui_kit::{Animation, AnimationExt as _, IntoElement as _, px};
    if !ambient(window, cx) {
        return el.into_any_element();
    }
    let shift = offset.as_secs_f32() / period.as_secs_f32().max(0.001);
    el.with_animation(id, Animation::new(period).repeat(), move |el, d| {
        let t = (d + shift).fract();
        let k = ease_in_out(1.0 - (2.0 * t - 1.0).abs());
        el.relative().top(px(-amp * k))
    })
    .into_any_element()
}

/// A loading placeholder bar: a `base` bar a lighter band crosses left to
/// right every 2.4 s, linear. Under reduce motion the band is gone.
pub fn shimmer(
    id: impl Into<gpui_kit::ElementId>,
    width: gpui_kit::DefiniteLength,
    height: gpui_kit::Pixels,
    base: gpui_kit::Hsla,
    band: gpui_kit::Hsla,
    cx: &App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        Animation, AnimationExt as _, IntoElement as _, ParentElement as _, Styled as _, div,
        linear_color_stop, linear_gradient, relative,
    };
    let bar = div()
        .relative()
        .overflow_hidden()
        .w(width)
        .h(height)
        .rounded(height / 2.0)
        .bg(base);
    if !allowed(cx) {
        return bar.into_any_element();
    }
    let clear = band.opacity(0.0);
    let glow = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(0.4))
        .flex()
        .child(div().flex_1().h_full().bg(linear_gradient(
            90.,
            linear_color_stop(clear, 0.),
            linear_color_stop(band, 1.),
        )))
        .child(div().flex_1().h_full().bg(linear_gradient(
            90.,
            linear_color_stop(band, 0.),
            linear_color_stop(clear, 1.),
        )))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(2400)).repeat(),
            |el, d| el.left(relative(-0.4 + 1.4 * d)),
        );
    bar.child(glow).into_any_element()
}

/// A level-up halo: one ring grows 0 → 18 px out from its parent's edge
/// while fading from 50 % to nothing, 1.2 s, ease-out. Plays once per `id`.
/// Put it as a child of a `relative()` parent the size of the piece.
pub fn halo(
    id: impl Into<gpui_kit::ElementId>,
    color: gpui_kit::Hsla,
    cx: &App,
) -> Option<gpui_kit::AnyElement> {
    use gpui_kit::{Animation, AnimationExt as _, IntoElement as _, Styled as _, div, px};
    if !allowed(cx) {
        return None;
    }
    Some(
        div()
            .absolute()
            .rounded_full()
            .border_2()
            .with_animation(
                id,
                Animation::new(Duration::from_millis(1200)),
                move |el, d| {
                    let e = e_out(d);
                    let g = px(-18.0 * e);
                    el.top(g)
                        .left(g)
                        .right(g)
                        .bottom(g)
                        .border_color(color.opacity(0.5 * (1.0 - e)))
                },
            )
            .into_any_element(),
    )
}

/// "Merged": a check mark draws itself once (500 ms, `e_out`) on a disc of
/// `tint`, in `color`, `size` across. Plays once per `id`; under reduce
/// motion it is drawn at once.
pub fn check_draw(
    id: impl Into<gpui_kit::ElementId>,
    color: gpui_kit::Hsla,
    tint: gpui_kit::Hsla,
    size: gpui_kit::Pixels,
    cx: &App,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        Animation, AnimationExt as _, IntoElement as _, ParentElement as _, Styled as _, canvas,
        div,
    };
    let s = f32::from(size);
    let mark = move |progress: f32| {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let o = bounds.origin;
                let p = |x: f32, y: f32| {
                    gpui_kit::point(o.x + gpui_kit::px(x * s), o.y + gpui_kit::px(y * s))
                };
                // The check: down-right to the elbow, then up-right; the first
                // leg is about a third of the length.
                let a = (0.28, 0.52);
                let b = (0.44, 0.68);
                let c = (0.74, 0.36);
                let first = 0.36;
                let mut path = gpui_kit::PathBuilder::stroke(gpui_kit::px((s * 0.11).max(1.5)));
                path.move_to(p(a.0, a.1));
                if progress <= first {
                    let k = progress / first;
                    path.line_to(p(a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k));
                } else {
                    let k = (progress - first) / (1.0 - first);
                    path.line_to(p(b.0, b.1));
                    path.line_to(p(b.0 + (c.0 - b.0) * k, b.1 + (c.1 - b.1) * k));
                }
                if progress > 0.0
                    && let Ok(path) = path.build()
                {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full()
    };
    let disc = div().flex_none().size(size).rounded_full().bg(tint);
    if !allowed(cx) {
        return disc.child(mark(1.0)).into_any_element();
    }
    div()
        .flex_none()
        .size(size)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(500)),
            move |el, d| {
                el.child(
                    div()
                        .size_full()
                        .rounded_full()
                        .bg(tint)
                        .child(mark(e_out(d))),
                )
            },
        )
        .into_any_element()
}

/// Wraps a [`Popover`](gpui_kit::component::popover::Popover)'s content
/// builder so the menu plays [`menu`] each time it opens.
pub fn menu_content<F, E>(
    id: &'static str,
    upward: bool,
    content: F,
) -> impl Fn(
    &mut gpui_kit::component::popover::PopoverState,
    &mut Window,
    &mut gpui_kit::Context<gpui_kit::component::popover::PopoverState>,
) -> gpui_kit::AnyElement
+ 'static
where
    F: Fn(
            &mut gpui_kit::component::popover::PopoverState,
            &mut Window,
            &mut gpui_kit::Context<gpui_kit::component::popover::PopoverState>,
        ) -> E
        + 'static,
    E: gpui_kit::IntoElement,
{
    use gpui_kit::{ParentElement as _, div};
    move |state, window, cx| {
        let el = content(state, window, cx);
        menu(div().child(el), id, upward, cx)
    }
}
