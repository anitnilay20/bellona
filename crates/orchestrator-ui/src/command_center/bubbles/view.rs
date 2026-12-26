//! Drawing the bubbles (§3, §6): each beside its speaker with a small tail pointing back,
//! fading in from its tail and out over `t-fast`; the Captain's halo while it speaks;
//! the user's sent message as a pill over the dock.

use std::collections::HashMap;
use std::time::Duration;

use bellona_components::DesignButton as _;
use bellona_components::{motion, scale};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::drawer::{DrawerTab, Who};
use super::super::map::Anchor;
use super::super::{CommandCenter, Screen};
use super::*;
use crate::components::{identity, tip};

/// The tail's size: base and depth.
const TAIL: (f32, f32) = (12.0, 7.0);

impl BubbleAction {
    fn label(&self) -> String {
        match self {
            Self::Go(_) => "Go".into(),
            Self::EditPlan(_) => "Edit plan".into(),
            Self::Undo => "Undo".into(),
            Self::OpenQuest(_) => "Open quest".into(),
            Self::OpenMate(c) => format!("Open {c}"),
            Self::SeeFeed(_) => "See its feed".into(),
            Self::Answer(_) => "Answer".into(),
            Self::OpenChat(Who::Bot { bot, .. }) => format!("{bot}'s chat"),
            Self::OpenChat(_) => "Open chat".into(),
        }
    }

    fn primary(&self) -> bool {
        matches!(self, Self::Go(_) | Self::Answer(_))
    }
}

/// A bubble's height before it's been measured.
fn estimate(b: &Bubble, w: f32) -> f32 {
    match b.look {
        Look::Thinking => 32.0,
        Look::Pill => PILL_H,
        Look::Card => {
            let per_line = ((w - 28.0) / 7.0).max(10.0);
            let lines = (b.text.chars().count() as f32 / per_line)
                .ceil()
                .clamp(1.0, 3.0);
            let header = if matches!(b.who, Who::Mate(_)) {
                18.0
            } else {
                0.0
            };
            24.0 + header + lines * 20.0 + 36.0
        }
    }
}

fn width(b: &Bubble) -> f32 {
    match (b.look, &b.who) {
        (Look::Thinking, _) => THINKING_W,
        (Look::Pill, Who::Bot { bot, .. }) => {
            (bot.chars().count() as f32 * 7.4 + b.text.chars().count() as f32 * 6.6 + 34.0)
                .min(320.0)
        }
        (Look::Pill, _) => 200.0,
        (Look::Card, Who::Captain) => CAPTAIN_W,
        (Look::Card, _) => MATE_W,
    }
}

/// The shift a bubble arrives from: 6 % of the way back toward its tail ("scale from
/// 0.94, origin at the tail"; GPUI can't scale a box, so it moves instead).
fn from_tail(side: Side, size: (f32, f32)) -> (f32, f32) {
    match side {
        Side::Above => (0.0, size.1 * 0.06),
        Side::Below => (0.0, -size.1 * 0.06),
        Side::Left => (size.0 * 0.06, 0.0),
        Side::Right => (-size.0 * 0.06, 0.0),
    }
}

impl CommandCenter {
    /// Places this frame's bubbles beside their speakers, clear of each other and of
    /// `avoid` (the decision card, the dock), inside `view`; draws them and the ones
    /// leaving; books a redraw for the next to time out.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::command_center) fn bubble_layer(
        &mut self,
        shown: Vec<Bubble>,
        anchors: &HashMap<String, Anchor>,
        view: Rect,
        avoid: Vec<Rect>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let clock = motion::clock();
        let mut taken = avoid;
        let mut placed: Vec<(Bubble, Placed)> = Vec::new();
        for b in shown {
            let Some(anchor) = anchors.get(&b.who.key()) else {
                continue;
            };
            let w = width(&b);
            let h = scale::last_size(&format!("bubble-{}", b.key))
                .map_or_else(|| estimate(&b, w), |s| s.1);
            let mate = b.who.mate().and_then(|m| anchors.get(m)).map(|a| a.piece);
            let order = order_for(&b.who, anchor.piece, mate);
            let p = place(anchor.piece, (w, h), &order, view, &taken);
            taken.push(p.rect);
            placed.push((b, p));
        }
        // What left since last frame fades out from where it was (t-fast).
        let fast = motion::T_FAST.as_secs_f32();
        let gone: Vec<(Bubble, Placed)> = self
            .bubbles
            .shown
            .iter()
            .filter(|(b, _)| !placed.iter().any(|(n, _)| n.key == b.key))
            .cloned()
            .collect();
        for (b, p) in gone {
            if motion::allowed(cx) {
                self.bubbles.leaving.push((b, p, clock));
            }
        }
        self.bubbles
            .leaving
            .retain(|(b, _, at)| clock - at < fast && !placed.iter().any(|(n, _)| n.key == b.key));
        if !self.bubbles.leaving.is_empty() {
            window.request_animation_frame();
        }
        self.bubbles.shown = placed.clone();
        self.book_bubble_tick(&placed, cx);

