//! The iso pieces the Command Center's map draws with: the faint 2:1 grid behind it and
//! the baked pedestal sprite a coordinator stands on in Full.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use image::{Frame, RgbaImage};

/// The pedestal sprite, baked once: normal and dimmed (paused).
pub struct PlateSprites {
    pub normal: Arc<RenderImage>,
    pub dimmed: Arc<RenderImage>,
}

impl PlateSprites {
    pub fn bake() -> Self {
        Self {
            normal: Arc::new(bake_iso_squircle_sprite(0.13, 1.0)),
            dimmed: Arc::new(bake_iso_squircle_sprite(0.13, 0.30)),
        }
    }
}

#[inline]
fn iso_squircle_sdf(px: f32, py: f32, cx: f32, cy: f32, rx: f32, ry: f32, corner: f32) -> f32 {
    let dx = (px - cx).abs() / (rx - corner);
    let dy = (py - cy).abs() / (ry - corner);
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

            let mut r = 0.0_f32;
            let mut g = 0.0_f32;
            let mut b = 0.0_f32;
            let mut a = 0.0_f32;

            if d_sh < 14.0 {
                let sh_cov = (1.0 - ((d_sh + 4.0) / 18.0).clamp(0.0, 1.0)).powi(2);
                a = sh_cov * 0.44;
            }

            let cov_bot = (1.0 - (d_bot + 0.5).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            if cov_bot > 0.0 {
                let side_lum = if fx < cx { 0.068 } else { 0.105 };
                r = side_lum * 0.94;
                g = side_lum * 0.96;
                b = side_lum * 1.12;
                a = a.max(cov_bot);
            }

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
            let premul = final_a as f32 / 255.0;
            let pr = (r * 255.0 * premul).clamp(0.0, 255.0) as u8;
            let pg = (g * 255.0 * premul).clamp(0.0, 255.0) as u8;
            let pb = (b * 255.0 * premul).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, image::Rgba([pb, pg, pr, final_a]));
        }
    }

    RenderImage::new([Frame::new(img)])
}

#[derive(IntoElement)]
pub struct IsoGridCanvas {
    pub cam_x: f32,
    pub cam_y: f32,
    pub cam_scale: f32,
}

impl RenderOnce for IsoGridCanvas {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let cam_x = self.cam_x;
        let cam_y = self.cam_y;
        let cam_scale = self.cam_scale;
        let line_col = cx.theme().foreground.opacity(0.06);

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

                let mut pb = PathBuilder::stroke(px(1.0));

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
