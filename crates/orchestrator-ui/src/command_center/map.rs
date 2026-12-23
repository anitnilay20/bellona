//! The world map (§5.1): project plates on the iso grid, the orchestrator in the middle,
//! coordinator nodes with their worker units, the lines that show work flowing, and the
//! legend, minimap and detail card over it.
//!
//! Positions come from [`orchestrator_core::layout`] in world units; the camera turns them
//! into pixels. Nodes, units and labels keep their pixel size at every zoom (semantic
//! zoom: slugs at ≥ 140 %, no units at ≤ 60 %).
//!
//! [`MapStyle::Tabletop`] draws the same layout as a 2.5D board instead ([`tabletop`]).

mod tabletop;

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
    model::{Coordinator, Snapshot, UnixSecs, WorkerStatus},
    text,
};

use super::CommandCenter;
use crate::components::{
    CoordinatorAvatar, CoordinatorNode, Gates, WorkerUnit, agent_color, bar, color, identity,
    mono_chip, pill, tip,
};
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
        MapLayout::new(s, |c| show_inactive || derive::is_active(s, c))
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
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.map.tabletop = OrchestratorSettings::get(cx).map_style == MapStyle::Tabletop;
        let l = self.map.layout(s);
        let layers = if self.map.tabletop {
            self.tabletop_layers(s, &l, now, gates, theme, cx)
        } else {
            self.flat_layers(s, &l, now, gates, theme, cx)
        };
        let tabletop = self.map.tabletop;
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
                cx.listener(|this, ev: &MouseDownEvent, _, _| {
                    this.map.drag = Some((ev.position, this.map.pan));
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
                                .xsmall()
                                .ghost()
                                .icon(IconName::Close)
                                .tooltip("Hide the legend")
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
                            .xsmall()
                            .ghost()
                            .icon(IconName::Info)
                            .tooltip("What the lines mean")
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
            .when_some(
                self.map
                    .selected
                    .as_deref()
                    .and_then(|id| s.coordinator(id)),
                |el, c| el.child(self.detail_card(s, c, gates, theme, cx)),
            )
    }

    /// With one project on the map: `📁 name · k coordinators  +` at the bottom centre,
    /// just above the dock (several projects keep their names on their tiles).
    fn project_pill(
        &self,
        s: &Snapshot,
        l: &MapLayout,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let [plate] = l.plates.as_slice() else {
            return None;
        };
        let project = s.project(&plate.project)?;
        let coordinators = s
            .coordinators
            .iter()
            .filter(|c| c.project == project.id)
            .count();
        let pid = project.id.clone();
        Some(
            h_flex()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(self.map.bottom + 6.0))
                .justify_center()
                .child(
                    h_flex()
                        .h(px(26.))
                        .pl_2()
                        .pr_0p5()
                        .gap_1p5()
                        .items_center()
                        .rounded(px(8.))
                        .bg(theme.popover.opacity(0.94))
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .whitespace_nowrap()
                        .when(project.paused, |el| el.opacity(0.6))
                        .child(
                            Icon::new(IconName::Folder)
                                .xsmall()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(project.name.clone()),
                        )
                        .child(div().text_color(theme.muted_foreground).child(format!(
                            "· {coordinators} {}",
                            if coordinators == 1 {
                                "coordinator"
                            } else {
                                "coordinators"
                            }
                        )))
                        .when(project.linked, |el| {
                            el.child(pill("linked", Token::MutedForeground, theme))
                        })
                        .when(project.paused, |el| {
                            el.child(pill("paused", Token::MutedForeground, theme))
                        })
                        .when(!project.linked, |el| {
                            el.child(
                                Button::new("project-pill-new")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip(format!("New coordinator in {}", project.name))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.new_coordinator(&pid, window, cx)
                                    })),
                            )
                        }),
                ),
        )
    }

    /// The flat map's layers, back to front.
    fn flat_layers(
        &mut self,
        s: &Snapshot,
        l: &MapLayout,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let full_iso = gates.levels && theme.is_dark();
        let sprites = if full_iso {
            Some(
                self.map
                    .sprites
                    .get_or_insert_with(|| Rc::new(PlateSprites::bake()))
                    .clone(),
            )
        } else {
            None
        };
        let cam = self.map.camera(l);
        let zoom = cam.zoom;
        let size = self.map.size.clone();

        // Lines in pixels, drawn under the nodes.
        let lines: Vec<Segment> = derive::map_lines(s, now)
            .iter()
            .filter_map(|line| {
                let a = cam.at(l.point(&line.from)?);
                let b = cam.at(l.point(&line.to)?);
                let c = line_color(&line.color(), theme).opacity(line.opacity());
                Some((a, b, c, line.dash()))
            })
            .collect();
        // Full (Dark): each coordinator stands on the baked iso sprite, a pedestal under its
        // node. Project plates stay flat: they hold several nodes, the sprite one.
        let pedestals: Vec<(Bounds<Pixels>, bool)> = if sprites.is_some() {
            l.coordinators
                .iter()
                .filter_map(|(id, p)| {
                    let c = s.coordinator(id)?;
                    let paused = s.project(&c.project).is_some_and(|p| p.paused);
                    let (x, y) = cam.at(*p);
                    let (w, h) = (PEDESTAL.0, PEDESTAL.1);
                    Some((
                        Bounds::new(
                            point(px(x - w / 2.0), px(y + 10.0 - h * 0.42)),
                            gpui_kit::size(px(w), px(h)),
                        ),
                        paused,
                    ))
                })
                .collect()
        } else {
            Vec::new()
        };
        // Full: dashed lines flow, one dash period every 1.6 s (spec §8).
        let flow = gates.motion && lines.iter().any(|l| l.3.is_some());
        let paint = if flow {
            div()
                .absolute()
                .inset_0()
                .size_full()
                .with_animation(
                    "map-dash-flow",
                    Animation::new(Duration::from_millis(1600)).repeat(),
                    move |el, d| {
                        el.child(lines_canvas(
                            lines.clone(),
                            pedestals.clone(),
                            sprites.clone(),
                            size.clone(),
                            d,
                        ))
                    },
                )
                .into_any_element()
        } else {
            lines_canvas(lines, pedestals, sprites, size, 0.0).into_any_element()
        };

        let selected = self.map.selected.clone();
        let this = cx.entity().downgrade();
        let show_units = zoom > 0.6;
        let show_slugs = zoom >= 1.4;

        let several = l.plates.len() > 1;
        let plates = l.plates.iter().filter_map(|p| {
            let project = s.project(&p.project)?;
            let (x, y) = cam.at(p.center);
            let (w, h) = (p.w * zoom, p.h * zoom);
            Some(
                div()
                    .absolute()
                    .left(px(x - w / 2.0))
                    .top(px(y - h / 2.0))
                    .w(px(w))
                    .h(px(h + 40.0))
                    .when(project.paused, |el| el.opacity(0.5))
                    .child(
                        div()
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(16.0 * zoom.max(0.6)))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted.opacity(if full_iso { 0.2 } else { 0.35 }))
                            .when(project.linked, |el| el.border_dashed()),
                    )
                    // One project: its name is the pill at the bottom instead.
                    .when(several, |el| {
                        el.child(
                            h_flex()
                                .w(px(w))
                                .pt_1()
                                .gap_1()
                                .justify_center()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(project.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(project.stack.clone()),
                                )
                                .when(project.linked, |el| {
                                    el.child(pill("linked", Token::MutedForeground, theme))
                                })
                                .when(project.paused, |el| {
                                    el.child(pill("paused", Token::MutedForeground, theme))
                                }),
                        )
                    }),
            )
        });

        let nodes = l.coordinators.iter().filter_map(|(id, p)| {
            let c = s.coordinator(id)?;
            let (x, y) = cam.at(*p);
            let on_click = {
                let this = this.clone();
                let id = id.clone();
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.map.selected = if this.map.selected.as_deref() == Some(id.as_str()) {
                            None
                        } else {
                            Some(id.clone())
                        };
                        cx.notify();
                    });
                })
            };
            let offsets = layout::unit_offsets(c.workers.len());
            Some(
                div()
                    .absolute()
                    .left(px(x - 110.0))
                    .top(px(y - layout::NODE_SIZE / 2.0))
                    .w(px(220.0))
                    .child(
                        v_flex().items_center().child(
                            CoordinatorNode::new(s, c, now, gates)
                                .when(zoom < 0.9, |node| {
                                    node.label(format!(
                                        "{} · {}",
                                        orchestrator_core::coordinators::display_name(c),
                                        c.workers.len()
                                    ))
                                })
                                .selected(selected.as_deref() == Some(id.as_str()))
                                .label_gap(px(if show_units {
                                    if c.workers.len() > 6 { 30.0 } else { 23.0 }
                                } else {
                                    4.0
                                }))
                                .on_click(on_click),
                        ),
                    )
                    .when(show_units, |el| {
                        el.children(c.workers.iter().zip(offsets).map(|(w, off)| {
                            let ux = 110.0 + off.x - layout::UNIT_SIZE / 2.0;
                            let uy = layout::NODE_SIZE / 2.0 + off.y - layout::UNIT_SIZE / 2.0;
                            div()
                                .absolute()
                                .left(px(ux))
                                .top(px(uy))
                                .child(WorkerUnit::new(s, c, w))
                                .when(show_slugs, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .top(px(11.))
                                            .left(px(-30.))
                                            .w(px(70.))
                                            .text_center()
                                            .text_size(px(9.))
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .child(w.slug.clone()),
                                    )
                                })
                        }))
                    }),
            )
        });

        let (ox, oy) = cam.at(layout::Point::default());
        let (dx, dy) = cam.at(l.dispatcher);
        let routing = derive::dispatcher_routing(s) > 0;
        let workspace = s.workspace.name.clone();
        let orchestrator = div()
            .absolute()
            .left(px(ox - 110.0))
            .top(px(oy - layout::ORCHESTRATOR_SIZE / 2.0))
            .w(px(220.0))
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .size(px(layout::ORCHESTRATOR_SIZE))
                            .rounded_full()
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .text_size(px(22.))
                            .text_color(theme.foreground)
                            .child(match crate::logo(cx) {
                                Some(logo) => img(logo)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => "✦".into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .whitespace_nowrap()
                            .child(format!("Orchestrator {workspace}")),
                    ),
            );
        let dispatcher = div()
            .id("dispatcher")
            .absolute()
            .left(px(dx - layout::DISPATCHER_SIZE / 2.0))
            .top(px(dy - layout::DISPATCHER_SIZE / 2.0))
            .size(px(layout::DISPATCHER_SIZE))
            .rounded_full()
            .bg(theme.popover)
            .border_1()
            .border_color(if routing {
                theme.foreground
            } else {
                theme.border
            })
            .cursor_pointer()
            .tooltip(tip(if routing {
                "Dispatcher · routing: click to see what it's routing"
            } else {
                "Dispatcher · idle"
            }))
            .on_click(cx.listener(|this, _, _, cx| this.open_dispatcher(cx)));

        let mut layers = vec![
            IsoGridCanvas {
                cam_x: cam.origin.0,
                cam_y: cam.origin.1,
                cam_scale: zoom,
            }
            .into_any_element(),
        ];
        layers.extend(plates.map(IntoElement::into_any_element));
        layers.push(paint);
        layers.push(orchestrator.into_any_element());
        layers.push(dispatcher.into_any_element());
        layers.extend(nodes.map(IntoElement::into_any_element));
        layers
    }

    /// The node's detail card (top right, 300 px), clear of the dock and the decision
    /// card at the bottom.
    fn detail_card(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let project = s
            .project(&c.project)
            .map_or(c.project.clone(), |p| p.name.clone());
        let account = s
            .account(&c.account)
            .map_or(String::new(), |a| format!(" ({})", a.label));
        let (trees, bytes) = derive::worktrees(c);
        let stats = derive::stats(s, c);
        let id = c.id.clone();
        let ask_id = c.id.clone();
        let edit_id = c.id.clone();
        let split = (c.project.clone(), c.id.clone(), c.title.clone());
        let accent = identity(&c.id, theme);
        div()
            .absolute()
            .right(px(12.))
            .top(px(12.))
            .w(px(300.))
            .p_3()
            .rounded(px(14.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(CoordinatorAvatar::new(c.id.clone(), px(26.)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(accent)
                                                    .child(
                                                        orchestrator_core::coordinators::display_name(c)
                                                            .to_string(),
                                                    ),
                                            )
                                            .when(gates.levels, |el| {
                                                el.child(
                                                    div()
                                                        .id("detail-level")
                                                        .tooltip(tip(text::XP_DEFINITION))
                                                        .child(pill(
                                                            text::level_text(c),
                                                            Token::MutedForeground,
                                                            theme,
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(format!(
                                                "{project} › {}",
                                                orchestrator_core::coordinators::area(c)
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("detail-close")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .tooltip("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.map.selected = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(pill(
                                format!("default · {}{account}", text::agent_name(&c.agent)),
                                Token::MutedForeground,
                                theme,
                            ))
                            .child(pill(
                                format!("budget {}%", c.budget_pct),
                                Token::MutedForeground,
                                theme,
                            ))
                            .child(pill(c.autonomy.label(), Token::MutedForeground, theme))
                            .child(pill(
                                format!(
                                    "{trees} {} · {}",
                                    if trees == 1 { "worktree" } else { "worktrees" },
                                    text::bytes(bytes)
                                ),
                                Token::MutedForeground,
                                theme,
                            )),
                    )
                    .child(v_flex().gap_1().children(c.workers.iter().map(|w| {
                        let (open_c, open_w) = (c.id.clone(), w.slug.clone());
                        let status = derive::effective_status(s, c, w);
                        let style = derive::unit_style(status);
                        // What it last reported, under its row.
                        // A finished worker's last report is its result: up to three lines.
                        let finished = matches!(
                            w.status,
                            WorkerStatus::Completed
                                | WorkerStatus::Failed
                                | WorkerStatus::Terminated
                        );
                        let report = (w.progress.is_some() || w.checks.is_some()).then(|| {
                            h_flex()
                                .pl(px(16.))
                                .gap_1p5()
                                .items_start()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .when_some(w.checks.as_ref(), |el, checks| {
                                    let (label, tone) = derive::checks_pill(checks);
                                    el.child(pill(label, tone, theme))
                                })
                                .when_some(w.progress.clone(), |el, progress| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .line_clamp(3)
                                            .when(finished, |el| el.text_color(theme.foreground))
                                            .child(if finished {
                                                format!("Result: {progress}")
                                            } else {
                                                progress
                                            }),
                                    )
                                })
                        });
                        let row = h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(8.))
                                    .rounded(px(2.))
                                    .bg(color(style.fill, theme))
                                    .when_some(style.ring, |el, r| {
                                        el.border_1().border_color(color(r, theme))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(mono_chip(w.slug.clone(), theme)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(agent_color(&w.agent, theme)),
                            )
                            .child(
                                div()
                                    .w(px(44.))
                                    .flex_none()
                                    .child(text::agent_name(&w.agent).to_string()),
                            )
                            .child(
                                div()
                                    .w(px(70.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(theme.muted_foreground)
                                    .child(status.label()),
                            );
                        v_flex()
                            .id(SharedString::from(format!("detail-worker-{}", w.slug)))
                            .gap(px(2.))
                            .px_1()
                            .py(px(2.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|st| st.bg(theme.muted))
                            .tooltip(tip("Open this worker: its chat and what it's doing"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_worker(open_c.clone(), open_w.clone(), cx)
                            }))
                            .child(row)
                            .children(report)
                    })))
                    .when(c.guards.any(), |el| el.child(guard_pills(&c.guards, theme)))
                    .when(gates.stats, |el| el.child(stat_bars(stats, theme)))
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                Button::new("detail-guards")
                                    .xsmall()
                                    .outline()
                                    .label("Boundaries")
                                    .tooltip("Change its folders, guards and brief")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit_coordinator(&edit_id, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("detail-split")
                                    .xsmall()
                                    .outline()
                                    .label("Split…")
                                    .tooltip("Move some of its folders to a new coordinator")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let (project, coordinator, title) = split.clone();
                                        cx.emit(super::CommandCenterEvent::SplitCoordinator {
                                            project,
                                            coordinator,
                                            title,
                                        })
                                    })),
                            )
                            .child(
                                Button::new("detail-open")
                                    .xsmall()
                                    .outline()
                                    .label("Open coordinator")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_coordinator(id.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new("detail-ask")
                                    .xsmall()
                                    .ghost()
                                    .label("Ask orchestrator about it")
                                    .tooltip("It answers in the conversation above its message box")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ask_about(&ask_id, cx)
                                    })),
                            ),
                    ),
            )
    }
}

/// A coordinator's guards, as pills: what it never changes, what it skips, its caps.
pub(super) fn guard_pills(g: &orchestrator_core::model::Guards, theme: &Theme) -> Div {
    let mut pills = Vec::new();
    if !g.protected.is_empty() {
        pills.push((format!("never · {}", g.protected.join(", ")), Token::Bad));
    }
    if !g.exclude.is_empty() {
        pills.push((format!("skips · {}", g.exclude.join(", ")), Token::Warn));
    }
    if let Some(cap) = g.autonomy_cap {
        pills.push((format!("cap · {}", cap.label()), Token::MutedForeground));
    }
    if let Some(usd) = g.budget_usd {
        pills.push((format!("≤ ${usd}/day"), Token::MutedForeground));
    }
    if let Some(n) = g.max_workers {
        pills.push((
            format!("≤ {n} worker{}", if n == 1 { "" } else { "s" }),
            Token::MutedForeground,
        ));
    }
    if g.ask_before_merge {
        pills.push(("asks before merge".to_string(), Token::MutedForeground));
    }
    if let Some(env) = &g.environment {
        pills.push((format!("runs on · {env}"), Token::MutedForeground));
    }
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(pills.into_iter().map(|(t, tone)| pill(t, tone, theme)))
}

/// Health, Stamina and Fuel (Full only).
pub(super) fn stat_bars(stats: derive::Stats, theme: &Theme) -> Div {
    let row = |label: &str, pct: u8, note: Option<&str>| {
        h_flex()
            .gap_2()
            .items_center()
            .text_xs()
            .child(
                div()
                    .w(px(54.))
                    .text_color(theme.muted_foreground)
                    .child(label.to_string()),
            )
            .child(bar(
                pct,
                px(120.),
                if pct < 25 {
                    theme.danger
                } else {
                    theme.sidebar_foreground
                },
                theme,
            ))
            .child(div().text_color(theme.muted_foreground).child(match note {
                Some(n) => format!("{pct}% · {n}"),
                None => format!("{pct}%"),
            }))
    };
    let fuel_note = match stats.fuel.limited_by {
        derive::FuelLimit::Budget => "budget",
        derive::FuelLimit::Window => "window",
    };
    v_flex()
        .gap_1()
        .child(row("Health", stats.health, Some("CI")))
        .child(row("Stamina", stats.stamina, Some("context")))
        .child(row("Fuel", stats.fuel.pct, Some(fuel_note)))
}

/// What the lines and units mean (top left).
fn legend(theme: &Theme) -> Div {
    let line = |c: Hsla, dashed: bool, label: &'static str| {
        h_flex()
            .gap_1p5()
            .items_center()
            // Drawn as filled bars: a dashed 1 px border vanishes in some themes.
            .child(if dashed {
                h_flex()
                    .w(px(16.))
                    .gap(px(2.))
                    .children((0..3).map(|_| div().w(px(4.)).h(px(2.)).rounded_full().bg(c)))
            } else {
                h_flex().child(div().w(px(16.)).h(px(2.)).rounded_full().bg(c))
            })
            .child(label)
    };
    v_flex()
        .absolute()
        .top(px(12.))
        .left(px(12.))
        .gap_1()
        .p_2()
        .rounded(px(10.))
        .bg(theme.popover.opacity(0.9))
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(line(theme.sidebar_foreground, false, "dispatch"))
        .child(line(color(Token::Warn, theme), true, "waiting on you"))
        .child(line(theme.sidebar_foreground, true, "shared quest"))
        .child(line(color(Token::Bad, theme), true, "conflict"))
}