        let mut out: Vec<AnyElement> = Vec::new();
        // The Captain's halo: a loop while it has a bubble up, once for a note of its own.
        if let Some(tower) = anchors.get("orchestrator") {
            let captain: Vec<&Bubble> = placed
                .iter()
                .map(|(b, _)| b)
                .filter(|b| b.who == Who::Captain)
                .collect();
            if let Some(b) = captain.first() {
                out.push(halo(tower.piece, !b.halo_once, &b.key, theme, cx));
            }
        }
        let leaving: Vec<(Bubble, Placed, f32)> = self.bubbles.leaving.clone();
        for (b, p, at) in leaving {
            let o = 1.0 - ((clock - at) / fast).clamp(0.0, 1.0);
            out.push(
                self.bubble_el(&b, p, false, theme, cx)
                    .opacity(o)
                    .into_any_element(),
            );
        }
        for (b, p) in placed {
            let el = self.bubble_el(&b, p, true, theme, cx);
            out.push(el.into_any_element());
        }
        out
    }

    /// Books a redraw for when the next timed bubble should go.
    fn book_bubble_tick(&mut self, placed: &[(Bubble, Placed)], cx: &mut Context<Self>) {
        let next = placed
            .iter()
            .filter_map(|(b, _)| self.bubbles.expires(b))
            .fold(None, |m: Option<f32>, t| Some(m.map_or(t, |m| m.min(t))));
        let Some(next) = next else { return };
        if self.bubbles.tick_at.is_some_and(|t| t <= next) {
            return;
        }
        self.bubbles.tick_at = Some(next);
        let wait = (next - motion::clock()).max(0.05) + 0.05;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs_f32(wait))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.bubbles.tick_at = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// One bubble at its place: the surface, its tail, and (live ones) the arrival.
    fn bubble_el(
        &self,
        b: &Bubble,
        p: Placed,
        live: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = b.key.clone();
        let surface = match b.look {
            Look::Thinking => self.thinking_surface(b, theme, cx),
            Look::Pill => self.pill_surface(b, theme, cx),
            Look::Card => self
                .card_surface(b, theme, cx)
                .id(SharedString::from(format!("bubble-card-{}", b.key))),
        };
        let hover_key = key.clone();
        let inner = div()
            .id(SharedString::from(format!("bubble-{key}")))
            .relative()
            .w_full()
            .when(live, |el| {
                el.on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if *on {
                        this.bubbles.hovered = Some(hover_key.clone());
                    } else if this.bubbles.hovered.as_deref() == Some(hover_key.as_str()) {
                        this.bubbles.hovered = None;
                        this.bubbles.left.insert(hover_key.clone(), motion::clock());
                    } else {
                        return;
                    }
                    cx.notify();
                }))
            })
            .child(surface)
            .child(tail(p, theme))
            .child(scale::measure(format!("bubble-{key}")));
        let inner = if live {
            // In: fade and grow from its tail (t-arrive, e-spring).
            motion::move_in(
                inner,
                SharedString::from(format!("bubble-in-{key}")),
                from_tail(p.side, (p.rect.w, p.rect.h)),
                motion::T_ARRIVE,
                Duration::ZERO,
                motion::e_spring,
                cx,
            )
        } else {
            inner.into_any_element()
        };
        div()
            .absolute()
            .left(px(p.rect.x))
            .top(px(p.rect.y))
            .w(px(p.rect.w))
            // Clicks and scrolls on a bubble stay off the map.
            .occlude()
            .child(inner)
    }

    fn thinking_surface(&self, b: &Bubble, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let who = b.who.clone();
        div()
            .id(SharedString::from(format!("bubble-body-{}", b.key)))
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(16.))
            .bg(theme.popover)
            .shadow_lg()
            .cursor_pointer()
            .tooltip(tip("Thinking · click to open the conversation"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_drawer(who.clone(), Some(DrawerTab::Chat), window, cx)
            }))
            .child(motion::thinking_dots(
                format!("bubble-dots-{}", b.key),
                theme.muted_foreground,
                cx,
            ))
    }

    /// A Bot's one line: its name in mono, then a few words. Opens its chat.
    fn pill_surface(&self, b: &Bubble, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let who = b.who.clone();
        let name = match &b.who {
            Who::Bot { bot, .. } => bot.clone(),
            _ => String::new(),
        };
        h_flex()
            .id(SharedString::from(format!("bubble-body-{}", b.key)))
            .h(px(PILL_H))
            .px_2p5()
            .gap_1p5()
            .items_center()
            .rounded(px(PILL_H / 2.0))
            .bg(theme.popover)
            .shadow_lg()
            .text_size(px(12.))
            .whitespace_nowrap()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_drawer(who.clone(), Some(DrawerTab::Chat), window, cx)
            }))
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(b.text.clone()),
            )
    }

    /// Up to three lines (a Mate's start with its colour and name), then up to two
    /// actions, Open conversation and Dismiss.
    fn card_surface(&self, b: &Bubble, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let who = b.who.clone();
        let open_who = b.who.clone();
        let key = b.key.clone();
        let header = match &b.who {
            Who::Mate(id) => Some(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().size(px(9.)).rounded(px(2.)).bg(identity(id, theme)))
                    .child(id.clone()),
            ),
            _ => None,
        };
        let actions = b.actions.iter().take(2).enumerate().map(|(i, a)| {
            let action = a.clone();
            let button = Button::new(SharedString::from(format!("bubble-act-{key}-{i}")))
                .xsmall()
                .label(a.label())
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.bubble_action(action.clone(), window, cx)
                }));
            if a.primary() {
                button.strong().primary()
            } else {
                button.quiet().ghost()
            }
        });
        let dismiss_key = key.clone();
        v_flex()
            .w_full()
            .p_3()
            .gap_2()
            .rounded(px(16.))
            .bg(theme.popover)
            .shadow_lg()
            .child(
                v_flex()
                    .id(SharedString::from(format!("bubble-body-{key}")))
                    .gap_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_drawer(who.clone(), Some(DrawerTab::Chat), window, cx)
                    }))
                    .children(header)
                    .child(
                        div()
                            .text_size(px(13.5))
                            .line_height(px(20.))
                            .line_clamp(3)
                            .text_ellipsis()
                            .child(b.text.clone()),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .children(actions)
                    .child(div().flex_1())
                    .child(
                        Button::new(SharedString::from(format!("bubble-open-{key}")))
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(IconName::MessageSquare)
                            .tooltip("Open the conversation")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_drawer(
                                    open_who.clone(),
                                    Some(DrawerTab::Chat),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("bubble-close-{key}")))
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("Dismiss (Esc)")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dismiss_bubble(&dismiss_key, cx)
                            })),
                    ),
            )
    }

    /// Dismiss: gone for good. Dismissing a plan's bubble discards the plan.
    pub(in crate::command_center) fn dismiss_bubble(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(line) = key.strip_prefix("plan:") {
            let line = line.to_string();
            self.plan_discard(&line, cx);
        }
        self.bubbles.dismissed.insert(key.to_string());
        cx.notify();
    }

    /// Esc on the map: the newest bubble goes.
    pub(in crate::command_center) fn dismiss_newest_bubble(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(key) = self
            .bubbles
            .shown
            .iter()
            .max_by(|a, b| a.0.born.total_cmp(&b.0.born))
            .map(|(b, _)| b.key.clone())
        else {
            return false;
        };
        self.dismiss_bubble(&key, cx);
        true
    }

    fn bubble_action(&mut self, action: BubbleAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            BubbleAction::Go(line) => self.plan_go(&line, cx),
            BubbleAction::EditPlan(line) => self.plan_edit(&line, window, cx),
            BubbleAction::Undo => self.plan_undo(cx),
            BubbleAction::OpenQuest(q) => self.open_quest(q, cx),
            BubbleAction::OpenMate(c) => self.show_drawer(Who::Mate(c), None, window, cx),
            BubbleAction::SeeFeed(c) => {
                self.navigate(Screen::Live, cx);
                self.live_toggle_coordinator(c, cx);
            }
            BubbleAction::Answer(need) => self.answer_from_bubble(&need, window, cx),
            BubbleAction::OpenChat(who) => self.show_drawer(who, Some(DrawerTab::Chat), window, cx),
        }
    }

    /// Answer: the decision card turns to this item (the Inbox when there's no card for
    /// it), with the keys on it.
    pub(in crate::command_center) fn answer_from_bubble(
        &mut self,
        need: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = Self::store(cx) else { return };
        let floating = crate::settings::OrchestratorSettings::get(cx).needs_placement
            == crate::settings::NeedsPlacement::Floating;
        let at = {
            let s = store.read();
            self.nav_needs(&s, store.now())
                .iter()
                .position(|n| n.id == need)
        };
        match at {
            Some(ix) if floating => {
                self.selected = ix;
                self.picked = None;
                self.always = false;
                window.focus(&self.needs_focus, cx);
                cx.notify();
            }
            _ => self.open_inbox_at(Some(need), cx),
        }
    }

    /// The message you just sent, for a moment over the dock: an accent pill (its bottom
    /// left corner square) that rises 26 px in and leaves when the answer comes.
    pub(in crate::command_center) fn sent_pill(
        &self,
        bottom: f32,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        let sent = self.sent.as_ref()?;
        let el = div()
            .max_w(px(420.))
            .px_3()
            .py_1p5()
            .rounded_tl(px(14.))
            .rounded_tr(px(14.))
            .rounded_br(px(14.))
            .rounded_bl(px(3.))
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .text_sm()
            .line_clamp(2)
            .text_ellipsis()
            .child(sent.text.clone());
        // The rise plays inside a box pinned over the dock, so it never takes room.
        let pill = motion::arrive(
            el,
            SharedString::from(format!("sent-pill-{}", sent.seq)),
            26.0,
            Duration::from_millis(520),
            Duration::ZERO,
            motion::e_spring,
            cx,
        );
        Some(
            h_flex()
                .absolute()
                .left(px(super::super::FLOAT_INSET))
                .bottom(px(bottom))
                .child(pill)
                .into_any_element(),
        )
    }
}

