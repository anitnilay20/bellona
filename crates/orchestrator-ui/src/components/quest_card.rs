//! The quest card (spec §5.2, calm board): the coordinator's monogram and name with the
//! status tag, the title (two lines), the worker slug when titles repeat, five lane pips
//! and PR pills. The project chip shows only while the board spans several projects.

use bellona_components::Pressable;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Quest, Stage},
    text,
};

use super::{CoordinatorAvatar, Gates, Handler, color, mono_chip, pill, theme};

thread_local! {
    /// Each quest's pip count and merged state when last drawn, and when it advanced
    /// or merged (to play the pip fill and the check once).
    static SEEN: std::cell::RefCell<std::collections::HashMap<String, Seen>> = Default::default();
}

#[derive(Clone, Copy)]
struct Seen {
    stage: usize,
    merged: bool,
    advanced: u32,
    merged_at: Option<std::time::Instant>,
}

/// Records what the card shows now; returns how many advances it has had and when it
/// merged, if it merged while on screen.
fn seen(id: &str, stage: usize, merged: bool) -> Seen {
    SEEN.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry(id.to_string()).or_insert(Seen {
            stage,
            merged,
            advanced: 0,
            merged_at: None,
        });
        if stage > e.stage {
            e.advanced += 1;
        }
        if merged && !e.merged {
            e.merged_at = Some(std::time::Instant::now());
        }
        e.stage = stage;
        e.merged = merged;
        *e
    })
}

#[derive(IntoElement)]
pub struct QuestCard {
    id: SharedString,
    projects: String,
    side: Option<(&'static str, Token)>,
    paused: bool,
    title: String,
    coordinators: Vec<String>,
    source: String,
    boss: bool,
    stage: usize,
    pip: Token,
    merged: bool,
    prs: Vec<(String, Token)>,
    gates: Gates,
    show_project: bool,
    slug: Option<String>,
    on_click: Option<Handler>,
    /// The scale it draws at (faked, see `bellona_components::scale`).
    scale: f32,
    /// Lifted off the lane, with the floating shadow.
    floating: bool,
}

impl QuestCard {
    pub fn new(q: &Quest, gates: Gates) -> Self {
        Self {
            id: format!("quest-{}", q.id).into(),
            projects: text::quest_projects(q),
            side: derive::quest_side_pill(q),
            // A finished quest isn't held any more.
            paused: q.paused && !q.stage.is_done(),
            title: q.title.clone(),
            coordinators: q.coordinators.clone(),
            source: q.source.clone(),
            boss: text::is_boss(q),
            stage: derive::Lane::ALL
                .iter()
                .position(|l| *l == derive::lane(q.stage))
                .unwrap_or(0),
            pip: derive::pip_tone(q),
            merged: q.stage == Stage::Merged,
            prs: q
                .prs
                .iter()
                .map(|pr| (text::pr_text(pr), derive::pr_tone(pr)))
                .collect(),
            gates,
            show_project: false,
            slug: None,
            on_click: None,
            scale: 1.0,
            floating: false,
        }
    }

    /// Shows the project chip (the board spans several projects).
    /// The pips to fill: the lane the card shows in (it follows a manual move).
    pub fn stage_index(mut self, stage: usize) -> Self {
        self.stage = stage;
        self
    }

    pub fn show_project(mut self, show: bool) -> Self {
        self.show_project = show;
        self
    }

    /// The worker slugs under the title, for telling same-titled cards apart.
    pub fn slug(mut self, slug: Option<String>) -> Self {
        self.slug = slug;
        self
    }

    /// Draws the card at scale `s`: 0.98 left behind while dragged, 1.04 → 1 as it
    /// settles after a drop.
    pub fn scale(mut self, s: f32) -> Self {
        self.scale = s;
        self
    }

    /// Lifts the card off the lane with the floating shadow.
    pub fn floating(mut self, on: bool) -> Self {
        self.floating = on;
        self
    }

    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }
}

