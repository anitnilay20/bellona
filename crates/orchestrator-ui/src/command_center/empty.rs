//! Empty states (§7J) and the cross-project cards (§7H).
//!
//! - No projects: Onboard a project · Link another orchestrator.
//! - No quests: "Give the orchestrator its first task", four example prompts that fill the
//!   input, the ⌘K hint, and the coordinators ready for work.
//! - Cross-project: the open access items as inline cards over the orchestrator input,
//!   one choice each, and one Continue that sends them all with one receipt.

use bellona_components::DesignButton as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive,
    model::{Actor, NeedAnswer, NeedKind, Snapshot, UnixSecs},
};

use super::{CommandCenter, CommandCenterEvent};
use crate::components::{mono_chip, pill};

/// Example first tasks, as the No-quests state offers them.
pub const EXAMPLE_PROMPTS: [&str; 4] = [
    "Fix the flaky login test and open a PR",
    "Add rate limiting to the public API",
    "Write docs for the settings page",
    "Upgrade the dependencies and fix what breaks",
];

/// What a cross-project choice asks the host to do.
fn follow_up(option: &str, project: &str) -> Option<CommandCenterEvent> {
    let lower = option.to_lowercase();
    if lower.starts_with("onboard") || lower.starts_with("import") {
        Some(CommandCenterEvent::OpenProjectOnboarding)
    } else if lower.starts_with("request") {
        Some(CommandCenterEvent::RequestLink {
            project: project.to_string(),
        })
    } else {
        None
    }
}

