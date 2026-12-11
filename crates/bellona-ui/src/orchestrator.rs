use std::sync::Arc;
use std::time::Instant;

use bellona_core::DiscoveredDomain;
use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use image::{Frame, RgbaImage};

use crate::components::{colors, radius};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HoveredUnit {
    Orchestrator,
    Coordinator(usize),
    Worker(usize),
}

#[derive(Clone, Copy)]
pub struct CameraAnim {
    pub start_x: f32,
    pub start_y: f32,
    pub start_scale: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub target_scale: f32,
    pub started_at: Instant,
    pub duration_ms: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnitAvatar {
    Crown,
    Sword,
    Shield,
    Zap,
    Terminal,
    Bot,
}

impl UnitAvatar {
    pub fn icon(self) -> IconName {
        match self {
            UnitAvatar::Crown => IconName::Sparkles,
            UnitAvatar::Sword => IconName::CodeXml,
            UnitAvatar::Shield => IconName::ShieldCheck,
            UnitAvatar::Zap => IconName::Zap,
            UnitAvatar::Terminal => IconName::Terminal,
            UnitAvatar::Bot => IconName::Bot,
        }
    }

    pub fn next(self) -> Self {
        match self {
            UnitAvatar::Crown => UnitAvatar::Sword,
            UnitAvatar::Sword => UnitAvatar::Shield,
            UnitAvatar::Shield => UnitAvatar::Zap,
            UnitAvatar::Zap => UnitAvatar::Terminal,
            UnitAvatar::Terminal => UnitAvatar::Bot,
            UnitAvatar::Bot => UnitAvatar::Crown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UnitAvatar::Crown => "Orchestrator",
            UnitAvatar::Sword => "Builder",
            UnitAvatar::Shield => "Guardian",
            UnitAvatar::Zap => "Scout",
            UnitAvatar::Terminal => "Runner",
            UnitAvatar::Bot => "Worker",
        }
    }
}

#[derive(Clone)]
pub struct CoordinatorCluster {
    pub name: SharedString,
    pub count_badge: SharedString,
    pub x: f32,
    pub y: f32,
    pub accent: Rgba,
    pub avatar: UnitAvatar,
    pub worker_indices: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum DragMode {
    Pan {
        start_x: f32,
        start_y: f32,
        orig_cam_x: f32,
        orig_cam_y: f32,
        moved: bool,
    },
    Orchestrator {
        start_x: f32,
        start_y: f32,
        orig_x: f32,
        orig_y: f32,
        moved: bool,
    },
    Coordinator {
        idx: usize,
        start_x: f32,
        start_y: f32,
        orig_x: f32,
        orig_y: f32,
        moved: bool,
    },
}

pub struct PlateSprites {
    pub normal: Arc<RenderImage>,
    pub selected: Arc<RenderImage>,
    pub dimmed: Arc<RenderImage>,
}

impl PlateSprites {
    pub fn bake() -> Self {
        Self {
            normal: Arc::new(bake_iso_squircle_sprite(0.13, 1.0)),
            selected: Arc::new(bake_iso_squircle_sprite(0.17, 1.0)),
            dimmed: Arc::new(bake_iso_squircle_sprite(0.13, 0.30)),
        }
    }
}

/// Evaluates signed distance to an isometric squircle (rotated 2:1 diamond with smooth rounded corners).
#[inline]
fn iso_squircle_sdf(px: f32, py: f32, cx: f32, cy: f32, rx: f32, ry: f32, corner: f32) -> f32 {
    let dx = (px - cx).abs() / (rx - corner);
    let dy = (py - cy).abs() / (ry - corner);
    // L1 diamond distance with smooth quadratic corner rounding
    let d = (dx + dy - 1.0) * (rx.min(ry) * 0.7);
    d - corner * 0.55
}

fn bake_iso_squircle_sprite(top_lum: f32, alpha_mul: f32) -> RenderImage {
    let w = 280u32;
    let h = 184u32;
    let cx = (w as f32) * 0.5;
    let cy = (h as f32) * 0.42;
    let rx = 116.0_f32;
    let ry = 60.0_f32;
    let thick = 18.0_f32;
    let corner = 16.0_f32;

    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            let d_top = iso_squircle_sdf(fx, fy, cx, cy, rx, ry, corner);
            let d_bot = iso_squircle_sdf(fx, fy, cx, cy + thick, rx, ry, corner);
            let d_sh = iso_squircle_sdf(fx, fy, cx, cy + thick + 12.0, rx + 8.0, ry + 5.0, corner);

            // Soft ground shadow
            let mut r = 0.0_f32;
            let mut g = 0.0_f32;
            let mut b = 0.0_f32;
            let mut a = 0.0_f32;

            if d_sh < 14.0 {
                let sh_cov = (1.0 - ((d_sh + 4.0) / 18.0).clamp(0.0, 1.0)).powi(2);
                a = sh_cov * 0.44;
            }

            // Extruded 3D bevel slab (darker left, medium right)
            let cov_bot = (1.0 - (d_bot + 0.5).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            if cov_bot > 0.0 {
                let side_lum = if fx < cx { 0.068 } else { 0.105 };
                r = side_lum * 0.94;
                g = side_lum * 0.96;
                b = side_lum * 1.12;
                a = a.max(cov_bot);
            }

            // Top brushed-graphite squircle face
            let cov_top = (1.0 - (d_top + 0.5).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            if cov_top > 0.0 {
                let tr = top_lum * 0.95;
                let tg = top_lum * 0.97;
                let tb = top_lum * 1.12;
                r = r * (1.0 - cov_top) + tr * cov_top;
                g = g * (1.0 - cov_top) + tg * cov_top;
                b = b * (1.0 - cov_top) + tb * cov_top;
                a = a.max(cov_top);
            }

            let final_a = (a * alpha_mul * 255.0).clamp(0.0, 255.0) as u8;
            // GPUI RenderImage expects premultiplied BGRA in Frame::new(RgbaImage) -> RenderImage::new converts RGBA->BGRA?
            // Note: Frame::new takes RGBA, and RenderImage stores BGRA; let's write RGBA and swap R/B!
            let premul = final_a as f32 / 255.0;
            let pr = (r * 255.0 * premul).clamp(0.0, 255.0) as u8;
            let pg = (g * 255.0 * premul).clamp(0.0, 255.0) as u8;
            let pb = (b * 255.0 * premul).clamp(0.0, 255.0) as u8;
            // GPUI RenderImage stores BGRA channels in the underlying buffer:
            img.put_pixel(x, y, image::Rgba([pb, pg, pr, final_a]));
        }
    }

    RenderImage::new([Frame::new(img)])
}

pub struct OrchestratorState {
    pub root_x: f32,
    pub root_y: f32,
    pub root_avatar: UnitAvatar,
    pub clusters: Vec<CoordinatorCluster>,
    pub expanded_cluster: Option<usize>,
    pub expand_progress: f32,
    pub hover_progress: f32,
    pub pulse_phase: f32,
    pub last_tick: Instant,
    pub cam_x: f32,
    pub cam_y: f32,
    pub cam_scale: f32,
    pub zoom_label: SharedString,
    pub drag: Option<DragMode>,
    pub hovered: Option<HoveredUnit>,
    pub anim: Option<CameraAnim>,
    pub anim_gen: u64,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub sprites: PlateSprites,
}

pub const WORLD_W: f32 = 1360.0;
pub const WORLD_H: f32 = 820.0;

impl OrchestratorState {
    pub fn new() -> Self {
        Self::from_domains(&[])
    }

