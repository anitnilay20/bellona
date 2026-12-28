//! Bellona's product icon, "In flight · Dusk mint", drawn live: a leader bot
//! and five followers bank toward the upper right with three short trails.
//!
//! Every part is painted from the icon's 120-unit geometry (the same numbers
//! as `assets/bellona-icon.svg`), so each bot, trail and the pair of eyes can
//! move on its own. The state shows what is happening:
//!
//! | State     | When                                   |
//! |-----------|----------------------------------------|
//! | Needs you | at least one item is waiting on you    |
//! | Paused    | workers are paused                     |
//! | Working   | the orchestrator is busy with a request |
//! | Idle      | otherwise                              |
//!
//! Launch (app start, a quest dispatched), All done (a quest merged), Hover
//! dart and Barrel roll (a click) are one-shots that play over the state.
//! Under reduce motion nothing moves; Needs you keeps its yellow eyes and
//! badge. Loops stop while the window is in the background.

use std::f32::consts::PI;
use std::time::Duration;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::motion::{self, clock};

/// What the logo shows, in priority order: Needs you > Paused > Working > Idle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogoState {
    #[default]
    Idle,
    Working,
    Paused,
    NeedsYou,
}

impl LogoState {
    /// The state for these facts, by the priority above.
    pub fn from(needs: usize, paused: bool, working: bool) -> Self {
        if needs > 0 {
            Self::NeedsYou
        } else if paused {
            Self::Paused
        } else if working {
            Self::Working
        } else {
            Self::Idle
        }
    }
}

/// The one-shots in flight, as start times from [`motion::clock`]. A global,
/// so anything in the app can fire one.
#[derive(Default, Clone, Copy)]
pub struct LogoShots {
    launch: Option<f32>,
    wave: Option<f32>,
    dart: Option<f32>,
    roll: Option<f32>,
}

impl Global for LogoShots {}

fn fire(cx: &mut App, set: impl FnOnce(&mut LogoShots, f32)) {
    if cx.reduce_motion() {
        return;
    }
    let now = clock();
    let mut shots = cx.try_global::<LogoShots>().copied().unwrap_or_default();
    set(&mut shots, now);
    cx.set_global(shots);
    cx.refresh_windows();
}

/// The squad flies off and comes back: at app start and when a quest is dispatched.
pub fn launch(cx: &mut App) {
    fire(cx, |s, now| s.launch = Some(now));
}

/// A wave runs down the ranks: a quest merged.
pub fn all_done(cx: &mut App) {
    fire(cx, |s, now| s.wave = Some(now));
}

const LAUNCH: f32 = 2.2;
const WAVE: f32 = 0.15 * 2.0 + 0.5;
const DART: f32 = 1.1;
const ROLL: f32 = 1.8;

/// The live logo: a `size` tile in a slot 1.2 times as big (the ring of
/// Needs you shows in the slot's margin).
pub struct BellonaLogo {
    state: LogoState,
    size: Pixels,
    interactive: bool,
    /// Shows its state only and ignores the app's one-shots (About, Welcome: Idle).
    idle_only: bool,
    tooltip: Option<SharedString>,
    frame_pending: bool,
    _activation: Option<Subscription>,
}

impl BellonaLogo {
    /// A logo of `size` (the tile), redrawn when the window comes to the front.
    pub fn new(size: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        Self {
            state: LogoState::Idle,
            size,
            interactive: false,
            idle_only: false,
            tooltip: None,
            frame_pending: false,
            _activation: Some(activation),
        }
    }

