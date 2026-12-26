//! Where each piece stands this frame ([`Anchor`]), for bubbles and plan tags, and the
//! spotlight drawn on the table: a breathing accent ring around the subject, a solid
//! accent line from the tower to it, and a plan's routes (dashed and flowing toward the
//! Mate until Go, then solid).

use std::collections::HashMap;
use std::f32::consts::TAU;

use bellona_components::motion;
use gpui_kit::*;

use super::dashes;
use crate::command_center::bubbles::Rect;
use crate::command_center::plan::Route;
use crate::command_center::spotlight::Focus;

/// A piece on the map this frame, in pixels from the map's top left.
#[derive(Clone, Copy, Debug)]
pub(in crate::command_center) struct Anchor {
    /// The piece's box: bubbles keep off it and point at it.
    pub piece: Rect,
    /// Where lines meet it on the table.
    pub ground: (f32, f32),
    /// The ring's radii around its base.
    pub ring: (f32, f32),
}

/// The spotlight ring breathes 1 → 1.08 and back over 3.4 s; dashes move one period
/// every 2.8 s.
const RING_SECS: f32 = 3.4;
const FLOW_SECS: f32 = 2.8;
/// A plan's dashes: 2 on, 7 off.
const DASH: (f32, f32) = (2.0, 7.0);

/// What the spotlight canvas paints.
struct Spot {
    rings: Vec<((f32, f32), (f32, f32))>,
    lines: Vec<((f32, f32), (f32, f32))>,
    routes: Vec<Route>,
}

/// The spotlight under the pieces. `moving`: the ring breathes and dashes flow (off
/// under reduce motion, while paused or in the background).
pub(in crate::command_center) fn spotlight_canvas(
    focus: &Focus,
    routes: Vec<Route>,
    anchors: &HashMap<String, Anchor>,
    accent: Hsla,
    moving: bool,
) -> Option<AnyElement> {
    let tower = anchors.get("orchestrator").map(|a| a.ground);
    let spot = Spot {
        rings: focus
            .ring
            .iter()
            .filter_map(|c| anchors.get(c).map(|a| (a.ground, a.ring)))
            .collect(),
        lines: focus
            .line
            .iter()
            .filter_map(|c| Some((tower?, anchors.get(c)?.ground)))
            .collect(),
        routes,
    };
    if spot.rings.is_empty() && spot.lines.is_empty() && spot.routes.is_empty() {
        return None;
    }
    Some(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let o = bounds.origin;
                let at = |p: (f32, f32)| o + point(px(p.0), px(p.1));
                let t = motion::clock();
                let breath = if moving {
                    let d = (t / RING_SECS).fract();
                    motion::ease_in_out(1.0 - (2.0 * d - 1.0).abs())
                } else {
                    0.0
                };
                let phase = if moving { (t / FLOW_SECS).fract() } else { 0.0 };
                let stroke =
                    |a: (f32, f32), b: (f32, f32), w: f32, c: Hsla, window: &mut Window| {
                        let mut builder = PathBuilder::stroke(px(w));
                        builder.move_to(at(a));
                        builder.line_to(at(b));
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, c);
                        }
                    };
                for (a, b) in &spot.lines {
                    stroke(*a, *b, 1.5, accent, window);
                }
                for r in &spot.routes {
                    if r.dashed {
                        let pieces = if moving {
                            dashes(r.from, r.to, DASH.0, DASH.1, phase.max(0.001))
                        } else {
                            dashes(r.from, r.to, DASH.0, DASH.1, 0.001)
                        };
                        for (a, b) in pieces {
                            stroke(a, b, 2.0, accent, window);
                        }
                    } else {
                        stroke(r.from, r.to, 1.5, accent.opacity(0.6), window);
                    }
                }
                for (c, (rx, ry)) in &spot.rings {
                    let k = 1.0 + 0.08 * breath;
                    let mut builder = PathBuilder::stroke(px(1.5));
                    let pts: Vec<_> = (0..40)
                        .map(|i| {
                            let a = TAU * i as f32 / 40.0;
                            at((c.0 + rx * k * a.cos(), c.1 + ry * k * a.sin()))
                        })
                        .collect();
                    builder.add_polygon(&pts, true);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, accent.opacity(1.0 - 0.4 * breath));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
        .into_any_element(),
    )
}

/// A piece that dims while something else is lit: to 30 % over `t-base` (each time what's
/// lit changes), back at once.
pub(in crate::command_center) fn dim<E>(el: E, id: &str, focus: &Focus, cx: &App) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !focus.dims(id) {
        return el.into_any_element();
    }
    if !motion::allowed(cx) {
        return el.opacity(0.3).into_any_element();
    }
    el.with_animation(
        SharedString::from(format!("dim-{id}-{}", focus.key())),
        Animation::new(motion::T_BASE),
        |el, d| el.opacity(1.0 - 0.7 * motion::e_out(d)),
    )
    .into_any_element()
}

impl crate::command_center::CommandCenter {
    /// Makes a piece reachable by Tab: Enter or Space opens its drawer (a second time,
    /// closes it), and keyboard focus shows a 2 px ring.
    pub(in crate::command_center) fn piece_keys(
        &mut self,
        el: Stateful<Div>,
        who: crate::command_center::Who,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = self
            .map
            .piece_focus
            .entry(who.key())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let ring = gpui_kit::component::Theme::global(cx).ring;
        el.track_focus(&focus)
            .rounded(px(10.))
            .focus_visible(move |s| s.border_2().border_color(ring))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.toggle_drawer(who.clone(), window, cx);
                }
            }))
    }
}
