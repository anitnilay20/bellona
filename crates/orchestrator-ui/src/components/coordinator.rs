//! Coordinators and workers (spec §4 worker unit, §5.1 node):
//!
//! - [`CoordinatorAvatar`]: a square with an identity border and initial (cards, rows).
//! - [`CoordinatorNode`]: the 40 px squircle with its emote badge and label pill (map).
//! - [`WorkerUnit`]: the 10 px status square with the agent's inner dot.
//!
//! Identity colors only mark identity (border, initial, the agent dot); status is shown by
//! fills and rings from theme tokens.

use bellona_components::Pressable;
use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Emote, Token},
    model::{Coordinator, Snapshot, UnixSecs, Worker, WorkerStatus},
    text,
};

use super::{Gates, Handler, agent_color, color, identity, theme, tip};

fn initial(id: &str) -> String {
    id.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default()
}

#[derive(IntoElement)]
pub struct CoordinatorAvatar {
    id: String,
    size: Pixels,
}

impl CoordinatorAvatar {
    pub fn new(id: impl Into<String>, size: Pixels) -> Self {
        Self {
            id: id.into(),
            size,
        }
    }
}

impl RenderOnce for CoordinatorAvatar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let accent = identity(&self.id, &theme);
        div()
            .id(SharedString::from(format!("avatar-{}", self.id)))
            .flex_none()
            .size(self.size)
            .rounded(self.size * 0.3)
            .border_1()
            .border_color(accent)
            .bg(theme.muted)
            .flex()
            .items_center()
            .justify_center()
            .text_size(self.size * 0.55)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(accent)
            .tooltip(tip(self.id.clone()))
            .child(initial(&self.id))
    }
}

/// Overshoots a little before settling: the pop.
fn ease_out_back(t: f32) -> f32 {
    let (c1, c3) = (1.70158_f32, 2.70158_f32);
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

#[derive(IntoElement)]
pub struct CoordinatorNode {
    id: String,
    label: String,
    emote: Emote,
    level_tip: Option<String>,
    selected: bool,
    gates: Gates,
    label_gap: Pixels,
    on_click: Option<Handler>,
    /// Any of its workers is running (its ring glows).
    running: bool,
    level: u32,
}

thread_local! {
    /// The level each coordinator showed last, and how many level-ups played.
    static LEVELS: std::cell::RefCell<std::collections::HashMap<String, (u32, u32)>> =
        Default::default();
}

/// How many level-ups `id` has had since it first showed (a new one plays the halo).
fn level_ups(id: &str, level: u32) -> u32 {
    LEVELS.with(|l| {
        let mut l = l.borrow_mut();
        let e = l.entry(id.to_string()).or_insert((level, 0));
        if level > e.0 {
            e.1 += 1;
        }
        e.0 = level;
        e.1
    })
}

impl CoordinatorNode {
    pub fn new(s: &Snapshot, c: &Coordinator, now: UnixSecs, gates: Gates) -> Self {
        Self {
            id: c.id.clone(),
            label: text::coordinator_label(c, gates.levels),
            emote: derive::emote(s, c, now),
            level_tip: gates
                .levels
                .then(|| format!("{}\n{}", text::level_text(c), text::XP_DEFINITION)),
            selected: false,
            gates,
            label_gap: px(4.),
            on_click: None,
            running: c
                .workers
                .iter()
                .any(|w| derive::effective_status(s, c, w) == WorkerStatus::Running),
            level: c.level as u32,
        }
    }

    /// Replaces the label text (the map's short label when zoomed out).
    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.label = text.into();
        self
    }

    /// Space between the squircle and its label (the map clears the worker ring).
    pub fn label_gap(mut self, gap: Pixels) -> Self {
        self.label_gap = gap;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }
}

