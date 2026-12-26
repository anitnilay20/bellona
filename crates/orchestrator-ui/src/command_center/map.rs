//! The world map (§5.1): project plates on the iso grid, the orchestrator in the middle,
//! coordinator nodes with their worker units, the lines that show work flowing, and the
//! legend, minimap and detail card over it.
//!
//! Positions come from [`orchestrator_core::layout`] in world units; the camera turns them
//! into pixels. Nodes, units and labels keep their pixel size at every zoom (semantic
//! zoom: slugs at ≥ 140 %, no units at ≤ 60 %).
//!
//! [`MapStyle::Tabletop`] draws the same layout as a 2.5D board instead ([`tabletop`]).

mod detail;
mod focus;
mod layers;
mod overlays;
mod tabletop;

use bellona_components::DesignButton as _;
pub(super) use detail::{guard_pills, stat_bars};
pub(super) use focus::{Anchor, dim, spotlight_canvas};
use overlays::{legend, minimap};

use bellona_components::Pressable;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, LineColor, Token},
    layout::{self, MapLayout},
    model::{Snapshot, UnixSecs},
};

use super::CommandCenter;
use crate::components::{CoordinatorNode, Gates, WorkerUnit, bar, color, identity, pill, tip};
use crate::iso::{IsoGridCanvas, PlateSprites};
use crate::settings::{MapStyle, OrchestratorSettings, update_settings};

pub const MIN_ZOOM: f32 = 0.4;

