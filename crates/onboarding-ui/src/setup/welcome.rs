//! The Welcome screen: the product icon, what setup does, and how long it takes.

use super::*;
use bellona_components::DesignButton as _;

impl SetupView {
    pub(super) fn render_welcome(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        // Handoff 6.2: the product icon on Welcome, 64–96 px, Idle.
        let logo = self
            .welcome_logo
            .get_or_insert_with(|| {
                cx.new(|cx| bellona_components::BellonaLogo::new(px(72.), window, cx).idle_only())
            })
            .clone();
        let verified = self.verified_agents();
        let resumed = !verified.is_empty();
        let names: Vec<String> = verified
            .iter()
            .take(3)
            .map(|a| a.display_name.clone())
            .collect();
        let (title, lead, cta) = if resumed {
            (
                "Welcome back. One step done, two to go.".to_string(),
                format!(
                    "Your agents are connected ({}). Next: add a project so the Orchestrator has somewhere to work.",
                    names.join(", ")
                ),
                "Continue with Project",
            )
        } else {
            (
                "Run your coding agents in parallel, safely.".to_string(),
                "Three short steps: connect the agents already on this Mac, add a project, give the Orchestrator its first task. About three minutes.".to_string(),
                "Start with agents",
            )
        };
        let steps = [
            (
                "Connect your agents",
                "Bellona looks for the coding-agent CLIs already on this Mac. Add the ones you use; no sign-in happens here.",
                "~30 s",
            ),
            (
                "Add a project",
                "Pick a repo. Bellona scans it into Domains (api, web, db…) and sets safe defaults for the Orchestrator.",
                "~2 min",
            ),
            (
                "Give the first task",
                "The Command Center opens with the composer ready. Importing rules, MCP servers and skills can wait.",
                "whenever",
            ),
        ];
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(px(56.))
                    .gap_6()
                    .max_w(px(760.))
                    // The logo's slot is 1.2 × its tile; pull it back so the tile lines
                    // up with the text.
                    .child(div().ml(px(-7.)).child(logo))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(theme.muted_foreground).child(lead)),
                    )
                    .child(div().flex().flex_col().gap_2().children(steps.iter().enumerate().map(
                        |(i, (t, d, time))| {
                            let done = resumed && i == 0;
                            div()
                                .flex()
                                .items_start()
                                .gap_3()
                                .p_3()
                                .rounded(px(13.))
                                .bg(theme.muted)
                                .border_1()
                                .border_color(theme.border)
                                .when(done, |el| el.opacity(0.6))
                                .child(
                                    div()
                                        .size(px(22.))
                                        .flex_none()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme.border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .child(if done { "✓".to_string() } else { (i + 1).to_string() }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(div().font_weight(FontWeight::SEMIBOLD).child(*t))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(*d),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(*time),
                                )
                        },
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                Button::new("welcome-cta").md().strong()
                                    .primary()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(cta)
                                            .child(div().text_size(px(10.)).opacity(0.7).child("⏎")),
                                    )
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| this.primary(window, cx))),
                            )
                            .child(
                                Button::new("welcome-later").md().quiet()
                                    .ghost()
                                    .label("I'll do this later")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::Quit))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Nothing leaves this Mac during setup. Bellona never signs in to a provider for you."),
                    ),
            )
            .into_any_element()
    }
}