    pub fn from_domains(domains: &[DiscoveredDomain]) -> Self {
        let clusters = Self::layout_clusters(domains);
        Self {
            root_x: 680.0,
            root_y: 440.0,
            root_avatar: UnitAvatar::Crown,
            clusters,
            expanded_cluster: None,
            expand_progress: 0.0,
            hover_progress: 0.0,
            pulse_phase: 0.0,
            last_tick: Instant::now(),
            cam_x: 100.0,
            cam_y: 40.0,
            cam_scale: 0.72,
            zoom_label: "72%".into(),
            drag: None,
            hovered: None,
            anim: None,
            anim_gen: 0,
            canvas_w: 920.0,
            canvas_h: 640.0,
            sprites: PlateSprites::bake(),
        }
    }

    fn cluster_coords(idx: usize, total: usize) -> (f32, f32) {
        let center_x = 680.0_f32;
        let center_y = 440.0_f32;
        // Arrange Coordinators in concentric radial orbits around the centered Orchestrator.
        let mut ring = 0usize;
        let mut start = 0usize;
        loop {
            let cap = 8 + ring * 8;
            if idx < start + cap {
                let in_ring = idx - start;
                let count_in_ring = (total - start).min(cap).max(1);
                let angle = (in_ring as f32 / count_in_ring as f32) * std::f32::consts::TAU
                    - std::f32::consts::FRAC_PI_2
                    + (ring as f32) * 0.22;
                let base_r = 250.0 + (ring as f32) * 185.0;
                let x = center_x + angle.cos() * base_r * 1.28;
                let y = center_y + angle.sin() * base_r * 0.86;
                return (x, y);
            }
            start += cap;
            ring += 1;
        }
    }