    /// Darts on hover, rolls on click, and shows `tooltip`.
    pub fn interactive(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.interactive = true;
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Plays its state's loop only, never the app's one-shots (Launch, All done, the
    /// rail logo's dart and roll): for the About page and onboarding Welcome.
    pub fn idle_only(mut self) -> Self {
        self.idle_only = true;
        self
    }

    pub fn set_state(&mut self, state: LogoState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }

    /// Asks for the next frame. One-shots run at the display's rate; the
    /// loops are slow enough for about 30 fps (Needs you, Working) or 20 fps
    /// (Idle, Paused), which keeps the cost of redrawing the window down.
    fn schedule(&mut self, rate: Rate, window: &mut Window, cx: &mut Context<Self>) {
        let wait = match rate {
            Rate::Display => {
                window.request_animation_frame();
                return;
            }
            Rate::Lively => Duration::from_millis(33),
            Rate::Calm => Duration::from_millis(50),
        };
        if self.frame_pending {
            return;
        }
        self.frame_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.frame_pending = false;
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy)]
enum Rate {
    Display,
    Lively,
    Calm,
}

impl Render for BellonaLogo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shots = if self.idle_only {
            LogoShots::default()
        } else {
            cx.try_global::<LogoShots>().copied().unwrap_or_default()
        };
        let live = motion::ambient(window, cx);
        let now = clock();
        let state = self.state;
        let busy = |start: Option<f32>, len: f32| start.is_some_and(|s| now - s < len);
        let one_shot = busy(shots.launch, LAUNCH)
            || busy(shots.wave, WAVE)
            || busy(shots.dart, DART)
            || busy(shots.roll, ROLL);
        if live {
            let rate = if one_shot {
                Rate::Display
            } else if matches!(state, LogoState::NeedsYou | LogoState::Working) {
                Rate::Lively
            } else {
                Rate::Calm
            };
            self.schedule(rate, window, cx);
        }
        let warn = warn_color(cx.theme());
        let size = self.size;
        let slot = size * 1.2;
        let frame = Frame {
            t: if live { now } else { 0.0 },
            live,
            state,
            shots,
            warn,
        };
        let badge = state == LogoState::NeedsYou;
        // The "!" badge pops to 1.35× with a small twist on each Needs you cycle.
        let (badge_scale, badge_twist) = if badge && live {
            let p = (now % 1.6) / 1.6;
            let pop = bump(p, 0.12, 0.12);
            (
                1.0 + 0.35 * pop,
                14.0 * pop * (PI * (p - 0.12) / 0.12).sin().signum(),
            )
        } else {
            (1.0, 0.0)
        };
        let badge_size = (size * 0.4) * badge_scale;
        let on_warn = gpui_kit::rgb(0x1f1600);

        div()
            .id("bellona-logo")
            .relative()
            .size(slot)
            .flex_none()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint(bounds, size, frame, window),
                )
                .size_full(),
            )
            .when(badge, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(0.0))
                        .right(px(0.0))
                        .size(badge_size)
                        .rounded_full()
                        .bg(warn)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::turned_text::turned_text(
                            "!",
                            badge_size * 0.8,
                            on_warn.into(),
                            FontWeight::BOLD,
                            badge_twist,
                            cx,
                        )),
                )
            })
            .when(self.interactive, |el| {
                let tip = self.tooltip.clone().unwrap_or_else(|| "Bellona".into());
                el.cursor_pointer()
                    .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into())
                    .on_hover(|on, _, cx| {
                        if *on {
                            fire(cx, |s, now| s.dart = Some(now));
                        }
                    })
                    .on_click(|_, _, cx| fire(cx, |s, now| s.roll = Some(now)))
            })
    }
}

/// The theme's vivid "needs you" yellow: of its two warning colours, the solid
/// one that stands out more from the background.
pub fn warn_color(theme: &gpui_kit::component::Theme) -> Hsla {
    let bg = theme.background.l;
    let (base, fg) = (theme.warning, theme.warning_foreground);
    let score = |c: Hsla| if c.a < 0.5 { 0.0 } else { (c.l - bg).abs() };
    if score(fg) > score(base) { fg } else { base }
}

#[derive(Clone, Copy)]
struct Frame {
    t: f32,
    live: bool,
    state: LogoState,
    shots: LogoShots,
    warn: Hsla,
}

