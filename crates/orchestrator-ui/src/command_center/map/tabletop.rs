//! The tabletop map (§5.1, 2.5D): the flat map's layout seen from above at an angle, as a
//! board game on a table.
//!
//! The table is a thick board in a frame; each project is a raised tile on it; the
//! orchestrator, coordinators and workers stand on round bases as pieces. A project's own
//! SVG pieces (picked in Project Onboarding) replace the built-in ones. Pieces are drawn
//! back to front, so nearer ones cover farther ones. Base rings show status the way the
//! flat map's fills do, and a ring pulses while a worker runs or something waits on you.

use std::collections::HashMap;
use std::f32::consts::{FRAC_1_SQRT_2, TAU};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Emote, MapNode, Token},
    layout::{self, MapLayout},
    model::{Snapshot, UnixSecs, WorkerStatus},
    text,
};

use super::{MapState, dashes, line_color};
use crate::command_center::CommandCenter;
use crate::components::{Gates, agent_color, bar, color, identity, tip};

/// World units of table around the layout.
const MARGIN: f32 = 40.0;
/// The frame around the play area, in world units.
const FRAME: f32 = 16.0;
/// The board's and a project tile's thickness, in pixels at 100 %.
const BOARD_DEPTH: f32 = 26.0;
const TILE_DEPTH: f32 = 10.0;
/// Room above the board for the farthest pieces, in pixels.
const HEADROOM: f32 = 120.0;
/// Where a piece's feet are in its 64 × 64 picture.
const FEET: f32 = 60.0 / 64.0;
/// The grid on the play area, in world units.
const CELL: f32 = 40.0;

const ORCHESTRATOR_SVG: &str = include_str!("../../../assets/pieces/orchestrator.svg");
const COORDINATOR_SVG: &str = include_str!("../../../assets/pieces/coordinator.svg");
const WORKER_SVG: &str = include_str!("../../../assets/pieces/worker.svg");

/// The board: the layout's bounds and the margin around them, in world units.
fn board_rect(l: &MapLayout) -> (layout::Point, layout::Point) {
    let (min, max) = l.bounds();
    (
        layout::Point::new(min.x - MARGIN, min.y - MARGIN),
        layout::Point::new(max.x + MARGIN, max.y + MARGIN),
    )
}

/// The zoom that shows the whole board in a `view`-sized map.
pub(super) fn fit(l: &MapLayout, view: (f32, f32)) -> f32 {
    let (min, max) = board_rect(l);
    let span = (max.x - min.x) + (max.y - min.y);
    let by_width = (view.0 - 48.0) / (span * FRAC_1_SQRT_2);
    let by_height = (view.1 - 32.0 - BOARD_DEPTH - HEADROOM) / (span * FRAC_1_SQRT_2 * 0.5);
    by_width.min(by_height).clamp(super::MIN_ZOOM, 1.3)
}

/// World → pixels: the board turned 45° and seen from above at an angle (2:1).
#[derive(Clone, Copy)]
struct Iso {
    zoom: f32,
    origin: (f32, f32),
}

impl Iso {
    fn new(map: &MapState, l: &MapLayout, zoom: f32) -> Self {
        let (w, h) = map.view();
        let (min, max) = board_rect(l);
        let (cx, cy) = ((min.x + max.x) / 2.0, (min.y + max.y) / 2.0);
        let center = Self {
            zoom,
            origin: (0.0, 0.0),
        }
        .at(cx, cy);
        Self {
            zoom,
            // The board sits a little low, leaving room for the pieces standing at its back.
            origin: (
                w / 2.0 + map.pan.0 - center.0,
                h / 2.0 + map.pan.1 - center.1 + (HEADROOM - BOARD_DEPTH) / 2.0,
            ),
        }
    }

    fn at(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin.0 + (x - y) * FRAC_1_SQRT_2 * self.zoom,
            self.origin.1 + (x + y) * FRAC_1_SQRT_2 * 0.5 * self.zoom,
        )
    }

    fn pt(self, p: layout::Point) -> (f32, f32) {
        self.at(p.x, p.y)
    }

    /// A world rectangle's corners, `lift` pixels up: back, right, front, left.
    fn quad(self, min: layout::Point, max: layout::Point, lift: f32) -> [(f32, f32); 4] {
        [
            self.at(min.x, min.y),
            self.at(max.x, min.y),
            self.at(max.x, max.y),
            self.at(min.x, max.y),
        ]
        .map(|(x, y)| (x, y - lift))
    }
}

/// What the board canvas paints, in pixels from the map's top left.
#[derive(Clone)]
enum Shape {
    Fill(Vec<(f32, f32)>, Hsla),
    /// A closed outline: points, color, width, dash.
    Outline(Vec<(f32, f32)>, Hsla, f32, Option<(f32, f32)>),
    /// From, to, color, width, dash (dashes flow with the animation).
    Line((f32, f32), (f32, f32), Hsla, f32, Option<(f32, f32)>),
    /// A ring that grows and fades over each animation cycle.
    Pulse((f32, f32), f32, Hsla),
}