    fn layout_clusters(domains: &[DiscoveredDomain]) -> Vec<CoordinatorCluster> {
        let accents = [
            colors::signal_green(),
            rgb(0x60a5fa),
            colors::signal_amber(),
            colors::signal_crimson_fg(),
        ];
        let avatars = [
            UnitAvatar::Shield,
            UnitAvatar::Sword,
            UnitAvatar::Zap,
            UnitAvatar::Terminal,
            UnitAvatar::Bot,
        ];
        let total = domains.len();
        domains
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (x, y) = Self::cluster_coords(i, total);
                CoordinatorCluster {
                    name: d.name.clone().into(),
                    count_badge: "0".into(),
                    x,
                    y,
                    accent: accents[i % accents.len()],
                    avatar: avatars[i % avatars.len()],
                    worker_indices: Vec::new(),
                }
            })
            .collect()
    }

    /// Returns `true` if a high-rate 120fps transition is currently active.
    pub fn is_transitioning(&self) -> bool {
        if self.anim.is_some() {
            return true;
        }
        let target_exp = if self.expanded_cluster.is_some() { 1.0 } else { 0.0 };
        if (target_exp - self.expand_progress).abs() > 0.01 {
            return true;
        }
        let target_hov = if self.hovered.is_some() { 1.0 } else { 0.0 };
        (target_hov - self.hover_progress).abs() > 0.01
    }

    pub fn update_zoom_label(&mut self) {
        self.zoom_label = format!("{}%", (self.cam_scale * 100.0).round() as i32).into();
    }

    /// Advances ambient edge pulses, smooth fan-out reveal, and hover lift smoothly.
    pub fn tick_ambient(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;

        self.pulse_phase = (self.pulse_phase + dt * 0.42) % 1.0;

        let target_exp = if self.expanded_cluster.is_some() { 1.0 } else { 0.0 };
        self.expand_progress += (target_exp - self.expand_progress) * (dt * 14.0).min(1.0);

        let target_hov = if self.hovered.is_some() { 1.0 } else { 0.0 };
        self.hover_progress += (target_hov - self.hover_progress) * (dt * 18.0).min(1.0);
    }

    fn start_anim(&mut self, target_x: f32, target_y: f32, target_scale: f32, duration_ms: f32) -> u64 {
        self.anim_gen = self.anim_gen.wrapping_add(1);
        self.anim = Some(CameraAnim {
            start_x: self.cam_x,
            start_y: self.cam_y,
            start_scale: self.cam_scale,
            target_x,
            target_y,
            target_scale,
            started_at: Instant::now(),
            duration_ms,
        });
        self.anim_gen
    }