/// A bump from 0 up to 1 and back, peaking at `at`, `half` wide on each side.
fn bump(p: f32, at: f32, half: f32) -> f32 {
    let d = ((p - at) / half).abs();
    if d >= 1.0 {
        0.0
    } else {
        0.5 + 0.5 * (PI * d).cos()
    }
}

/// `0 → 1 → 0` over a period, smooth.
fn breathe(t: f32, period: f32, offset: f32) -> f32 {
    0.5 - 0.5 * (2.0 * PI * ((t - offset) / period)).cos()
}

/// A 2D affine transform `[a c e; b d f]`.
#[derive(Clone, Copy)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const ID: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    fn translate(x: f32, y: f32) -> Self {
        Affine {
            e: x,
            f: y,
            ..Self::ID
        }
    }
    fn scale_about(sx: f32, sy: f32, cx: f32, cy: f32) -> Self {
        Affine {
            a: sx,
            d: sy,
            e: cx - sx * cx,
            f: cy - sy * cy,
            ..Self::ID
        }
    }
    fn rotate_about(deg: f32, cx: f32, cy: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        Affine {
            a: c,
            b: s,
            c: -s,
            d: c,
            e: cx - c * cx + s * cy,
            f: cy - s * cx - c * cy,
        }
    }
    /// `self` after `first`: applies `first`, then `self`.
    fn then(self, first: Affine) -> Affine {
        Affine {
            a: self.a * first.a + self.c * first.b,
            b: self.b * first.a + self.d * first.b,
            c: self.a * first.c + self.c * first.d,
            d: self.b * first.c + self.d * first.d,
            e: self.a * first.e + self.c * first.f + self.e,
            f: self.b * first.e + self.d * first.f + self.f,
        }
    }
    fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }
}

/// A rounded rectangle in icon units.
#[derive(Clone, Copy)]
struct RRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}