impl RenderOnce for CoordinatorNode {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let ambient = bellona_components::motion::ambient(window, cx);
        let ups = level_ups(&self.id, self.level);
        let accent = identity(&self.id, &theme);
        let badge_fill = self
            .emote
            .fill()
            .map(|t| color(t, &theme))
            .unwrap_or(theme.popover);
        let badge_text = match self.emote.fill() {
            Some(_) => theme.background,
            None => theme.foreground,
        };
        // Pops follow the gamification gate; the spec's loops only need motion allowed
        // and the window in front.
        let motion = self.gates.motion && ambient;
        let needs_you = self.emote == Emote::NeedsYou;
        let badge = if self.gates.glyphs {
            div()
                .size(px(17.))
                .rounded_full()
                .bg(badge_fill)
                .border_1()
                .border_color(theme.background)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(badge_text)
                .child(self.emote.glyph())
                .into_any_element()
        } else {
            // Off: the same priority as a plain dot.
            div()
                .absolute()
                .top(px(-3.))
                .right(px(-3.))
                .size(px(8.))
                .rounded_full()
                .bg(match self.emote.fill() {
                    Some(t) => color(t, &theme),
                    None => color(Token::MutedForeground, &theme),
                })
                .into_any_element()
        };
        // The badge pops once when the emote changes; the needs-you marker then bobs
        // 3 px every 3.6 s until it is answered. Other marks stand still.
        let badge = if ambient && self.gates.glyphs {
            let pop = div().child(badge);
            let pop = if !motion {
                pop.into_any_element()
            } else {
                pop.with_animation(
                    SharedString::from(format!("pop-{}-{}", self.id, self.emote.glyph())),
                    Animation::new(Duration::from_millis(500)).with_easing(ease_out_back),
                    |el, d| el.opacity(d.clamp(0.0, 1.0)).mt(px((1.0 - d) * 4.0)),
                )
                .into_any_element()
            };
            let holder = div().absolute().right(px(-6.)).top(px(-6.)).child(pop);
            if needs_you {
                holder
                    .with_animation(
                        SharedString::from(format!("bob-{}", self.id)),
                        Animation::new(Duration::from_millis(3600)).repeat(),
                        |el, d| {
                            let k = bellona_components::motion::ease_in_out(
                                1.0 - (2.0 * d - 1.0).abs(),
                            );
                            el.top(px(-6. - 3.0 * k))
                        },
                    )
                    .into_any_element()
            } else {
                holder.into_any_element()
            }
        } else if self.gates.glyphs {
            div()
                .absolute()
                .top(px(-6.))
                .right(px(-6.))
                .child(badge)
                .into_any_element()
        } else {
            badge
        };
        let ok = color(Token::Ok, &theme);
        let glow = ambient && self.running && !self.selected;
        let halo = (ups > 0 && self.gates.levels)
            .then(|| {
                bellona_components::motion::halo(
                    SharedString::from(format!("halo-{}-{ups}", self.id)),
                    theme.ring,
                    cx,
                )
            })
            .flatten();
        v_flex()
            .id(SharedString::from(format!("node-{}", self.id)))
            .items_center()
            .gap(self.label_gap)
            .when_some(self.on_click, |el, f| {
                el.pressable().on_click(move |_, w, cx| f(w, cx))
            })
            .tooltip(tip(text::emote_label(self.emote)))
            .child(
                div()
                    .id(SharedString::from(format!("node-tile-{}", self.id)))
                    .relative()
                    // Hover lifts the piece 5 px.
                    .hover(|s| s.top(px(-5.)))
                    .size(px(40.))
                    .rounded(px(13.))
                    .bg(if self.selected {
                        theme.popover
                    } else {
                        theme.muted
                    })
                    .map(|el| {
                        if self.selected {
                            el.border_2().border_color(accent)
                        } else {
                            el.border_1().border_color(theme.border)
                        }
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(initial(&self.id))
                    .child(badge)
                    .children(halo)
                    .map(|el| {
                        if glow {
                            // Running: the ring glows mint, softly, every 3.2 s.
                            el.with_animation(
                                SharedString::from(format!("glow-{}", self.id)),
                                Animation::new(Duration::from_millis(3200)).repeat(),
                                move |el, d| {
                                    let k = bellona_components::motion::ease_in_out(
                                        1.0 - (2.0 * d - 1.0).abs(),
                                    );
                                    el.border_1().border_color(ok.opacity(0.25 + 0.5 * k))
                                },
                            )
                            .into_any_element()
                        } else {
                            el.into_any_element()
                        }
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("node-label-{}", self.id)))
                    .px_2()
                    .py(px(1.))
                    .rounded(px(8.))
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .whitespace_nowrap()
                    .child(self.label)
                    .when_some(self.level_tip, |el, t| el.tooltip(tip(t))),
            )
    }
}

#[derive(IntoElement)]
pub struct WorkerUnit {
    id: SharedString,
    running: bool,
    /// Where it stands among its neighbours: offsets its breathing.
    index: usize,
    fill: Token,
    ring: Option<Token>,
    agent: String,
    tooltip: String,
}

impl WorkerUnit {
    pub fn new(s: &Snapshot, c: &Coordinator, w: &Worker) -> Self {
        let status = derive::effective_status(s, c, w);
        let style = derive::unit_style(status);
        Self {
            id: format!("unit-{}-{}", c.id, w.slug).into(),
            running: status == WorkerStatus::Running && s.workspace.paused.is_none(),
            index: c.workers.iter().position(|x| x.slug == w.slug).unwrap_or(0),
            fill: style.fill,
            ring: style.ring,
            agent: w.agent.clone(),
            tooltip: text::worker_tooltip(s, c, w),
        }
    }
}

impl RenderOnce for WorkerUnit {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let breathe = self.running && bellona_components::motion::ambient(window, cx);
        // Neighbours breathe 0.5 s and 1.1 s apart.
        let shift = [0.0, 0.5, 1.1][self.index % 3] / 3.4;
        let anim_id = SharedString::from(format!("{}-breathe", self.id));
        let unit = div()
            .id(self.id)
            .flex_none()
            .size(px(10.))
            .rounded(px(3.))
            .bg(color(self.fill, &theme))
            .when_some(self.ring, |el, ring| {
                el.border_1().border_color(color(ring, &theme))
            })
            .flex()
            .items_center()
            .justify_center()
            .tooltip(tip(self.tooltip))
            .child(
                div()
                    .size(px(3.))
                    .rounded_full()
                    .bg(agent_color(&self.agent, &theme)),
            );
        if !breathe {
            return unit.into_any_element();
        }
        // Running: 1 → 1.16 → 1 in size and 1 → 0.78 → 1 in opacity, 3.4 s, about its
        // centre (negative margins keep its place).
        unit.with_animation(
            anim_id,
            Animation::new(Duration::from_millis(3400)).repeat(),
            move |el, d| {
                let t = (d + shift).fract();
                let k = bellona_components::motion::ease_in_out(1.0 - (2.0 * t - 1.0).abs());
                let grow = 10.0 * 0.16 * k;
                el.size(px(10.0 + grow))
                    .m(px(-grow / 2.0))
                    .opacity(1.0 - 0.22 * k)
            },
        )
        .into_any_element()
    }
}

/// A row of a coordinator's units, for rosters and cards.
pub fn units(s: &Snapshot, c: &Coordinator) -> Div {
    h_flex()
        .gap(px(3.))
        .flex_wrap()
        .children(c.workers.iter().map(|w| WorkerUnit::new(s, c, w)))
}