    pub fn cancel_anim(&mut self) {
        self.anim_gen = self.anim_gen.wrapping_add(1);
        self.anim = None;
    }

    /// Advances the active ease-out camera animation. Returns `true` if still animating.
    pub fn tick_anim(&mut self) -> bool {
        let Some(a) = self.anim else {
            return false;
        };
        let elapsed = a.started_at.elapsed().as_secs_f32() * 1000.0;
        let t = (elapsed / a.duration_ms).clamp(0.0, 1.0);
        // Cubic ease-out: fast responsive start, silky smooth deceleration
        let ease = 1.0 - (1.0 - t).powi(3);
        self.cam_x = a.start_x + (a.target_x - a.start_x) * ease;
        self.cam_y = a.start_y + (a.target_y - a.start_y) * ease;
        self.cam_scale = a.start_scale + (a.target_scale - a.start_scale) * ease;
        self.update_zoom_label();
        if t >= 1.0 {
            self.anim = None;
            false
        } else {
            true
        }
    }

    pub fn auto_align(&mut self) -> u64 {
        self.root_x = 680.0;
        self.root_y = 440.0;
        let total = self.clusters.len();
        for (i, c) in self.clusters.iter_mut().enumerate() {
            let (x, y) = Self::cluster_coords(i, total);
            c.x = x;
            c.y = y;
        }
        self.expanded_cluster = None;
        self.reset_camera()
    }

    pub fn reset_camera(&mut self) -> u64 {
        self.start_anim(100.0, 40.0, 0.72, 260.0)
    }

    pub fn semantic_zoom_to(&mut self, idx: usize) -> u64 {
        if self.expanded_cluster == Some(idx) {
            self.expanded_cluster = None;
            return self.reset_camera();
        }
        self.expanded_cluster = Some(idx);
        self.expand_progress = 0.05;
        if let Some(c) = self.clusters.get(idx) {
            let target_scale = 0.96;
            let tx = (self.canvas_w * 0.5) - c.x * target_scale;
            let ty = (self.canvas_h * 0.20) - c.y * target_scale;
            self.start_anim(tx, ty, target_scale, 280.0)
        } else {
            self.anim_gen
        }
    }

    pub fn step_zoom(&mut self, delta: f32) -> u64 {
        let base_scale = self.anim.map_or(self.cam_scale, |a| a.target_scale);
        let base_x = self.anim.map_or(self.cam_x, |a| a.target_x);
        let base_y = self.anim.map_or(self.cam_y, |a| a.target_y);

        let new_scale = (base_scale + delta).clamp(0.55, 1.9);
        let cx = self.canvas_w * 0.5;
        let cy = self.canvas_h * 0.5;
        let world_cx = (cx - base_x) / base_scale;
        let world_cy = (cy - base_y) / base_scale;
        let tx = cx - world_cx * new_scale;
        let ty = cy - world_cy * new_scale;
        self.start_anim(tx, ty, new_scale, 130.0)
    }

    pub fn world_to_screen(&self, wx: f32, wy: f32) -> (f32, f32) {
        (
            self.cam_x + wx * self.cam_scale,
            self.cam_y + wy * self.cam_scale,
        )
    }

    pub fn is_visible(&self, sx: f32, sy: f32, margin: f32) -> bool {
        sx >= -margin
            && sx <= self.canvas_w + margin
            && sy >= -margin
            && sy <= self.canvas_h + margin
    }