impl RRect {
    fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

fn rr_path(r: RRect, m: Affine, origin: Point<Pixels>, unit: f32) -> Option<Path> {
    let k = 0.552_284_8 * r.r;
    let p = |x: f32, y: f32| {
        let (x, y) = m.apply(x, y);
        point(origin.x + px(x * unit), origin.y + px(y * unit))
    };
    let (x0, y0, x1, y1, rr) = (r.x, r.y, r.x + r.w, r.y + r.h, r.r);
    let mut b = PathBuilder::fill();
    b.move_to(p(x0 + rr, y0));
    b.line_to(p(x1 - rr, y0));
    b.cubic_bezier_to(p(x1, y0 + rr), p(x1 - rr + k, y0), p(x1, y0 + rr - k));
    b.line_to(p(x1, y1 - rr));
    b.cubic_bezier_to(p(x1 - rr, y1), p(x1, y1 - rr + k), p(x1 - rr + k, y1));
    b.line_to(p(x0 + rr, y1));
    b.cubic_bezier_to(p(x0, y1 - rr), p(x0 + rr - k, y1), p(x0, y1 - rr + k));
    b.line_to(p(x0, y0 + rr));
    b.cubic_bezier_to(p(x0 + rr, y0), p(x0, y0 + rr - k), p(x0 + rr - k, y0));
    b.close();
    b.build().ok()
}

fn hex(c: u32) -> Hsla {
    gpui_kit::rgb(c).into()
}

/// The bot gradient (`#D2FFF4` at y 10 to `#3FD9B8` at y 110, tile units) at `y`.
fn mint_at(y: f32) -> Hsla {
    let t = ((y - 10.0) / 100.0).clamp(0.0, 1.0);
    let (a, b) = (0xD2FFF4u32, 0x3FD9B8u32);
    let ch = |s: u32| {
        let x = ((a >> s) & 0xff) as f32;
        let y = ((b >> s) & 0xff) as f32;
        (x + (y - x) * t).round() as u32
    };
    hex((ch(16) << 16) | (ch(8) << 8) | ch(0))
}

/// A bot: body, visor and (leader only) eyes, in icon units before the squad transform.
struct Bot {
    body: RRect,
    visor: RRect,
    opacity: f32,
    /// 0 leader, 1 second rank, 2 third rank.
    rank: usize,
}

const BOTS: [Bot; 6] = [
    Bot {
        body: RRect {
            x: 46.0,
            y: 13.4,
            w: 28.0,
            h: 25.2,
            r: 9.0,
        },
        visor: RRect {
            x: 50.8,
            y: 21.2,
            w: 18.5,
            h: 9.5,
            r: 4.8,
        },
        opacity: 1.0,
        rank: 0,
    },
    Bot {
        body: RRect {
            x: 34.5,
            y: 42.5,
            w: 21.0,
            h: 18.9,
            r: 6.9,
        },
        visor: RRect {
            x: 39.3,
            y: 49.3,
            w: 11.3,
            h: 5.5,
            r: 2.7,
        },
        opacity: 0.9,
        rank: 1,
    },
    Bot {
        body: RRect {
            x: 64.5,
            y: 42.5,
            w: 21.0,
            h: 18.9,
            r: 6.9,
        },
        visor: RRect {
            x: 69.3,
            y: 49.3,
            w: 11.3,
            h: 5.5,
            r: 2.7,
        },
        opacity: 0.9,
        rank: 1,
    },
    Bot {
        body: RRect {
            x: 22.0,
            y: 69.9,
            w: 18.0,
            h: 16.2,
            r: 5.9,
        },
        visor: RRect {
            x: 26.1,
            y: 75.7,
            w: 9.7,
            h: 4.7,
            r: 2.3,
        },
        opacity: 0.68,
        rank: 2,
    },
    Bot {
        body: RRect {
            x: 51.0,
            y: 69.9,
            w: 18.0,
            h: 16.2,
            r: 5.9,
        },
        visor: RRect {
            x: 55.1,
            y: 75.7,
            w: 9.7,
            h: 4.7,
            r: 2.3,
        },
        opacity: 0.68,
        rank: 2,
    },
    Bot {
        body: RRect {
            x: 80.0,
            y: 69.9,
            w: 18.0,
            h: 16.2,
            r: 5.9,
        },
        visor: RRect {
            x: 84.1,
            y: 75.7,
            w: 9.7,
            h: 4.7,
            r: 2.3,
        },
        opacity: 0.68,
        rank: 2,
    },
];

/// Trails: x, length.
const TRAILS: [(f32, f32); 3] = [(29.0, 13.0), (58.0, 20.0), (87.0, 13.0)];
const EYES: [(f32, f32); 2] = [(56.1, 26.0), (63.9, 26.0)];

/// The glance: eyes 1.7 units left, hold, 1.7 right, hold, centre, over 11 s.
fn glance(t: f32) -> f32 {
    let p = (t % 11.0) / 11.0;
    let ease = motion::ease_in_out;
    match p {
        p if p < 0.06 => -1.7 * ease(p / 0.06),
        p if p < 0.28 => -1.7,
        p if p < 0.36 => -1.7 + 3.4 * ease((p - 0.28) / 0.08),
        p if p < 0.58 => 1.7,
        p if p < 0.64 => 1.7 * (1.0 - ease((p - 0.58) / 0.06)),
        _ => 0.0,
    }
}

/// The blink: eyes squash to 0.12 and back within 170 ms, every 5.6 s.
fn blink(t: f32) -> f32 {
    let p = t % 5.6;
    if p < 0.17 {
        1.0 - 0.88 * bump(p, 0.085, 0.085)
    } else {
        1.0
    }
}

fn paint(bounds: Bounds<Pixels>, size: Pixels, f: Frame, window: &mut Window) {
    let slot = bounds.size.width.min(bounds.size.height);
    let inset = (slot - size) / 2.0;
    let tile = Bounds::new(
        point(bounds.origin.x + inset, bounds.origin.y + inset),
        gpui_kit::size(size, size),
    );
    let unit = f32::from(size) / 120.0;
    let radius = size * 0.3;
    let t = f.t;
    let state = f.state;
    let needs = state == LogoState::NeedsYou;
    let paused = state == LogoState::Paused;

    // Needs you: a yellow ring expands from the tile edge (0 → 22 px, 70 % → 0 %).
    let cycle = (t % 1.6) / 1.6;
    if needs && f.live {
        let grow = cycle;
        let spread = px(22.0 * unit * 120.0 / 120.0) * grow;
        let ring = Bounds::new(
            point(tile.origin.x - spread, tile.origin.y - spread),
            gpui_kit::size(size + spread * 2.0, size + spread * 2.0),
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(quad(
                ring,
                radius + spread,
                transparent_black(),
                px(1.5),
                f.warn.opacity(0.7 * (1.0 - grow)),
                BorderStyle::Solid,
            ));
        });
    }