fn ellipse(c: (f32, f32), rx: f32, ry: f32) -> Vec<(f32, f32)> {
    (0..32)
        .map(|i| {
            let a = TAU * i as f32 / 32.0;
            (c.0 + rx * a.cos(), c.1 + ry * a.sin())
        })
        .collect()
}

/// `c` lighter (`dl` > 0) or darker.
fn shade(c: Hsla, dl: f32) -> Hsla {
    Hsla {
        l: (c.l + dl).clamp(0.0, 1.0),
        ..c
    }
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Rgba {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

fn hex(c: Rgba) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

fn paint(shapes: &[Shape], origin: Point<Pixels>, phase: f32, window: &mut Window) {
    let at = |p: (f32, f32)| origin + point(px(p.0), px(p.1));
    for shape in shapes {
        match shape {
            Shape::Fill(points, c) => {
                let mut b = PathBuilder::fill();
                b.add_polygon(&points.iter().map(|p| at(*p)).collect::<Vec<_>>(), true);
                if let Ok(path) = b.build() {
                    window.paint_path(path, *c);
                }
            }
            Shape::Outline(points, c, width, dash) => {
                let mut b = PathBuilder::stroke(px(*width));
                if let Some((on, off)) = dash {
                    b = b.dash_array(&[px(*on), px(*off)]);
                }
                b.add_polygon(&points.iter().map(|p| at(*p)).collect::<Vec<_>>(), true);
                if let Ok(path) = b.build() {
                    window.paint_path(path, *c);
                }
            }
            Shape::Line(a, b, c, width, dash) => {
                let pieces = match dash {
                    Some((on, off)) if phase > 0.0 => dashes(*a, *b, *on, *off, phase),
                    _ => vec![(*a, *b)],
                };
                for (from, to) in pieces {
                    let mut builder = PathBuilder::stroke(px(*width));
                    if let (Some((on, off)), true) = (dash, phase <= 0.0) {
                        builder = builder.dash_array(&[px(*on), px(*off)]);
                    }
                    builder.move_to(at(from));
                    builder.line_to(at(to));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, *c);
                    }
                }
            }
            Shape::Pulse(c, rx, color) => {
                if phase <= 0.0 {
                    continue;
                }
                let r = rx * (1.0 + phase * 0.7);
                let mut b = PathBuilder::stroke(px(1.5));
                b.add_polygon(
                    &ellipse(*c, r, r * 0.5)
                        .into_iter()
                        .map(at)
                        .collect::<Vec<_>>(),
                    true,
                );
                if let Ok(path) = b.build() {
                    window.paint_path(path, color.opacity(color.a * (1.0 - phase)));
                }
            }
        }
    }
}

