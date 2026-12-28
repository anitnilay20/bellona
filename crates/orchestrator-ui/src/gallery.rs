//! Every shared component on the fixtures, with the gamification level, density and
//! theme switchable, for checking them by eye (`--gallery` in the example).

use bellona_components::DesignButton as _;
use gpui_kit::component::{
    Selectable as _, Sizable as _, Theme, ThemeMode, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use orchestrator_core::{
    derive,
    fixtures::{NOW, Scenario, snapshot},
    model::{PauseMode, Snapshot},
    text,
};

use crate::components::{
    ContextHeader, CoordinatorNode, DigestBar, Gates, HealthLine, NeedCard, NeedCardMode,
    QuestCard, RuleRow, WorkerHeader, theme, units,
};
use crate::settings::{Density, Gamification};

pub struct Gallery {
    gamification: Gamification,
    density: Density,
    normal: Snapshot,
    fire: Snapshot,
    paused: Snapshot,
}

impl Gallery {
    pub fn new() -> Self {
        let mut paused = snapshot(Scenario::Normal);
        paused.workspace.paused = Some(PauseMode::Dispatch);
        Self {
            gamification: Gamification::Light,
            density: Density::Standard,
            normal: snapshot(Scenario::Normal),
            fire: snapshot(Scenario::Fire),
            paused,
        }
    }
}

impl Default for Gallery {
    fn default() -> Self {
        Self::new()
    }
}

/// Opens the gallery in a window of its own.
pub fn open_gallery_window(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(860.)), cx)),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Gallery::new())).detach_and_log_err(cx);
}

fn section(title: &str, theme: &Theme) -> Div {
    v_flex().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .child(title.to_uppercase()),
    )
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let gates = Gates::new(self.gamification, self.density, false);
        let n = &self.normal;
        let fire = &self.fire;

        let switches = h_flex()
            .gap_1()
            .children(
                [Gamification::Off, Gamification::Light, Gamification::Full].map(|g| {
                    Button::new(SharedString::from(format!("g-{g:?}")))
                        .sm()
                        .quiet()
                        .ghost()
                        .selected(self.gamification == g)
                        .label(format!("{g:?}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.gamification = g;
                            cx.notify();
                        }))
                }),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(theme.border))
            .children(
                [Density::Calm, Density::Standard, Density::Detailed].map(|d| {
                    Button::new(SharedString::from(format!("d-{d:?}")))
                        .sm()
                        .quiet()
                        .ghost()
                        .selected(self.density == d)
                        .label(format!("{d:?}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.density = d;
                            cx.notify();
                        }))
                }),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(theme.border))
            .child(
                Button::new("theme")
                    .sm()
                    .label(if theme.is_dark() { "Latte" } else { "Dark" })
                    .cursor_pointer()
                    .on_click(|_, window, cx| {
                        let dark = gpui_kit::component::ActiveTheme::theme(cx).is_dark();
                        let mode = if dark {
                            ThemeMode::Light
                        } else {
                            ThemeMode::Dark
                        };
                        Theme::change(mode, Some(window), cx);
                        cx.refresh_windows();
                    }),
            );

        let web = n.coordinator("web").expect("fixture");
        let web_worker = &web.workers[0];
        let needs = derive::open_needs(n, NOW);
        let fire_needs = derive::open_needs(fire, NOW);

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .pr_3()
                        .flex_grow(1.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Orchestrator components"),
                        )
                        .child(switches),
                ),
            )
            .child(
                v_flex()
                    .id("gallery")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .gap_6()
                    .child(
                        section("Health line", &theme)
                            .child(HealthLine::new(n, NOW))
                            .child(HealthLine::new(fire, NOW))
                            .child(HealthLine::new(&self.paused, NOW)),
                    )
                    .child(
                        section("Digest", &theme)
                            .child(DigestBar::new(&text::digest(n, n.workspace.last_looked_at))),
                    )
                    .child(section("Waiting-item card · compact (Fire)", &theme).child(
                        h_flex().gap_3().items_start().children(
                            fire_needs.iter().take(4).enumerate().map(|(ix, need)| {
                                div().w(px(276.)).flex_none().child(
                                    NeedCard::new(fire, need, NOW, NeedCardMode::Compact, gates)
                                        .focused(ix == 0),
                                )
                            }),
                        ),
                    ))
                    .child(section("Waiting-item card · full (Normal)", &theme).child(
                        v_flex().w(px(720.)).gap_3().children(
                            needs.iter().take(2).enumerate().map(|(ix, need)| {
                                NeedCard::new(n, need, NOW, NeedCardMode::Full, gates)
                                    .focused(ix == 0)
                                    .always(ix == 1)
                            }),
                        ),
                    ))
                    .child(
                        section("Quest cards (Normal)", &theme).child(
                            h_flex().gap_3().items_start().flex_wrap().children(
                                n.quests.iter().map(|q| {
                                    div()
                                        .w(px(230.))
                                        .flex_none()
                                        .child(QuestCard::new(q, gates))
                                }),
                            ),
                        ),
                    )
                    .child(
                        section("Coordinator nodes and worker units (Fire)", &theme).child(
                            h_flex().gap_6().items_start().flex_wrap().children(
                                fire.coordinators.iter().enumerate().map(|(ix, c)| {
                                    v_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            CoordinatorNode::new(fire, c, NOW, gates)
                                                .selected(ix == 0),
                                        )
                                        .child(units(fire, c))
                                }),
                            ),
                        ),
                    )
                    .child(
                        section("Context header and worker header", &theme)
                            .child(
                                div().text_sm().child(
                                    ContextHeader::coordinator(web)
                                        .segment("Usage-based billing CSV export"),
                                ),
                            )
                            .child(
                                div()
                                    .rounded(px(13.))
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(WorkerHeader::new(n, web, web_worker)),
                            ),
                    )
                    .child(
                        section("Rule rows", &theme).child(
                            v_flex()
                                .w(px(860.))
                                .children(n.rules.iter().take(5).map(RuleRow::new)),
                        ),
                    ),
            )
    }
}