    pub fn worker_world_positions(&self, cmd_idx: usize) -> Vec<(usize, f32, f32)> {
        let Some(c) = self.clusters.get(cmd_idx) else {
            return Vec::new();
        };
        let count = c.worker_indices.len();
        let ease = 1.0 - (1.0 - self.expand_progress).powi(3);
        let cols = if count <= 6 { count.max(1) } else { 6 };
        let spacing_x = 122.0 * ease;
        let spacing_y = 86.0 * ease;
        c.worker_indices
            .iter()
            .enumerate()
            .map(|(i, &w_idx)| {
                let row = i / cols;
                let col = i % cols;
                let row_items = if (row + 1) * cols <= count {
                    cols
                } else {
                    count - row * cols
                };
                let row_start_x = c.x - ((row_items.saturating_sub(1)) as f32 * spacing_x) * 0.5;
                let stagger = if row % 2 == 1 { 26.0 * ease } else { 0.0 };
                (
                    w_idx,
                    row_start_x + (col as f32) * spacing_x + stagger,
                    c.y + (110.0 + (row as f32) * spacing_y) * ease,
                )
            })
            .collect()
    }
}

/// Helper to build a rounded-corner isometric diamond path (smooth squircle corners).
fn build_rounded_diamond(cx: f32, cy: f32, rx: f32, ry: f32, corner_ratio: f32) -> PathBuilder {
    let t = corner_ratio.clamp(0.05, 0.25);
    let top = (cx, cy - ry);
    let right = (cx + rx, cy);
    let bottom = (cx, cy + ry);
    let left = (cx - rx, cy);

    let lerp = |a: (f32, f32), b: (f32, f32), k: f32| -> Point<Pixels> {
        point(px(a.0 + (b.0 - a.0) * k), px(a.1 + (b.1 - a.1) * k))
    };

    let mut pb = PathBuilder::fill();
    pb.move_to(lerp(left, top, 1.0 - t));
    pb.curve_to(lerp(top, right, t), point(px(top.0), px(top.1)));
    pb.line_to(lerp(top, right, 1.0 - t));
    pb.curve_to(lerp(right, bottom, t), point(px(right.0), px(right.1)));
    pb.line_to(lerp(right, bottom, 1.0 - t));
    pb.curve_to(lerp(bottom, left, t), point(px(bottom.0), px(bottom.1)));
    pb.line_to(lerp(bottom, left, 1.0 - t));
    pb.curve_to(lerp(left, top, t), point(px(left.0), px(left.1)));
    pb.close();
    pb
}

/// Paints a true 2.5D Isometric Squircle Plate (soft ground shadow + 3D extruded bevels + matte top face, zero outer stroke).
pub fn paint_iso_diamond(
    window: &mut Window,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    thickness: f32,
    _accent: Rgba,
    selected: bool,
    dimmed: bool,
) {
    let alpha_mul = if dimmed { 0.30 } else { 1.0 };
    let r_corner = 0.14_f32;

    // 1. Soft multi-layered isometric ground shadow underneath
    let sh_off = thickness + 8.0;
    if let Ok(p) = build_rounded_diamond(cx, cy + sh_off, rx + 4.0, ry + 2.5, r_corner).build() {
        window.paint_path(p, hsla(0.0, 0.0, 0.0, 0.34 * alpha_mul));
    }
    if let Ok(p) = build_rounded_diamond(cx, cy + sh_off + 3.0, rx + 8.0, ry + 5.0, r_corner).build() {
        window.paint_path(p, hsla(0.0, 0.0, 0.0, 0.16 * alpha_mul));
    }

    // 2. 3D Extruded Bevel Slab (bottom squircle + left/right side walls)
    if let Ok(p) = build_rounded_diamond(cx, cy + thickness, rx, ry, r_corner).build() {
        window.paint_path(p, hsla(0.67, 0.10, 0.065, alpha_mul));
    }
    let mut left_wall = PathBuilder::fill();
    left_wall.add_polygon(
        &[
            point(px(cx - rx * (1.0 - r_corner * 0.5)), px(cy + ry * r_corner * 0.5)),
            point(px(cx), px(cy + ry)),
            point(px(cx), px(cy + ry + thickness)),
            point(px(cx - rx * (1.0 - r_corner * 0.5)), px(cy + ry * r_corner * 0.5 + thickness)),
        ],
        true,
    );
    if let Ok(p) = left_wall.build() {
        window.paint_path(p, hsla(0.67, 0.10, 0.07, alpha_mul));
    }
    let mut right_wall = PathBuilder::fill();
    right_wall.add_polygon(
        &[
            point(px(cx), px(cy + ry)),
            point(px(cx + rx * (1.0 - r_corner * 0.5)), px(cy + ry * r_corner * 0.5)),
            point(px(cx + rx * (1.0 - r_corner * 0.5)), px(cy + ry * r_corner * 0.5 + thickness)),
            point(px(cx), px(cy + ry + thickness)),
        ],
        true,
    );
    if let Ok(p) = right_wall.build() {
        window.paint_path(p, hsla(0.67, 0.10, 0.105, alpha_mul));
    }

    // 3. Top brushed-graphite squircle face (no harsh outline!)
    if let Ok(p) = build_rounded_diamond(cx, cy, rx, ry, r_corner).build() {
        let lum = if selected { 0.16 } else { 0.13 };
        window.paint_path(p, hsla(0.67, 0.10, lum, alpha_mul));
    }
}