/// The board's canvas; it also keeps the map's size current, for fitting.
fn board_canvas(
    shapes: Rc<Vec<Shape>>,
    size: Rc<std::cell::Cell<(f32, f32)>>,
    phase: f32,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if (now.0 - size.get().0).abs() > 1.0 || (now.1 - size.get().1).abs() > 1.0 {
                size.set(now);
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        move |bounds, _, window, _| paint(&shapes, bounds.origin, phase, window),
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// The colors of the table, from the theme.
struct Palette {
    shadow: Hsla,
    frame: Hsla,
    frame_left: Hsla,
    frame_right: Hsla,
    felt: Hsla,
    grid: Hsla,
    glow: Hsla,
    tile: Hsla,
    tile_left: Hsla,
    tile_right: Hsla,
    edge: Hsla,
    base: Hsla,
    base_side: Hsla,
}

impl Palette {
    fn new(theme: &Theme) -> Self {
        let dark = theme.is_dark();
        let frame = shade(theme.muted, if dark { 0.06 } else { -0.05 });
        let felt = shade(theme.background, if dark { 0.03 } else { -0.035 });
        let tile = shade(felt, if dark { 0.055 } else { 0.045 });
        let base = if dark {
            shade(theme.muted, 0.12)
        } else {
            shade(theme.background, -0.01)
        };
        Self {
            shadow: hsla(0.0, 0.0, 0.0, if dark { 0.32 } else { 0.10 }),
            frame,
            frame_left: shade(frame, if dark { -0.07 } else { -0.12 }),
            frame_right: shade(frame, if dark { -0.12 } else { -0.2 }),
            felt,
            grid: theme.foreground.opacity(0.05),
            glow: hsla(0.0, 0.0, 1.0, if dark { 0.035 } else { 0.4 }),
            tile,
            tile_left: shade(tile, if dark { -0.07 } else { -0.1 }),
            tile_right: shade(tile, if dark { -0.11 } else { -0.16 }),
            edge: hsla(0.0, 0.0, 1.0, if dark { 0.10 } else { 0.7 }),
            base,
            base_side: shade(base, if dark { -0.1 } else { -0.16 }),
        }
    }
}

/// A slab: its top face `top` (back, right, front, left) and its two front sides, `depth`
/// pixels down.
fn slab(shapes: &mut Vec<Shape>, top: [(f32, f32); 4], depth: f32, colors: (Hsla, Hsla, Hsla)) {
    let down = |p: (f32, f32)| (p.0, p.1 + depth);
    let [_, right, front, left] = top;
    shapes.push(Shape::Fill(
        vec![left, front, down(front), down(left)],
        colors.1,
    ));
    shapes.push(Shape::Fill(
        vec![front, right, down(right), down(front)],
        colors.2,
    ));
    shapes.push(Shape::Fill(top.to_vec(), colors.0));
}

/// A piece's round base at `at` (the middle of its top), `rx` pixels across.
fn base(shapes: &mut Vec<Shape>, p: &Palette, at: (f32, f32), rx: f32, ring: Hsla, ring_w: f32) {
    let ry = rx * 0.5;
    let depth = (rx * 0.2).max(2.0);
    shapes.push(Shape::Fill(
        ellipse((at.0 + rx * 0.06, at.1 + depth + 1.5), rx * 1.08, ry * 1.12),
        p.shadow,
    ));
    shapes.push(Shape::Fill(
        ellipse((at.0, at.1 + depth), rx, ry),
        p.base_side,
    ));
    shapes.push(Shape::Fill(
        vec![
            (at.0 - rx, at.1),
            (at.0 + rx, at.1),
            (at.0 + rx, at.1 + depth),
            (at.0 - rx, at.1 + depth),
        ],
        p.base_side,
    ));
    shapes.push(Shape::Fill(ellipse(at, rx, ry), p.base));
    shapes.push(Shape::Outline(
        ellipse(at, rx * 0.84, ry * 0.84),
        ring,
        ring_w,
        None,
    ));
}

#[derive(Clone, Copy)]
enum Role {
    Orchestrator,
    Coordinator,
    Worker,
}

/// The built-in piece for `role`, in `accent`.
fn builtin(cache: &mut HashMap<String, Arc<Image>>, role: Role, accent: Hsla) -> Arc<Image> {
    let (name, svg) = match role {
        Role::Orchestrator => ("orchestrator", ORCHESTRATOR_SVG),
        Role::Coordinator => ("coordinator", COORDINATOR_SVG),
        Role::Worker => ("worker", WORKER_SVG),
    };
    let white = hsla(0.0, 0.0, 1.0, 1.0);
    let black = hsla(0.0, 0.0, 0.0, 1.0);
    let main = hex(accent.into());
    let key = format!("builtin:{name}:{main}");
    cache
        .entry(key)
        .or_insert_with(|| {
            let svg = svg
                .replace("{{accent_light}}", &hex(mix(accent, white, 0.4)))
                .replace("{{accent_dark}}", &hex(mix(accent, black, 0.35)))
                .replace("{{accent}}", &main);
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone()
}

/// A project's own piece, read again when the file changes. `None` when it can't be read
/// or isn't an SVG.
fn from_file(cache: &mut HashMap<String, Arc<Image>>, path: &Path) -> Option<Arc<Image>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 1_000_000 {
        return None;
    }
    let key = format!("file:{}:{:?}", path.display(), meta.modified().ok());
    if let Some(image) = cache.get(&key) {
        return Some(image.clone());
    }
    let svg = sized(&std::fs::read_to_string(path).ok()?)?;
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
    cache.insert(key, image.clone());
    Some(image)
}

/// The range of `name="…"` (or `'…'`) in an SVG's opening tag, with the space before it,
/// and its value.
fn attr(tag: &str, name: &str) -> Option<(std::ops::Range<usize>, String)> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let start = from + i;
        from = start + name.len();
        let before = tag[..start].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
        let body = &rest[1..];
        let close = body.find(quote)?;
        let value_end = tag.len() - body.len() + close + 1;
        return Some((start - 1..value_end, body[..close].to_string()));
    }
    None
}

/// The SVG with its size set to 192 px on its longer side, so it stays sharp when a piece
/// is drawn large (pictures are rasterized at their own size). `None`: not an SVG.
fn sized(svg: &str) -> Option<String> {
    let start = svg.find("<svg")?;
    svg.rfind("</svg>")?;
    let end = start + svg[start..].find('>')?;
    let mut tag = svg[start..end].to_string();
    let number = |v: &str| v.trim().trim_end_matches("px").trim().parse::<f32>().ok();
    let view_box = attr(&tag, "viewBox").and_then(|(_, v)| {
        let n: Vec<f32> = v
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|s| s.parse().ok())
            .collect();
        (n.len() == 4 && n[2] > 0.0 && n[3] > 0.0).then(|| (n[2], n[3]))
    });
    let width = attr(&tag, "width").and_then(|(_, v)| number(&v));
    let height = attr(&tag, "height").and_then(|(_, v)| number(&v));
    let (w, h) = match (view_box, width, height) {
        (Some(vb), _, _) => vb,
        (None, Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
            tag.push_str(&format!(" viewBox=\"0 0 {w} {h}\""));
            (w, h)
        }
        _ => return Some(svg.to_string()),
    };
    for name in ["width", "height"] {
        if let Some((range, _)) = attr(&tag, name) {
            tag.replace_range(range, "");
        }
    }
    let scale = 192.0 / w.max(h);
    tag.push_str(&format!(
        " width=\"{:.0}\" height=\"{:.0}\"",
        w * scale,
        h * scale
    ));
    Some(format!("{}{tag}{}", &svg[..start], &svg[end..]))
}