/// The minimap (bottom left, 120 × 78): plates, coordinators and the visible area.
fn minimap(l: &MapLayout, cam: Camera, view: (f32, f32), theme: &Theme) -> Div {
    const W: f32 = 120.0;
    const H: f32 = 78.0;
    let (min, max) = l.bounds();
    let scale = ((W - 8.0) / (max.x - min.x)).min((H - 8.0) / (max.y - min.y));
    let ox = (W - (max.x - min.x) * scale) / 2.0;
    let oy = (H - (max.y - min.y) * scale) / 2.0;
    let at = |x: f32, y: f32| (ox + (x - min.x) * scale, oy + (y - min.y) * scale);
    // The visible area, back from pixels to world units.
    let (vx0, vy0) = at(-cam.origin.0 / cam.zoom, -cam.origin.1 / cam.zoom);
    let (vw, vh) = (view.0 / cam.zoom * scale, view.1 / cam.zoom * scale);
    let (cx0, cy0) = at(0.0, 0.0);
    div()
        .absolute()
        .left(px(12.))
        .bottom(px(12.))
        .w(px(W))
        .h(px(H))
        .rounded(px(10.))
        .bg(theme.popover.opacity(0.9))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .children(l.plates.iter().map(|p| {
            let (x, y) = at(p.center.x - p.w / 2.0, p.center.y - p.h / 2.0);
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(p.w * scale))
                .h(px(p.h * scale))
                .rounded(px(3.))
                .bg(theme.muted)
        }))
        .children(l.coordinators.iter().map(|(id, p)| {
            let (x, y) = at(p.x, p.y);
            div()
                .absolute()
                .left(px(x - 2.))
                .top(px(y - 2.))
                .size(px(4.))
                .rounded_full()
                .bg(identity(id, theme))
        }))
        .child(
            div()
                .absolute()
                .left(px(cx0 - 3.))
                .top(px(cy0 - 3.))
                .size(px(6.))
                .rounded_full()
                .bg(theme.foreground),
        )
        .child(
            div()
                .absolute()
                .left(px(vx0.clamp(0.0, W - 6.0)))
                .top(px(vy0.clamp(0.0, H - 6.0)))
                .w(px(vw.clamp(6.0, W)))
                .h(px(vh.clamp(6.0, H)))
                .rounded(px(3.))
                .border_1()
                .border_color(theme.muted_foreground),
        )
}