/// The tail on the edge facing the speaker.
fn tail(p: Placed, theme: &Theme) -> impl IntoElement {
    let (bw, depth) = TAIL;
    let fill = theme.popover;
    let side = p.side;
    let points: [(f32, f32); 3] = match side {
        Side::Above => [(0.0, 0.0), (bw, 0.0), (bw / 2.0, depth)],
        Side::Below => [(0.0, depth), (bw, depth), (bw / 2.0, 0.0)],
        Side::Left => [(0.0, 0.0), (0.0, bw), (depth, bw / 2.0)],
        Side::Right => [(depth, 0.0), (depth, bw), (0.0, bw / 2.0)],
    };
    let (w, h) = match side {
        Side::Above | Side::Below => (bw, depth),
        Side::Left | Side::Right => (depth, bw),
    };
    let el = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let mut b = PathBuilder::fill();
            b.add_polygon(
                &points
                    .iter()
                    .map(|(x, y)| o + point(px(*x), px(*y)))
                    .collect::<Vec<_>>(),
                true,
            );
            if let Ok(path) = b.build() {
                window.paint_path(path, fill);
            }
        },
    )
    .absolute()
    .w(px(w))
    .h(px(h));
    match side {
        Side::Above => el.left(px(p.tail - bw / 2.0)).bottom(px(-depth + 0.5)),
        Side::Below => el.left(px(p.tail - bw / 2.0)).top(px(-depth + 0.5)),
        Side::Left => el.right(px(-depth + 0.5)).top(px(p.tail - bw / 2.0)),
        Side::Right => el.left(px(-depth + 0.5)).top(px(p.tail - bw / 2.0)),
    }
}