/// One piece and what floats with it, anchored where it stands; sorted back to front.
struct Placed {
    depth: f32,
    el: AnyElement,
}

impl CommandCenter {
    /// The tabletop's layers, back to front: the board canvas, then the pieces.
    pub(super) fn tabletop_layers(
        &mut self,
        s: &Snapshot,
        l: &MapLayout,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let zoom = self.map.zoom.unwrap_or_else(|| fit(l, self.map.view()));
        let iso = Iso::new(&self.map, l, zoom);
        let pal = Palette::new(theme);
        // Pieces shrink less than the board, so they stay readable when it's zoomed out.
        let sz = (0.45 + zoom * 0.6).clamp(0.75, 1.4);
        let board_depth = BOARD_DEPTH * zoom.clamp(0.6, 1.2);
        let tile_depth = TILE_DEPTH * zoom.clamp(0.6, 1.2);
        let mut shapes: Vec<Shape> = Vec::new();

        // The table: its shadow, the framed board, the felt and its grid.
        let (bmin, bmax) = board_rect(l);
        let top = iso.quad(bmin, bmax, 0.0);
        let c = iso.at((bmin.x + bmax.x) / 2.0, (bmin.y + bmax.y) / 2.0);
        for (i, spread) in [1.0_f32, 1.025, 1.05].into_iter().enumerate() {
            let pts = top
                .iter()
                .map(|p| {
                    (
                        c.0 + (p.0 - c.0) * spread,
                        c.1 + (p.1 - c.1) * spread + board_depth + 10.0 + i as f32 * 4.0,
                    )
                })
                .collect();
            shapes.push(Shape::Fill(pts, pal.shadow.opacity(pal.shadow.a * 0.45)));
        }
        slab(
            &mut shapes,
            top,
            board_depth,
            (pal.frame, pal.frame_left, pal.frame_right),
        );
        let fmin = layout::Point::new(bmin.x + FRAME, bmin.y + FRAME);
        let fmax = layout::Point::new(bmax.x - FRAME, bmax.y - FRAME);
        let felt = iso.quad(fmin, fmax, 0.0);
        shapes.push(Shape::Fill(felt.to_vec(), pal.felt));
        // The frame's inner walls at the back, in shadow; its front edges catch the light.
        shapes.push(Shape::Line(felt[3], felt[0], pal.shadow, 2.0, None));
        shapes.push(Shape::Line(felt[0], felt[1], pal.shadow, 2.0, None));
        shapes.push(Shape::Line(top[3], top[2], pal.edge, 1.0, None));
        shapes.push(Shape::Line(top[2], top[1], pal.edge, 1.0, None));
        let mut gx = (fmin.x / CELL).ceil() * CELL;
        while gx < fmax.x {
            shapes.push(Shape::Line(
                iso.at(gx, fmin.y),
                iso.at(gx, fmax.y),
                pal.grid,
                1.0,
                None,
            ));
            gx += CELL;
        }
        let mut gy = (fmin.y / CELL).ceil() * CELL;
        while gy < fmax.y {
            shapes.push(Shape::Line(
                iso.at(fmin.x, gy),
                iso.at(fmax.x, gy),
                pal.grid,
                1.0,
                None,
            ));
            gy += CELL;
        }
        // Light pooled around the orchestrator.
        let center = iso.at(0.0, 0.0);
        for r in [74.0_f32, 54.0, 34.0] {
            let rx = r * zoom;
            shapes.push(Shape::Fill(ellipse(center, rx, rx * 0.5), pal.glow));
        }

        // Project tiles, raised off the felt.
        let mut placards = Vec::new();
        for plate in &l.plates {
            let Some(project) = s.project(&plate.project) else {
                continue;
            };
            let inset = 10.0;
            let min = layout::Point::new(
                plate.center.x - plate.w / 2.0 + inset,
                plate.center.y - plate.h / 2.0 + inset,
            );
            let max = layout::Point::new(
                plate.center.x + plate.w / 2.0 - inset,
                plate.center.y + plate.h / 2.0 - inset,
            );
            let q = iso.quad(min, max, tile_depth);
            let fade = |c: Hsla| if project.paused { c.opacity(0.5) } else { c };
            slab(
                &mut shapes,
                q,
                tile_depth,
                (fade(pal.tile), fade(pal.tile_left), fade(pal.tile_right)),
            );
            shapes.push(Shape::Line(q[3], q[2], pal.edge, 1.0, None));
            shapes.push(Shape::Line(q[2], q[1], pal.edge, 1.0, None));
            if project.linked {
                shapes.push(Shape::Outline(
                    q.to_vec(),
                    theme.muted_foreground.opacity(0.6),
                    1.0,
                    Some((5.0, 4.0)),
                ));
            }
            // The placard hangs on the tile's front corner (one project: the map's
            // bottom pill names it instead).
            let (fx, fy) = (q[2].0, q[2].1 + tile_depth + 6.0);
            if l.plates.len() < 2 {
                continue;
            }
            placards.push(
                h_flex()
                    .absolute()
                    .left(px(fx - 120.0))
                    .top(px(fy))
                    .w(px(240.0))
                    .justify_center()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .px_2()
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(theme.popover.opacity(0.92))
                            .border_1()
                            .border_color(theme.border)
                            .when(project.paused, |el| el.opacity(0.6))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(project.name.clone()),
                            )
                            .when(!project.stack.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(project.stack.clone()),
                                )
                            })
                            .when(project.linked, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("linked"),
                                )
                            })
                            .when(project.paused, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("paused"),
                                )
                            })
                            .when(!project.linked, |el| {
                                let pid = project.id.clone();
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "new-coordinator-{}",
                                        project.id
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip(format!("New coordinator in {}", project.name))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.new_coordinator(&pid, window, cx)
                                    })),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }

        // Where things stand, in pixels: on a tile when they're a project's.
        let ground = |node: &MapNode| -> Option<(f32, f32)> {
            let p = l.point(node)?;
            let (x, y) = iso.pt(p);
            Some(match node {
                MapNode::Coordinator(_) => (x, y - tile_depth),
                _ => (x, y),
            })
        };

        // Lines run along the table, under the pieces.
        let mut flowing = false;
        for line in derive::map_lines(s, now) {
            let (Some(a), Some(b)) = (ground(&line.from), ground(&line.to)) else {
                continue;
            };
            let c = line_color(&line.color(), theme).opacity(line.opacity());
            flowing |= line.dash().is_some();
            shapes.push(Shape::Line(a, b, pal.shadow, 3.5, None));
            shapes.push(Shape::Line(a, b, c, 1.8, line.dash()));
        }

        let mut pieces: Vec<Placed> = Vec::new();
        let mut pulsing = false;
        let selected = self.map.selected.clone();
        let hovered = self.map.hovered.clone();
        let this = cx.entity().downgrade();
        // Hovering a piece rings it and brightens its plate.
        let hover = |key: String| {
            let this = this.clone();
            move |on: &bool, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    if *on {
                        this.map.hovered = Some(key.clone());
                    } else if this.map.hovered.as_deref() == Some(key.as_str()) {
                        this.map.hovered = None;
                    } else {
                        return;
                    }
                    cx.notify();
                });
            }
        };
        let show_slugs = zoom >= 1.6;
        // Name plates go over every piece, so a ring of workers never hides one.
        let mut labels: Vec<AnyElement> = Vec::new();

        // The orchestrator: the project's own piece, else the built-in one.
        let orchestrator_icon = s
            .projects
            .iter()
            .find_map(|p| p.icons.orchestrator.as_deref())
            .and_then(|path| from_file(&mut self.map.pieces, path));
        let image = orchestrator_icon.unwrap_or_else(|| {
            builtin(
                &mut self.map.pieces,
                Role::Orchestrator,
                theme.sidebar_foreground,
            )
        });
        base(
            &mut shapes,
            &pal,
            center,
            30.0 * sz,
            theme.foreground.opacity(0.7),
            2.0,
        );
        let orch_hovered = hovered.as_deref() == Some("orchestrator");
        if orch_hovered {
            shapes.push(Shape::Outline(
                ellipse(center, 30.0 * sz * 1.3, 30.0 * sz * 0.65),
                theme.foreground.opacity(0.6),
                1.5,
                None,
            ));
        }
        let size = 92.0 * sz;
        let logo = crate::logo(cx);
        pieces.push(Placed {
            depth: center.1,
            el: div()
                .absolute()
                .left(px(center.0))
                .top(px(center.1))
                .child(
                    figure("piece-orchestrator", image, size)
                        .on_hover(hover("orchestrator".into())),
                )
                .into_any_element(),
        });
        labels.push(
            div()
                .absolute()
                .left(px(center.0))
                .top(px(center.1))
                .child(plate_label(
                    15.0 * sz + 8.0,
                    if orch_hovered {
                        theme.muted_foreground
                    } else {
                        theme.border
                    },
                    theme,
                    div()
                        .when_some(logo, |el, logo| {
                            el.child(img(logo).size(px(14.)).rounded(px(3.)))
                        })
                        .child("Orchestrator"),
                ))
                .into_any_element(),
        );

        // The dispatcher: a small gem floating beside it.
        let routing = derive::dispatcher_routing(s) > 0;
        let d = iso.pt(l.dispatcher);
        let lift = 26.0 * sz;
        let r = 6.0 * sz;
        shapes.push(Shape::Fill(ellipse(d, r * 1.2, r * 0.6), pal.shadow));
        let gem = if routing {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        let g = (d.0, d.1 - lift);
        shapes.push(Shape::Fill(
            vec![(g.0, g.1 - r * 1.4), (g.0 - r, g.1), (g.0, g.1 + r * 1.4)],
            gem,
        ));
        shapes.push(Shape::Fill(
            vec![(g.0, g.1 - r * 1.4), (g.0 + r, g.1), (g.0, g.1 + r * 1.4)],
            shade(gem, -0.25),
        ));
        if routing {
            shapes.push(Shape::Pulse(d, r * 1.6, theme.foreground.opacity(0.8)));
            pulsing = true;
        }
        pieces.push(Placed {
            depth: d.1,
            el: div()
                .id("dispatcher")
                .absolute()
                .left(px(g.0 - r * 1.5))
                .top(px(g.1 - r * 1.5))
                .size(px(r * 3.0))
                .cursor_pointer()
                .tooltip(tip(if routing {
                    "Dispatcher · routing: click to see what it's routing"
                } else {
                    "Dispatcher · idle"
                }))
                .on_click(cx.listener(|this, _, _, cx| this.open_dispatcher(cx)))
                .into_any_element(),
        });

        // Coordinators and their workers.
        let needs = derive::open_needs(s, now);
        for (id, p) in &l.coordinators {
            let Some(c) = s.coordinator(id) else {
                continue;
            };
            let project = s.project(&c.project);
            let icons = project.map(|p| &p.icons);
            let (x, y) = iso.pt(*p);
            let at = (x, y - tile_depth);
            let accent = identity(&c.id, theme);
            let is_selected = selected.as_deref() == Some(id.as_str());
            let is_hovered = hovered.as_deref() == Some(id.as_str());
            let emote = derive::emote(s, c, now);
            base(&mut shapes, &pal, at, 21.0 * sz, accent, 2.0);
            if is_hovered && !is_selected {
                shapes.push(Shape::Outline(
                    ellipse(at, 21.0 * sz * 1.28, 21.0 * sz * 0.64),
                    accent.opacity(0.9),
                    1.5,
                    None,
                ));
            }
            if is_selected {
                shapes.push(Shape::Outline(
                    ellipse(at, 21.0 * sz * 1.28, 21.0 * sz * 0.64),
                    theme.foreground,
                    1.5,
                    None,
                ));
            }
            if needs.iter().any(|n| n.coordinator == c.id) {
                shapes.push(Shape::Pulse(at, 21.0 * sz, color(Token::Warn, theme)));
                pulsing = true;
            }
            let image = icons
                .and_then(|i| i.coordinator.as_deref())
                .and_then(|path| from_file(&mut self.map.pieces, path))
                .unwrap_or_else(|| builtin(&mut self.map.pieces, Role::Coordinator, accent));
            let size = 62.0 * sz;
            let on_click = {
                let this = this.clone();
                let id = id.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.map.selected = if this.map.selected.as_deref() == Some(id.as_str()) {
                            None
                        } else {
                            Some(id.clone())
                        };
                        cx.notify();
                    });
                }
            };
            let health = gates.stats.then(|| derive::stats(s, c).health);
            // Shown while idle ("Show inactive coordinators"): dimmed.
            let idle = !derive::is_active(s, c);
            let workers = c.workers.len();
            pieces.push(Placed {
                depth: at.1,
                el: div()
                    .absolute()
                    .left(px(at.0))
                    .top(px(at.1))
                    .when(idle, |el| el.opacity(0.55))
                    .child(
                        figure(SharedString::from(format!("piece-{id}")), image, size)
                            .cursor_pointer()
                            .when(is_hovered, |el| el.top(px(-size * FEET - 3.0)))
                            .tooltip(tip(format!("{} · click for details", c.id)))
                            .on_hover(hover(id.clone()))
                            .on_click(on_click),
                    )
                    .child(marker(
                        SharedString::from(format!("marker-{id}")),
                        emote,
                        health,
                        size * FEET + 6.0,
                        gates,
                        theme,
                    ))
                    .into_any_element(),
            });
            labels.push(
                div()
                    .absolute()
                    .left(px(at.0))
                    .top(px(at.1))
                    .when(idle, |el| el.opacity(0.55))
                    .child(plate_label(
                        11.0 * sz + 8.0,
                        if is_selected {
                            theme.foreground
                        } else if is_hovered {
                            accent
                        } else {
                            theme.border
                        },
                        theme,
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            // The name, its workers when it has any (and the level).
                            .child(if gates.levels {
                                format!("{} · Lv {}", c.id, c.level)
                            } else {
                                c.id.clone()
                            })
                            .when(workers > 0, |el| {
                                el.child(
                                    div()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.muted_foreground)
                                        .child(format!("· {workers}")),
                                )
                            }),
                    ))
                    .into_any_element(),
            );

            // Workers stand in rings around it, on the same tile.
            for (w, off) in c.workers.iter().zip(worker_spots(c.workers.len())) {
                let (wx, wy) = iso.at(p.x + off.0, p.y + off.1);
                let at = (wx, wy - tile_depth);
                let status = derive::effective_status(s, c, w);
                let style = derive::unit_style(status);
                let ring_color = match status {
                    WorkerStatus::Running => theme.sidebar_foreground,
                    _ => style.ring.map_or(theme.border, |t| color(t, theme)),
                };
                base(&mut shapes, &pal, at, 10.0 * sz, ring_color, 1.5);
                let key = format!("worker:{}:{}", c.id, w.slug);
                let w_hovered = hovered.as_deref() == Some(key.as_str());
                if w_hovered {
                    shapes.push(Shape::Outline(
                        ellipse(at, 10.0 * sz * 1.45, 10.0 * sz * 0.72),
                        theme.foreground.opacity(0.8),
                        1.5,
                        None,
                    ));
                }
                if status == WorkerStatus::Running || status.is_waiting() {
                    shapes.push(Shape::Pulse(at, 10.0 * sz, ring_color));
                    pulsing = true;
                }
                let image = icons
                    .and_then(|i| i.worker.as_deref())
                    .and_then(|path| from_file(&mut self.map.pieces, path))
                    .unwrap_or_else(|| {
                        builtin(
                            &mut self.map.pieces,
                            Role::Worker,
                            agent_color(&w.agent, theme),
                        )
                    });
                let size = 30.0 * sz;
                let finished = matches!(status, WorkerStatus::Terminated | WorkerStatus::Failed);
                pieces.push(Placed {
                    depth: at.1,
                    el: div()
                        .absolute()
                        .left(px(at.0))
                        .top(px(at.1))
                        .when(finished, |el| el.opacity(0.55))
                        .child(
                            figure(
                                SharedString::from(format!("unit-{}-{}", c.id, w.slug)),
                                image,
                                size,
                            )
                            .cursor_pointer()
                            .when(w_hovered, |el| el.top(px(-size * FEET - 2.0)))
                            .tooltip(tip(format!(
                                "{}\nClick to open its chat",
                                text::worker_tooltip(s, c, w)
                            )))
                            .on_hover(hover(key.clone()))
                            .on_click({
                                let this = this.clone();
                                let (cid, slug) = (c.id.clone(), w.slug.clone());
                                move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.open_worker(cid.clone(), slug.clone(), cx)
                                    });
                                }
                            }),
                        )
                        .when(status.is_waiting(), |el| {
                            el.child(bubble("!", color(Token::Warn, theme), size * FEET + 4.0))
                        })
                        .when(status == WorkerStatus::Failed, |el| {
                            el.child(bubble("✕", color(Token::Bad, theme), size * FEET + 4.0))
                        })
                        .when(show_slugs, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(-45.))
                                    .top(px(5.0 * sz + 4.0))
                                    .w(px(90.))
                                    .text_center()
                                    .text_size(px(9.))
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(w.slug.clone()),
                            )
                        })
                        .into_any_element(),
                });
            }
        }

        pieces.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let shapes = Rc::new(shapes);
        let size = self.map.size.clone();
        let animate = gates.motion && (flowing || pulsing);
        let canvas = if animate {
            div()
                .absolute()
                .inset_0()
                .size_full()
                .with_animation(
                    "tabletop-flow",
                    Animation::new(Duration::from_millis(1600)).repeat(),
                    move |el, phase| el.child(board_canvas(shapes.clone(), size.clone(), phase)),
                )
                .into_any_element()
        } else {
            board_canvas(shapes, size, 0.0).into_any_element()
        };

        let mut layers = vec![canvas];
        layers.extend(placards);
        layers.extend(pieces.into_iter().map(|p| p.el));
        layers.extend(labels);
        layers
    }
}