    // The tile.
    window.paint_quad(
        fill(
            tile,
            linear_gradient(
                180.0,
                linear_color_stop(hex(0x2E2350), 0.0),
                linear_color_stop(hex(0x0E0C16), 1.0),
            ),
        )
        .corner_radii(radius),
    );

    // The squad's own motion, in its unrotated frame (flight is up, -y).
    let since = |s: Option<f32>, len: f32| {
        s.and_then(|s| {
            let p = (t - s) / len;
            (f.live && (0.0..1.0).contains(&p)).then_some(p)
        })
    };
    let mut squad_dy = 0.0;
    if let Some(p) = since(f.shots.dart, DART) {
        squad_dy -= if p < 0.35 {
            13.0 * motion::e_out(p / 0.35)
        } else {
            13.0 * (1.0 - motion::e_out((p - 0.35) / 0.65))
        };
    }
    if let Some(p) = since(f.shots.launch, LAUNCH) {
        squad_dy += if p < 0.15 {
            0.0
        } else if p < 0.55 {
            let q = (p - 0.15) / 0.4;
            -130.0 * q * q * q
        } else {
            130.0 * (1.0 - motion::e_launch((p - 0.55) / 0.45))
        };
    }
    let roll = since(f.shots.roll, ROLL)
        .map(|p| 360.0 * motion::e_launch(p))
        .unwrap_or(0.0);
    // Needs you: the squad shakes about the tile centre in the first third of each cycle.
    let shake = if needs && f.live && cycle < 1.0 / 3.0 {
        let q = cycle * 3.0;
        let keys = [0.0, -7.0, 7.0, -5.0, 4.0, 0.0];
        let pos = q * 5.0;
        let i = (pos.floor() as usize).min(4);
        let w = pos - i as f32;
        keys[i] + (keys[i + 1] - keys[i]) * motion::ease_in_out(w)
    } else {
        0.0
    };

    let squad = Affine::rotate_about(shake, 60.0, 60.0)
        .then(Affine::rotate_about(38.0, 60.0, 60.0))
        .then(Affine::translate(0.0, 5.0))
        .then(Affine::rotate_about(roll, 60.0, 55.0))
        .then(Affine::translate(0.0, squad_dy));