/// The accent halo from the tower: a ring grows 0 → 26 px out and fades, every 2.8 s
/// while the Captain has a bubble up (once for a note of its own). Under reduce motion,
/// a still outline.
fn halo(piece: Rect, looping: bool, key: &str, theme: &Theme, cx: &App) -> AnyElement {
    let (cx_, cy) = piece.center();
    let r = piece.w.min(piece.h) / 2.0;
    let accent = theme.ring;
    let ring = div()
        .absolute()
        .left(px(cx_ - r))
        .top(px(cy - r))
        .size(px(2.0 * r))
        .rounded_full()
        .border(px(1.5))
        .border_color(accent);
    if !motion::allowed(cx) {
        return ring.opacity(0.6).into_any_element();
    }
    let animation = Animation::new(Duration::from_millis(2800));
    let animation = if looping {
        animation.repeat()
    } else {
        animation
    };
    ring.with_animation(
        SharedString::from(format!("tower-halo-{key}-{looping}")),
        animation,
        move |el, d| {
            let e = motion::e_out(d);
            let g = 26.0 * e;
            el.left(px(cx_ - r - g))
                .top(px(cy - r - g))
                .size(px(2.0 * (r + g)))
                .border_color(accent.opacity(1.0 - e))
        },
    )
    .into_any_element()
}