/// Where `n` workers stand around their coordinator, in world units: rings of 8, 12, 16…
/// pieces, each ring a little farther out and turned half a step.
fn worker_spots(n: usize) -> Vec<(f32, f32)> {
    let mut spots = Vec::with_capacity(n);
    let mut ring = 0;
    while spots.len() < n {
        let cap = 8 + 4 * ring;
        let here = cap.min(n - spots.len());
        let r = 50.0 + 28.0 * ring as f32;
        let turn = if ring % 2 == 1 { 0.5 } else { 0.0 };
        for i in 0..here {
            let a = -TAU / 4.0 + TAU * (i as f32 + turn) / here as f32;
            spots.push((r * a.cos(), r * a.sin()));
        }
        ring += 1;
    }
    spots
}

/// A piece's picture, its feet at its anchor.
fn figure(id: impl Into<ElementId>, image: Arc<Image>, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .left(px(-size / 2.0))
        .top(px(-size * FEET))
        .size(px(size))
        .child(img(image).size_full().object_fit(ObjectFit::Contain))
}

/// The name plate under a piece, `below` pixels under its anchor.
fn plate_label(below: f32, border: Hsla, theme: &Theme, content: Div) -> Div {
    h_flex()
        .absolute()
        .left(px(-110.))
        .top(px(below))
        .w(px(220.))
        .justify_center()
        .child(
            content
                .flex()
                .gap_1()
                .items_center()
                .px_2()
                .py(px(1.))
                .rounded(px(8.))
                .bg(theme.popover.opacity(0.94))
                .border_1()
                .border_color(border)
                .text_xs()
                .whitespace_nowrap(),
        )
}