/// Renders an interactive overlay plate with the unit figure standing on top of the 2.5D diamond
/// platform and a compact pill label below.
pub fn render_iso_plate(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    badge: impl Into<SharedString>,
    avatar: UnitAvatar,
    accent: Rgba,
    dimmed: bool,
    scale: f32,
    custom_svg: Option<&std::path::Path>,
) -> Stateful<Div> {
    let s = scale.clamp(0.82, 1.28);
    let w = 136.0 * s;
    let h = 104.0 * s;

    div()
        .id(id)
        .w(px(w))
        .h(px(h))
        .flex()
        .flex_col()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .cursor_pointer()
        .when(dimmed, |this| this.opacity(0.30))
        // Standing unit figure (with ground shadow; larger when pure SVG without diamond)
        .child(
            div()
                .relative()
                .w(px(if custom_svg.is_some() { 44.0 * s } else { 40.0 * s }))
                .h(px(if custom_svg.is_some() { 44.0 * s } else { 40.0 * s }))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .absolute()
                        .bottom(px(1.0))
                        .w(px(28.0 * s))
                        .h(px(6.0 * s))
                        .rounded_full()
                        .bg(rgba(0x00000075)),
                )
                .child(match custom_svg {
                    Some(path) => svg()
                        .external_path(path.display().to_string())
                        .size(px(38.0 * s))
                        .text_color(accent)
                        .into_any_element(),
                    None => div()
                        .text_color(accent)
                        .text_size(px(24.0 * s))
                        .child(avatar.icon())
                        .into_any_element(),
                }),
        )
        // Clean compact pill label below diamond
        .child(
            h_flex()
                .gap(px(5.0))
                .items_center()
                .px(px(8.0))
                .py(px(2.5))
                .rounded(px(99.0))
                .bg(rgba(0x141418eb))
                .border_1()
                .border_color(rgba(0x2a2a33ff))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors::text_primary())
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(accent)
                        .child(badge.into()),
                ),
        )
}

/// Isometric diamond terrain grid painted across the Orchestrator island.
#[derive(IntoElement)]
pub struct IsoGridCanvas {
    pub cam_x: f32,
    pub cam_y: f32,
    pub cam_scale: f32,
}

impl RenderOnce for IsoGridCanvas {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let cam_x = self.cam_x;
        let cam_y = self.cam_y;
        let cam_scale = self.cam_scale;