    let origin = tile.origin;
    window.with_content_mask(Some(ContentMask { bounds: tile }), |window| {
        // Trails.
        for (i, (x, len)) in TRAILS.iter().enumerate() {
            let w = breathe(t, 2.4, 0.3 * i as f32);
            let (stretch, alpha) = if needs {
                (1.0, 0.12)
            } else if paused {
                (1.0, 0.10)
            } else if f.live {
                (0.55 + 0.6 * w, 0.18 + 0.18 * w)
            } else {
                (1.0, 0.3)
            };
            let r = RRect {
                x: x - 2.0,
                y: 91.0,
                w: 4.0,
                h: len * stretch,
                r: 2.0,
            };
            if let Some(path) = rr_path(r, squad, origin, unit) {
                window.paint_path(path, mint_at(100.0).opacity(alpha));
            }
        }

        // Bots, back to front.
        for (i, bot) in BOTS.iter().enumerate().rev() {
            let rank = bot.rank as f32;
            let (bx, by) = bot.body.centre();
            let mut dy = 0.0;
            let mut scale = 1.0;
            let mut opacity = bot.opacity;
            if f.live {
                match state {
                    LogoState::Idle => dy -= 1.6 * breathe(t, 3.6, 0.15 * rank),
                    LogoState::Paused => dy -= 1.6 * breathe(t, 6.5, 0.15 * rank),
                    LogoState::Working => {
                        let p = (t % 1.8) / 1.8;
                        scale += 0.16 * bump(p, 0.08 + i as f32 * 0.14, 0.1);
                    }
                    LogoState::NeedsYou => {
                        if i == 0 {
                            scale += 0.32 * bump(cycle, 0.1, 0.1);
                        }
                    }
                }
                if let Some(p) = since(f.shots.wave, WAVE) {
                    let at = (0.15 * rank + 0.25) / WAVE;
                    dy -= 5.0 * bump(p, at, 0.25 / WAVE);
                }
            }
            if needs && i > 0 {
                opacity = 0.45;
            }
            let part = Affine::translate(0.0, dy).then(Affine::scale_about(scale, scale, bx, by));
            let m = squad.then(part);
            let (_, cy) = m.apply(bx, by);
            let half = bot.body.h / 2.0;
            let gradient = linear_gradient(
                180.0,
                linear_color_stop(mint_at(cy - half).opacity(opacity), 0.0),
                linear_color_stop(mint_at(cy + half).opacity(opacity), 1.0),
            );
            if let Some(path) = rr_path(bot.body, m, origin, unit) {
                window.paint_path(path, gradient);
            }
            if let Some(path) = rr_path(bot.visor, m, origin, unit) {
                window.paint_path(path, hex(0x191330).opacity(opacity.max(0.9)));
            }
            if i == 0 {
                // The eyes.
                let (squash, look) = if paused {
                    (0.14, 0.0)
                } else if f.live {
                    (blink(t), glance(t))
                } else {
                    (1.0, 0.0)
                };
                let (color, pulse) = if needs {
                    let p = (t % 0.9) / 0.9;
                    (
                        f.warn,
                        if f.live {
                            1.0 + 0.55 * bump(p, 0.3, 0.3)
                        } else {
                            1.0
                        },
                    )
                } else {
                    (hex(0xB99AFF), 1.0)
                };
                for (ex, ey) in EYES {
                    let r = 2.5 * pulse;
                    let eye = RRect {
                        x: ex - r + look,
                        y: ey - r,
                        w: 2.0 * r,
                        h: 2.0 * r,
                        r,
                    };
                    let squash_m = Affine::scale_about(1.0, squash, ex + look, ey);
                    if let Some(path) = rr_path(eye, m.then(squash_m), origin, unit) {
                        window.paint_path(path, color);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Affine, LogoState, blink, glance};

    #[test]
    fn state_follows_the_priority_order() {
        assert_eq!(LogoState::from(2, true, true), LogoState::NeedsYou);
        assert_eq!(LogoState::from(0, true, true), LogoState::Paused);
        assert_eq!(LogoState::from(0, false, true), LogoState::Working);
        assert_eq!(LogoState::from(0, false, false), LogoState::Idle);
    }

    #[test]
    fn the_squad_transform_matches_the_svg() {
        // rotate(38 60 60) translate(0 5): the leader's centre lands up and to the right.
        let m = Affine::rotate_about(38.0, 60.0, 60.0).then(Affine::translate(0.0, 5.0));
        let (x, y) = m.apply(60.0, 26.0);
        assert!(x > 75.0 && y < 40.0, "{x} {y}");
        let (x, y) = m.apply(60.0, 60.0 - 5.0);
        assert!((x - 60.0).abs() < 1e-3 && (y - 60.0).abs() < 1e-3);
    }

    #[test]
    fn blink_and_glance_rest_most_of_the_time() {
        assert_eq!(blink(1.0), 1.0);
        assert!(blink(0.085) < 0.2);
        assert_eq!(glance(10.0), 0.0);
        assert_eq!(glance(2.0), -1.7);
    }
}