impl CommandCenter {
    /// No projects yet.
    pub(super) fn no_projects(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(px(420.))
                .p_5()
                .gap_3()
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No projects yet"),
                )
                .child(div().text_sm().text_color(theme.muted_foreground).child(
                    "Onboard a project so the orchestrator has somewhere to work, or link \
                     another orchestrator's projects.",
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("empty-onboard")
                                .sm()
                                .strong()
                                .primary()
                                .icon(IconName::Plus)
                                .label("Onboard a project")
                                .cursor_pointer()
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(CommandCenterEvent::OpenProjectOnboarding)
                                })),
                        )
                        .child(
                            Button::new("empty-link")
                                .sm()
                                .icon(IconName::ExternalLink)
                                .label(format!("Link another {}", crate::words::words().captain))
                                .cursor_pointer()
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(CommandCenterEvent::LinkOrchestrator)
                                })),
                        ),
                ),
        )
    }

    /// Projects, but no coordinators yet: scan the project, or add one by hand.
    pub(super) fn no_coordinators(
        &self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // The project to fill: the first one this orchestrator owns.
        let project = s
            .projects
            .iter()
            .find(|p| !p.linked)
            .or(s.projects.first())
            .map(|p| (p.id.clone(), p.name.clone()));
        let (id, name) = project.unwrap_or_default();
        let scan = id.clone();
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(px(420.))
                .p_5()
                .gap_3()
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("No {} yet", crate::words::words().mates())),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "Scan {name} to find its parts, and Bellona suggests {} \
                     for each. Or add one yourself.",
                            crate::words::words().a_mate()
                        )),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("empty-scan")
                                .sm()
                                .strong()
                                .primary()
                                .icon(IconName::Search)
                                .label("Scan the project")
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(CommandCenterEvent::ScanProject {
                                        project: scan.clone(),
                                    })
                                })),
                        )
                        .child(
                            Button::new("empty-add-coordinator")
                                .sm()
                                .icon(IconName::Plus)
                                .label(format!("Add {}", crate::words::words().a_mate()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.new_coordinator(&id, window, cx)
                                })),
                        ),
                ),
        )
    }

    /// Projects, but no quests yet.
    pub(super) fn first_task(
        &self,
        s: &Snapshot,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let _ = window;
        let sleepers = s
            .coordinators
            .iter()
            .take(8)
            .map(|c| mono_chip(c.id.clone(), theme));
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(px(480.))
                .p_5()
                .gap_3()
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!(
                            "Give the {} its first task",
                            crate::words::words().captain
                        )),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "Describe the work, or paste a ticket or link. It picks the {} \
                     and asks you only what it must.",
                            crate::words::words().mates()
                        )),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .children(EXAMPLE_PROMPTS.iter().enumerate().map(|(ix, prompt)| {
                            Button::new(("example-prompt", ix))
                                .sm()
                                .quiet()
                                .ghost()
                                .icon(IconName::ArrowRight)
                                .label(*prompt)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.fill_input(prompt, window, cx)
                                }))
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "Press ⌘K anywhere to hand the {} a task.",
                            crate::words::words().captain
                        )),
                )
                .when(!s.coordinators.is_empty(), |el| {
                    el.child(h_flex().flex_wrap().gap_2().children(sleepers))
                }),
        )
    }

    /// Puts `text` in the orchestrator input and focuses it.
    pub(super) fn fill_input(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.dock.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        if crate::settings::OrchestratorSettings::get(cx).input
            == crate::settings::InputPlacement::Cmdk
        {
            self.cmdk_open = true;
        }
        cx.notify();
    }

    /// The open cross-project items as inline cards, with one Continue for all of them.
    pub(super) fn access_cards(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let needs: Vec<_> = derive::open_needs(s, now)
            .into_iter()
            .filter(|n| n.kind == NeedKind::Access)
            .collect();
        if needs.is_empty() {
            return None;
        }
        let cards = needs.iter().map(|n| {
            let chosen = self
                .access_choices
                .get(&n.id)
                .copied()
                .unwrap_or(n.recommended);
            let id = n.id.clone();
            v_flex()
                .gap_1p5()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(pill(
                            NeedKind::Access.label(),
                            derive::kind_tone(NeedKind::Access),
                            theme,
                        ))
                        .child(
                            div()
                                .text_sm()
                                .min_w_0()
                                .truncate()
                                .child(orchestrator_core::text::question_title(&n.question)),
                        ),
                )
                .children(n.why.text.clone().map(|why| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(why)
                }))
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(n.options.iter().enumerate().map(|(ix, option)| {
                            let id = id.clone();
                            let label = if ix == n.recommended {
                                format!("{option} (recommended)")
                            } else {
                                option.clone()
                            };
                            Button::new(SharedString::from(format!("access-{}-{ix}", n.id)))
                                .sm()
                                .when(ix == chosen, |b| b.primary())
                                .when(ix != chosen, |b| b.outline())
                                .label(label)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.access_choices.insert(id.clone(), ix);
                                    cx.notify();
                                }))
                        })),
                )
        });
        let count = needs.len();
        Some(
            v_flex().px_3().pt_2().gap_2().children(cards).child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        if count == 1 {
                            "Continue sends this choice.".to_string()
                        } else {
                            format!("Continue sends all {count} choices.")
                        },
                    ))
                    .child(
                        Button::new("access-continue")
                            .sm()
                            .strong()
                            .primary()
                            .label("Continue")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.send_access(cx))),
                    ),
            ),
        )
    }

    /// Answers every open cross-project item with its choice, then asks the host for any
    /// follow-up (onboarding, a link request). One receipt names the choices.
    fn send_access(&mut self, cx: &mut Context<Self>) {
        let Some(store) = Self::store(cx) else {
            return;
        };
        let now = store.now();
        let picks: Vec<(String, usize, String, String)> = {
            let s = store.read();
            derive::open_needs(&s, now)
                .into_iter()
                .filter(|n| n.kind == NeedKind::Access)
                .filter_map(|n| {
                    let ix = self
                        .access_choices
                        .get(&n.id)
                        .copied()
                        .unwrap_or(n.recommended);
                    let option = n.options.get(ix)?.clone();
                    Some((n.id.clone(), ix, option, n.asker.project.clone()))
                })
                .collect()
        };
        let mut sent = Vec::new();
        let mut follow = Vec::new();
        for (id, ix, option, project) in picks {
            let answer = NeedAnswer {
                option: Some(ix),
                text: None,
                by: Actor::user(),
                at: now,
            };
            if !self.run(cx, |rt| rt.answer(&id, answer, false)) {
                break;
            }
            self.access_choices.remove(&id);
            follow.extend(follow_up(&option, &project));
            sent.push(option);
        }
        if !sent.is_empty() {
            self.show_toast(format!("Sent: {}", sent.join(" · ")), cx);
        }
        for event in follow {
            cx.emit(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandCenterEvent, follow_up};

    #[test]
    fn cross_project_follow_ups() {
        assert!(matches!(
            follow_up("Onboard docs-site", "p"),
            Some(CommandCenterEvent::OpenProjectOnboarding)
        ));
        assert!(matches!(
            follow_up("Import here", "p"),
            Some(CommandCenterEvent::OpenProjectOnboarding)
        ));
        assert!(matches!(
            follow_up("Request link", "docs-site"),
            Some(CommandCenterEvent::RequestLink { project }) if project == "docs-site"
        ));
        assert!(follow_up("Skip docs", "p").is_none());
    }
}