/// A small round marker floating `above` pixels over a piece's anchor.
fn bubble(glyph: &'static str, fill: Hsla, above: f32) -> Div {
    div()
        .absolute()
        .left(px(-7.))
        .top(px(-above - 14.))
        .size(px(14.))
        .rounded_full()
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .text_color(hsla(0.0, 0.0, 1.0, 1.0))
        .child(glyph)
}

/// Over a coordinator: its emote (as on the flat map's node) and, in Full, a health bar.
fn marker(
    id: SharedString,
    emote: Emote,
    health: Option<u8>,
    above: f32,
    gates: Gates,
    theme: &Theme,
) -> Stateful<Div> {
    let fill = emote.fill().map_or(theme.popover, |t| color(t, theme));
    let fg = if emote.fill().is_some() {
        hsla(0.0, 0.0, 1.0, 1.0)
    } else {
        theme.muted_foreground
    };
    div()
        .id(id)
        .absolute()
        .left(px(-30.))
        .top(px(-above - 18.))
        .w(px(60.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(3.))
        .tooltip(tip(text::emote_label(emote)))
        // Idle needs no badge: the piece is already dimmed, and a row of "zz" is noise.
        .when(emote != Emote::Idle, |el| {
            el.child(
                div()
                    .h(px(16.))
                    .min_w(px(16.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(fill)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(fg)
                    .child(if gates.glyphs { emote.glyph() } else { "" }),
            )
        })
        .when_some(health, |el, pct| {
            el.child(bar(
                pct,
                px(34.),
                if pct < 25 {
                    theme.danger
                } else {
                    theme.sidebar_foreground
                },
                theme,
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::{Iso, sized, worker_spots};

    #[test]
    fn a_small_svg_is_drawn_at_192_px_and_keeps_its_drawing() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><path stroke-width="2" d="M0 0"/></svg>"#;
        let out = sized(svg).unwrap();
        assert!(out.contains(r#"width="192" height="192""#), "{out}");
        assert!(out.contains(r#"viewBox="0 0 64 64""#));
        assert!(out.contains(r#"stroke-width="2""#));
        assert!(!out.contains(r#"width="64""#));
    }

    #[test]
    fn an_svg_without_a_view_box_gets_one_from_its_size() {
        let out = sized(r#"<svg width="32px" height="16px"><g/></svg>"#).unwrap();
        assert!(out.contains(r#"viewBox="0 0 32 16""#), "{out}");
        assert!(out.contains(r#"width="192" height="96""#), "{out}");
    }

    #[test]
    fn what_is_not_an_svg_is_not_a_piece() {
        assert!(sized("<html></html>").is_none());
        assert!(sized("<svg width='1'>").is_none());
    }

    #[test]
    fn many_workers_stand_in_more_than_one_ring() {
        let spots = worker_spots(16);
        assert_eq!(spots.len(), 16);
        let r = |p: &(f32, f32)| (p.0 * p.0 + p.1 * p.1).sqrt();
        assert!(spots[..8].iter().all(|p| (r(p) - 50.0).abs() < 0.01));
        assert!(spots[8..].iter().all(|p| (r(p) - 78.0).abs() < 0.01));
        assert!(worker_spots(0).is_empty());
    }

    #[test]
    fn the_board_turns_the_layout_45_degrees_at_2_to_1() {
        let iso = Iso {
            zoom: 1.0,
            origin: (0.0, 0.0),
        };
        let (x, y) = iso.at(100.0, 0.0);
        assert!((x - 70.71).abs() < 0.1 && (y - 35.36).abs() < 0.1);
        let (x, y) = iso.at(0.0, 100.0);
        assert!((x + 70.71).abs() < 0.1 && (y - 35.36).abs() < 0.1);
    }
}