        canvas(
            |_bounds, _win, _cx| {},
            move |bounds, _, window, _cx| {
                let x0: f32 = bounds.origin.x.into();
                let y0: f32 = bounds.origin.y.into();
                let w: f32 = bounds.size.width.into();
                let h: f32 = bounds.size.height.into();

                let tile_w = 56.0 * cam_scale.clamp(0.6, 1.8);
                let tile_h = 30.0 * cam_scale.clamp(0.6, 1.8);
                let off_x = cam_x.rem_euclid(tile_w);
                let off_y = cam_y.rem_euclid(tile_h);

                let line_col = hsla(0.0, 0.0, 1.0, 0.036);
                let mut pb = PathBuilder::stroke(px(1.0));

                // Isometric diagonal lines (top-left -> bottom-right and top-right -> bottom-left)
                let cols = (w / tile_w).ceil() as i32 + 4;
                let rows = (h / tile_h).ceil() as i32 + 4;
                let span = cols + rows;

                for k in -rows..=span {
                    let sx = x0 + off_x + (k as f32) * tile_w;
                    let sy = y0 + off_y - tile_h;
                    let ex = sx - (rows as f32 + 2.0) * (tile_w * 0.5);
                    let ey = sy + (rows as f32 + 2.0) * (tile_h * 0.5) * 2.0;
                    pb.move_to(point(px(sx), px(sy)));
                    pb.line_to(point(px(ex), px(ey)));

                    let ex2 = sx + (rows as f32 + 2.0) * (tile_w * 0.5);
                    pb.move_to(point(px(sx), px(sy)));
                    pb.line_to(point(px(ex2), px(ey)));
                }

                if let Ok(path) = pb.build() {
                    window.paint_path(path, line_col);
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

/// Renders the tactical Minimap in the bottom-left corner of the Orchestrator canvas.
pub fn render_minimap(orch: &OrchestratorState) -> impl IntoElement {
    let map_w = 178.0_f32;
    let map_h = 112.0_f32;
    let world_w = WORLD_W;
    let world_h = WORLD_H;

    let dict_x = (orch.root_x / world_w).clamp(0.05, 0.95) * map_w;
    let dict_y = (orch.root_y / world_h).clamp(0.08, 0.92) * map_h;

    let vis_w_world = orch.canvas_w / orch.cam_scale;
    let vis_h_world = orch.canvas_h / orch.cam_scale;
    let vis_x_world = -orch.cam_x / orch.cam_scale;
    let vis_y_world = -orch.cam_y / orch.cam_scale;

    let vp_x = ((vis_x_world / world_w) * map_w).clamp(2.0, (map_w - 18.0).max(2.0));
    let vp_y = ((vis_y_world / world_h) * map_h).clamp(2.0, (map_h - 16.0).max(2.0));
    let vp_w = ((vis_w_world / world_w) * map_w).clamp(16.0, (map_w - vp_x - 2.0).max(16.0));
    let vp_h = ((vis_h_world / world_h) * map_h).clamp(14.0, (map_h - vp_y - 2.0).max(14.0));

    let cluster_dots: Vec<(f32, f32, Rgba)> = orch
        .clusters
        .iter()
        .map(|c| {
            (
                (c.x / world_w).clamp(0.05, 0.95) * map_w,
                (c.y / world_h).clamp(0.08, 0.92) * map_h,
                c.accent,
            )
        })
        .collect();

    div()
        .relative()
        .w(px(map_w))
        .h(px(map_h))
        .rounded(radius::ISLAND)
        .bg(rgba(0x141418eb))
        .shadow_lg()
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left(px(vp_x))
                .top(px(vp_y))
                .w(px(vp_w))
                .h(px(vp_h))
                .rounded(px(4.0))
                .bg(rgba(0xffffff14)),
        )
        .child(
            div()
                .absolute()
                .left(px(dict_x - 4.0))
                .top(px(dict_y - 4.0))
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .bg(colors::signal_amber()),
        )
        .children(cluster_dots.into_iter().map(|(dx, dy, col)| {
            div()
                .absolute()
                .left(px(dx - 3.5))
                .top(px(dy - 3.5))
                .w(px(7.0))
                .h(px(7.0))
                .rounded_full()
                .bg(col)
        }))
}