/// The map's pedestals and lines. `phase` (0..1) shifts dashed lines along by that share
/// of a dash period, for the Full dash flow.
fn lines_canvas(
    lines: Vec<Segment>,
    pedestals: Vec<(Bounds<Pixels>, bool)>,
    sprites: Option<Rc<PlateSprites>>,
    size: Rc<Cell<(f32, f32)>>,
    phase: f32,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if (now.0 - size.get().0).abs() > 1.0 || (now.1 - size.get().1).abs() > 1.0 {
                size.set(now);
                // A refresh asked for mid-draw can be dropped; ask on the next frame.
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        move |bounds, _, window, _| {
            let o = bounds.origin;
            if let Some(sprites) = &sprites {
                for (b, dimmed) in &pedestals {
                    let b = Bounds::new(o + b.origin, b.size);
                    let image = if *dimmed {
                        sprites.dimmed.clone()
                    } else {
                        sprites.normal.clone()
                    };
                    let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
                }
            }
            for (a, b, color, dash) in &lines {
                let pieces = match dash {
                    Some((on, off)) if phase > 0.0 => dashes(*a, *b, *on, *off, phase),
                    _ => vec![(*a, *b)],
                };
                for (from, to) in pieces {
                    let mut builder = PathBuilder::stroke(px(1.5));
                    if let (Some((on, off)), true) = (dash, phase <= 0.0) {
                        builder = builder.dash_array(&[px(*on), px(*off)]);
                    }
                    builder.move_to(o + point(px(from.0), px(from.1)));
                    builder.line_to(o + point(px(to.0), px(to.1)));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, *color);
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// The dashes of a line from `a` to `b`, shifted `phase` of a period towards `b`.
fn dashes(
    a: (f32, f32),
    b: (f32, f32),
    on: f32,
    off: f32,
    phase: f32,
) -> Vec<((f32, f32), (f32, f32))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    let period = on + off;
    if len < 0.5 || period <= 0.0 {
        return vec![(a, b)];
    }
    let at = |d: f32| (a.0 + dx * d / len, a.1 + dy * d / len);
    let mut out = Vec::new();
    let mut start = (phase.fract() - 1.0) * period;
    while start < len {
        let (from, to) = (start.max(0.0), (start + on).min(len));
        if to > from {
            out.push((at(from), at(to)));
        }
        start += period;
    }
    out
}
/// A line in pixels: from, to, color, dash.
type Segment = ((f32, f32), (f32, f32), Hsla, Option<(f32, f32)>);

/// The iso pedestal under a node in Full, in pixels.
const PEDESTAL: (f32, f32) = (132.0, 87.0);
pub const MAX_ZOOM: f32 = 2.0;

/// The camera and selection. The zoom follows the window ("fit") until the user zooms.
pub struct MapState {
    /// `None`: fit the whole map.
    pub zoom: Option<f32>,
    /// Pixels the user dragged the map by.
    pub pan: (f32, f32),
    pub selected: Option<String>,
    /// The piece under the pointer: a coordinator id, `worker:<coordinator>:<slug>`, or
    /// `orchestrator`.
    pub hovered: Option<String>,
    /// Follows the `show_inactive` setting (set at each render).
    pub show_inactive: bool,
    /// The map's size at the last layout, for fitting and the minimap.
    size: Rc<Cell<(f32, f32)>>,
    /// Pixels at the bottom the dock covers: the map fits and centers above them.
    pub(super) bottom: f32,
    drag: Option<(Point<Pixels>, (f32, f32))>,
    sprites: Option<Rc<PlateSprites>>,
    /// Drawn as the tabletop (set from the settings at each render).
    tabletop: bool,
    /// The tabletop's piece pictures, by role and color or by file.
    pieces: HashMap<String, Arc<Image>>,
    /// Where each piece stood this frame, by its key (for bubbles, tags and the
    /// spotlight).
    pub(super) anchors: HashMap<String, Anchor>,
    /// What's lit this frame; the rest dims.
    pub(super) focus: super::spotlight::Focus,
    /// Each piece's place in the Tab order.
    piece_focus: HashMap<String, FocusHandle>,
}

impl Default for MapState {
    fn default() -> Self {
        Self {
            zoom: None,
            pan: (0.0, 0.0),
            selected: None,
            hovered: None,
            show_inactive: false,
            size: Rc::new(Cell::new((960.0, 600.0))),
            bottom: 0.0,
            drag: None,
            sprites: None,
            tabletop: false,
            pieces: HashMap::new(),
            anchors: HashMap::new(),
            focus: Default::default(),
            piece_focus: HashMap::new(),
        }
    }
}

/// World → pixels, relative to the map's top left.
#[derive(Clone, Copy)]
struct Camera {
    zoom: f32,
    origin: (f32, f32),
}

impl Camera {
    fn at(self, p: layout::Point) -> (f32, f32) {
        (
            self.origin.0 + p.x * self.zoom,
            self.origin.1 + p.y * self.zoom,
        )
    }
}

impl MapState {
    /// The part of the map nothing floats over: its size less the dock's room.
    fn view(&self) -> (f32, f32) {
        let (w, h) = self.size.get();
        (w, (h - self.bottom).max(160.0))
    }

    fn fit(&self, l: &MapLayout) -> f32 {
        if self.tabletop {
            return tabletop::fit(l, self.view());
        }
        let (w, h) = self.view();
        let (min, max) = l.bounds();
        let fit = ((w - 80.0) / (max.x - min.x)).min((h - 80.0) / (max.y - min.y));
        // Below 70 % labels crowd; the rest is a drag away (and on the minimap).
        fit.clamp(0.7, 1.2)
    }

    fn camera(&self, l: &MapLayout) -> Camera {
        let zoom = self.zoom.unwrap_or_else(|| self.fit(l));
        let (w, h) = self.view();
        let (min, max) = l.bounds();
        let cx = (min.x + max.x) / 2.0;
        let cy = (min.y + max.y) / 2.0;
        Camera {
            zoom,
            origin: (
                w / 2.0 + self.pan.0 - cx * zoom,
                h / 2.0 + self.pan.1 - cy * zoom,
            ),
        }
    }

    /// The zoom shown in the top bar, as a percentage.
    pub fn zoom_pct(&self, s: &Snapshot) -> u32 {
        (self.zoom.unwrap_or_else(|| self.fit(&self.layout(s))) * 100.0).round() as u32
    }

    pub fn step_zoom(&mut self, s: &Snapshot, delta: f32) {
        let z = self.zoom.unwrap_or_else(|| self.fit(&self.layout(s)));
        self.zoom = Some((z + delta).clamp(MIN_ZOOM, MAX_ZOOM));
    }

    /// Back to fitting the whole map.
    pub fn reset_camera(&mut self) {
        self.zoom = None;
        self.pan = (0.0, 0.0);
    }

    fn layout(&self, s: &Snapshot) -> MapLayout {
        let show_inactive = self.show_inactive;
        MapLayout::new(s, |c| {
            // The read-only plan Mate only shows on the map while it's actively drafting.
            if orchestrator_core::coordinators::is_plan_id(&c.id) {
                return s.plans.iter().any(|p| {
                    p.status == orchestrator_core::plan::PlanStatus::Drafting
                        && p.project.as_deref().is_none_or(|pr| pr == c.project)
                }) || derive::is_active(s, c);
            }
            show_inactive || derive::is_active(s, c)
        })
    }
}

fn line_color(c: &LineColor, theme: &Theme) -> Hsla {
    match c {
        LineColor::Identity(id) => identity(id, theme),
        LineColor::Token(t) => color(*t, theme),
    }
}

impl CommandCenter {
    pub(super) fn map_view(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.map.tabletop = OrchestratorSettings::get(cx).map_style == MapStyle::Tabletop;
        let l = self.map.layout(s);
        // Who speaks this frame. While a drawer is open the bubbles step aside; the
        // ones about whoever it shows were read there and don't come back.
        let candidates = self.bubble_candidates(s, now);
        let open = self.drawer.as_ref().map(|d| d.who.clone());
        let shown = match &open {
            Some(who) => {
                for b in candidates.iter().filter(|b| &b.who == who) {
                    self.bubbles.dismissed.insert(b.key.clone());
                }
                Vec::new()
            }
            None => super::bubbles::pick(candidates),
        };
        self.map.focus = self.map_focus(s, &shown, open.is_some());
        let mut layers = if self.map.tabletop {
            self.tabletop_layers(s, &l, now, gates, theme, cx)
        } else {
            self.flat_layers(s, &l, now, gates, theme, cx)
        };
        let tabletop = self.map.tabletop;
        // The plate (and what stands on it) floats up 5 px and back over 7 s; the iso grid
        // stays put. Not while workers are paused or the window is in the background.
        let float = bellona_components::motion::allowed(cx)
            && self.left_at.is_none()
            && s.workspace.paused.is_none();
        // The plan's tags and routes, and the spotlight on the table under the pieces.
        let view = self.map.size.get();
        let (tags, routes) = self.plan_overlay(s, &self.map.anchors, view, theme, cx);
        if self.plans.fading() {
            window.request_animation_frame();
        }
        let dashed = routes.iter().any(|r| r.dashed);
        let moving = float && (dashed || !self.map.focus.ring.is_empty());
        if let Some(spot) = spotlight_canvas(
            &self.map.focus,
            routes,
            &self.map.anchors,
            theme.primary,
            moving,
        ) {
            // The ring breathes and the dashes flow: a redraw each frame while they do.
            let spot = if moving {
                div()
                    .absolute()
                    .inset_0()
                    .size_full()
                    .child(spot)
                    .with_animation(
                        "map-spotlight",
                        Animation::new(Duration::from_secs(1)).repeat(),
                        |el, _| el,
                    )
                    .into_any_element()
            } else {
                spot
            };
            layers.insert(1.min(layers.len()), spot);
        }
        // Bubbles keep inside the map, off the dock and the decision card.
        let (w, h) = view;
        let mut avoid = Vec::new();
        if self.map.bottom > 0.0 {
            let dock_h = bellona_components::scale::last_size("cc-dock").map_or(64.0, |s| s.1);
            avoid.push(super::bubbles::Rect::new(
                0.0,
                h - super::FLOAT_INSET - dock_h,
                w,
                dock_h + super::FLOAT_INSET,
            ));
        }
        if let Some((cw, ch)) = bellona_components::scale::last_size("cc-floating-card")
            && !derive::open_needs(s, now).is_empty()
        {
            avoid.push(super::bubbles::Rect::new(
                w - cw - 2.0 * super::FLOAT_INSET,
                h - ch - 2.0 * super::FLOAT_INSET,
                cw + 2.0 * super::FLOAT_INSET,
                ch + 2.0 * super::FLOAT_INSET,
            ));
        }
        let anchors = self.map.anchors.clone();
        let bubbles = self.bubble_layer(
            shown,
            &anchors,
            super::bubbles::Rect::new(8.0, 8.0, (w - 16.0).max(0.0), (h - 16.0).max(0.0)),
            avoid,
            theme,
            window,
            cx,
        );
        let layers: Vec<AnyElement> = if float {
            let mut it = layers.into_iter();
            let back = if tabletop { None } else { it.next() };
            let rest: Vec<AnyElement> = it.collect();
            back.into_iter()
                .chain(std::iter::once(
                    div()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .children(rest)
                        .with_animation(
                            "map-plate-float",
                            Animation::new(Duration::from_secs(7)).repeat(),
                            |el, d| {
                                let k = bellona_components::motion::ease_in_out(
                                    1.0 - (2.0 * d - 1.0).abs(),
                                );
                                el.top(px(-5.0 * k))
                            },
                        )
                        .into_any_element(),
                ))
                .collect()
        } else {
            layers
        };
        let legend_open = OrchestratorSettings::get(cx).legend_open;
        let cam = self.map.camera(&l);
        let dragging = self.map.drag.is_some();
        div()
            .id("map")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .when(dragging, |el| el.cursor_grabbing())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.map.drag = Some((ev.position, this.map.pan));
                    // A click on the map puts a started plan's tags away.
                    if this.plans.clicked_map() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some((start, pan)) = this.map.drag else {
                    return;
                };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.map.drag = None;
                    return;
                }
                let d = ev.position - start;
                this.map.pan = (pan.0 + f32::from(d.x), pan.1 + f32::from(d.y));
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.map.drag = None;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let d = ev.delta.pixel_delta(px(16.));
                if ev.modifiers.platform {
                    let Some(store) = Self::store(cx) else { return };
                    this.map.step_zoom(&store.read(), -f32::from(d.y) / 200.0);
                } else {
                    this.map.pan.0 += f32::from(d.x);
                    this.map.pan.1 += f32::from(d.y);
                }
                cx.notify();
            }))
            .children(layers)
            .child(if legend_open {
                super::chrome::fade_in(
                    legend(theme).pr(px(28.)).child(
                        div().absolute().top(px(4.)).right(px(4.)).child(
                            Button::new("legend-close")
                                .icon_sm()
                                .dim()
                                .ghost()
                                .icon(IconName::Close)
                                .tooltip("Hide the legend")
                                .cursor_pointer()
                                .on_click(cx.listener(|_, _, _, cx| {
                                    update_settings(cx, |s| s.legend_open = false)
                                })),
                        ),
                    ),
                    "legend-fade",
                    gates.motion,
                )
            } else {
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .child(
                        Button::new("legend-open")
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(IconName::Info)
                            .tooltip("What the lines mean")
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| {
                                update_settings(cx, |s| s.legend_open = true)
                            })),
                    )
                    .into_any_element()
            })
            .children(self.project_pill(s, &l, theme, cx))
            // The minimap follows the flat camera; the tabletop fits on screen.
            .when(!tabletop, |el| {
                el.child(
                    minimap(&l, cam, self.map.size.get(), theme).bottom(px(12.0 + self.map.bottom)),
                )
            })
            .children(tags)
            .children(bubbles)
    }
}