impl RenderOnce for QuestCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let motion = bellona_components::motion::allowed(cx);
        let history = seen(&self.id, self.stage, self.merged);
        let ok = color(Token::Ok, &theme);
        // Merged: a check draws itself once on a mint disc where the dot goes, then it
        // settles to the mint dot.
        let merged_mark = self.merged.then(|| {
            let fresh = history
                .merged_at
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(1500));
            if fresh && motion {
                bellona_components::motion::check_draw(
                    SharedString::from(format!("{}-merged", self.id)),
                    ok,
                    ok.opacity(0.18),
                    px(14.),
                    cx,
                )
            } else {
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(ok)
                    .into_any_element()
            }
        });
        let pip_key = SharedString::from(format!("{}-pip-{}", self.id, history.advanced));
        let animate_pip = motion && history.advanced > 0;
        // The scale moves the card's edges by a share of its size, so it measures
        // itself (a first frame uses a typical card).
        let size = bellona_components::scale::last_size(&self.id).unwrap_or((220.0, 72.0));
        let measure = bellona_components::scale::measure(self.id.clone());
        let scale = self.scale;
        let floating = self.floating;
        v_flex()
            .id(self.id)
            .gap_1p5()
            // Lane cards are `s1`, radius 12, and carry no stroke: status
            // shows in the chip and the pips.
            .px(px(14.))
            .py(px(12.))
            .rounded(px(12.))
            .bg(theme.sidebar)
            .when(self.merged, |el| el.opacity(0.7))
            .when_some(self.on_click, |el, f| {
                // Hover lifts the card 2 px onto the next surface.
                el.relative()
                    .press()
                    .hover(|s| s.bg(theme.secondary).top(px(-2.)).shadow_md())
                    .on_click(move |_, w, cx| f(w, cx))
            })
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .min_w_0()
                    .children(
                        self.coordinators
                            .first()
                            .map(|c| CoordinatorAvatar::new(c.clone(), px(16.))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(match self.coordinators.len() {
                                0 => self.source.clone(),
                                1 => self.coordinators[0].clone(),
                                n => format!("{} +{}", self.coordinators[0], n - 1),
                            }),
                    )
                    .when(self.show_project && !self.projects.is_empty(), |el| {
                        el.child(
                            mono_chip(self.projects.clone(), &theme)
                                .flex_shrink(1.)
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis(),
                        )
                    })
                    .child(div().flex_1().min_w(px(4.)))
                    .children(merged_mark)
                    .when(self.boss && self.gates.levels, |el| {
                        el.child(pill("boss", Token::MutedForeground, &theme))
                    })
                    .when(self.paused, |el| {
                        el.child(pill("Paused (you)", Token::MutedForeground, &theme))
                    })
                    .when_some(self.side, |el, (label, tone)| {
                        el.child(pill(label, tone, &theme))
                    }),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.title),
            )
            .when_some(self.slug, |el, slug| {
                el.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.muted_foreground)
                        .child(slug),
                )
            })
            // Five pips, one per lane, filled up to the quest's lane.
            // The newest pip fills left to right over `t-base` when the stage advances.
            .child(h_flex().gap(px(3.)).children((0..5).map(|ix| {
                let fill = color(self.pip, &theme);
                let pip = div()
                    .flex_1()
                    .h(px(3.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.accent);
                if ix < self.stage || (ix == self.stage && !animate_pip) {
                    pip.bg(fill).into_any_element()
                } else if ix == self.stage {
                    pip.child(div().h_full().rounded_full().bg(fill).with_animation(
                        pip_key.clone(),
                        Animation::new(bellona_components::motion::T_BASE),
                        |el, d| el.w(relative(bellona_components::motion::e_out(d))),
                    ))
                    .into_any_element()
                } else {
                    pip.into_any_element()
                }
            })))
            .when(!self.prs.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(self.prs.into_iter().map(|(t, tone)| pill(t, tone, &theme))),
                )
            })
            .child(measure)
            .when(scale != 1.0, |el| {
                let shape = bellona_components::scale::Shape::padded(size, [14., 14., 12., 12.]);
                bellona_components::scale::apply(el, &shape, scale)
            })
            .when(floating, |el| el.shadow_lg())
    }
}
