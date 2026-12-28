//! Agents & routing: which agents may work here, the default, and rules as sentences.
//! Suggestions from the scan apply only when accepted.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    radio::Radio,
    switch::Switch,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::capabilities::{CapabilitySet, capabilities};
use onboarding_core::{AgentSpec, Capability, Verification, draft, providers};

use super::{Screen, SetupView, act, scroll_body};
use crate::components::{CapabilityBadges, Monogram, RuleChip};
use crate::style::{R_CARD, note, ok, ok_bg, pill, warn, warn_bg};

pub(crate) fn caps_of(a: &AgentSpec) -> CapabilitySet {
    capabilities(
        a.kind,
        &a.runs_on,
        a.provider.as_deref().and_then(providers::get),
    )
}

/// A one-line role for an agent card, from what it can do.
pub(crate) fn role(a: &AgentSpec) -> String {
    let caps = caps_of(a);
    if !caps.has(Capability::Chat) && caps.has(Capability::RunWorkers) {
        if a.provider
            .as_deref()
            .and_then(providers::get)
            .is_some_and(|p| p.review_only())
        {
            "Review only · never writes code".into()
        } else {
            "Runs Workers · can't chat".into()
        }
    } else if caps.sandboxes_itself {
        "Chats and runs Workers · sandboxes itself".into()
    } else if caps.can_be_default() {
        "Chats and runs Workers".into()
    } else {
        "Limited here; see the badges".into()
    }
}

impl SetupView {
    /// Defaults for the step: every added agent allowed, the first that may be one as
    /// the default.
    pub(crate) fn prepare_routing(&mut self, cx: &mut Context<Self>) {
        let added: Vec<AgentSpec> = self
            .agents
            .iter()
            .filter(|a| {
                a.verification.is_added() || matches!(a.verification, Verification::Unverified)
            })
            .cloned()
            .collect();
        self.edit_draft(cx, |d| {
            if d.allowed_agents.is_empty() {
                d.allowed_agents = added
                    .iter()
                    .filter(|a| a.verification.is_added())
                    .map(|a| a.id.clone())
                    .collect();
            }
            let eligible = |id: &str| {
                added
                    .iter()
                    .find(|a| a.id == id)
                    .is_some_and(|a| a.verification.is_ok() && caps_of(a).can_be_default())
            };
            if d.default_agent.as_deref().is_none_or(|id| !eligible(id)) {
                d.default_agent = d.allowed_agents.iter().find(|a| eligible(a)).cloned();
            }
        });
    }

    pub(crate) fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let when = self.rule_when.read(cx).value().trim().to_string();
        let agent = self
            .rule_agent
            .clone()
            .or_else(|| self.draft.as_ref().and_then(|d| d.default_agent.clone()));
        let Some(agent) = agent else {
            return;
        };
        let mut added = false;
        self.edit_draft(cx, |d| added = draft::add_rule(d, &when, &agent));
        if added {
            self.rule_when
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn agent_label(&self, id: &str) -> (Monogram, String, bool) {
        match self.agent(id) {
            Some(a) => (Monogram::agent(a), a.display_name.clone(), false),
            None => (Monogram::new("?", 0x8a84f6), id.to_string(), true),
        }
    }

    pub(super) fn render_routing(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(d) = self.draft.clone() else {
            return div().into_any_element();
        };
        let agents: Vec<AgentSpec> = self
            .agents
            .iter()
            .filter(|a| !matches!(a.verification, Verification::Failed { .. }))
            .cloned()
            .collect();
        let allowed_n = agents
            .iter()
            .filter(|a| d.allowed_agents.contains(&a.id))
            .count();
        let cards = agents.iter().map(|a| {
            let on = d.allowed_agents.contains(&a.id);
            let caps = caps_of(a);
            let eligible = a.verification.is_ok() && caps.can_be_default();
            let is_default = d.default_agent.as_deref() == Some(a.id.as_str());
            let (status, fg, bg) = match &a.verification {
                Verification::Ok { .. } => ("verified", ok(&theme), ok_bg(&theme)),
                Verification::Warn { .. } => ("needs sign-in", warn(&theme), warn_bg(&theme)),
                _ => ("unverified", warn(&theme), warn_bg(&theme)),
            };
            let id = a.id.clone();
            let id2 = a.id.clone();
            let all = agents.clone();
            div()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(R_CARD))
                .bg(theme.muted)
                .border_1()
                .border_color(if is_default { theme.ring } else { theme.border })
                .when(!on, |el| el.opacity(0.55))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Switch::new(SharedString::from(format!("allow-{}", a.id)))
                                .checked(on)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    let all = all.clone();
                                    let id = id.clone();
                                    this.edit_draft(cx, |d| {
                                        draft::set_allowed(d, &id, *on, |x| {
                                            all.iter().find(|a| a.id == x).is_some_and(|a| {
                                                a.verification.is_ok()
                                                    && caps_of(a).can_be_default()
                                            })
                                        })
                                    });
                                })),
                        )
                        .child(Monogram::agent(a))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(a.display_name.clone()),
                                        )
                                        .child(pill(status, fg, bg)),
                                )
                                .child(note(role(a), &theme)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("default-wrap-{}", a.id)))
                                .when(!eligible, |el| {
                                    el.tooltip(crate::components::tip(if a.verification.is_ok() {
                                        "A default must chat and run Workers"
                                    } else {
                                        "A default must be verified"
                                    }))
                                })
                                .child(
                                    Radio::new(SharedString::from(format!("default-{}", a.id)))
                                        .label("default")
                                        .checked(is_default)
                                        .disabled(!eligible)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                            let id = id2.clone();
                                            this.edit_draft(cx, |d| {
                                                draft::set_default(d, &id, eligible);
                                            });
                                        })),
                                ),
                        ),
                )
                .child(CapabilityBadges::new(format!("route-caps-{}", a.id), caps))
        });
        let rules = d.rules.iter().enumerate().map(|(i, r)| {
            let (m, name, missing) = self.agent_label(&r.agent);
            let missing = missing || !d.allowed_agents.contains(&r.agent);
            RuleChip::new(format!("rule-{i}"), r.when.clone(), m, name)
                .ordinal(i + 1)
                .missing(missing)
                .on_remove(act(cx, move |this, _, cx| {
                    this.edit_draft(cx, |d| draft::remove_rule(d, i))
                }))
        });
        let suggestions = d.suggestions.iter().enumerate().map(|(i, r)| {
            let (m, name, _) = self.agent_label(&r.agent);
            let why = match &r.source {
                onboarding_core::RuleSource::Suggested { why, .. } => why.clone(),
                _ => String::new(),
            };
            RuleChip::new(format!("sug-{i}"), r.when.clone(), m, name)
                .suggestion(why)
                .on_accept(act(cx, move |this, _, cx| {
                    this.edit_draft(cx, |d| draft::accept_suggestion(d, i))
                }))
                .on_dismiss(act(cx, move |this, _, cx| {
                    this.edit_draft(cx, |d| draft::dismiss_suggestion(d, i))
                }))
        });
        let suggested_by = d.suggestions.first().and_then(|r| match &r.source {
            onboarding_core::RuleSource::Suggested { by, .. } => Some(by.clone()),
            _ => None,
        });
        let rule_agents: Vec<(String, String)> = agents
            .iter()
            .filter(|a| d.allowed_agents.contains(&a.id) && caps_of(a).has(Capability::RunWorkers))
            .map(|a| (a.id.clone(), a.display_name.clone()))
            .collect();
        let chosen = self
            .rule_agent
            .clone()
            .filter(|id| rule_agents.iter().any(|(a, _)| a == id))
            .or_else(|| d.default_agent.clone());
        let chosen_name = chosen
            .as_deref()
            .and_then(|id| self.agent(id))
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "Pick an agent".into());
        let view = cx.entity().downgrade();
        let picker = Button::new("rule-agent")
            .sm()
            .label(format!("→ {chosen_name} ▾"))
            .cursor_pointer()
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in &rule_agents {
                    let id = id.clone();
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.rule_agent = Some(id.clone());
                            cx.notify();
                        });
                    }));
                }
                menu
            });
        let body = scroll_body("routing-body")
            .child(crate::style::heading_hint(
                "routing-heading",
                "Agents & routing",
                format!("Which agents may work in {}, which one is the default, and who gets what kind of task.", d.name),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Allowed in this project"))
                    .child(div().text_color(theme.muted_foreground).child(format!("· {allowed_n} of {}", agents.len())))
                    .child(div().flex_1())
                    .child(
                        Button::new("routing-connect").sm().quiet()
                            .ghost()
                            .label("Connect another agent")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.go_agents(window, cx))),
                    ),
            )
            .child(div().grid().grid_cols(2).gap_3().children(cards))
            .child(note(
                "The default takes any task no rule claims. Agents that need sign-in can be allowed now; the Orchestrator skips them until they verify.",
                &theme,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .child(bellona_components::hint_label(
                        "routing-rules-hint",
                        div().font_weight(FontWeight::SEMIBOLD).child("Routing rules"),
                        "read top to bottom, first match wins",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(rules)
                    .when(d.rules.is_empty(), |el| {
                        el.child(note("No rules. Everything goes to the default agent, which is fine to start with.", &theme))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.rule_when).field_sm().small()))
                            .child(picker)
                            .child(
                                Button::new("rule-add").sm().strong()
                                    .primary()
                                    .label("Add rule")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx))),
                            ),
                    ),
            )
            .when(!d.suggestions.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Suggested from the scan"))
                        .child(div().text_color(theme.muted_foreground).child(format!(
                            "· by {} · accept or dismiss, nothing applies by itself",
                            suggested_by.clone().unwrap_or_else(|| "the scan".into())
                        )))
                        .child(div().flex_1())
                        .child(
                            Button::new("sug-accept-all").sm()
                                .label("Accept all")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.edit_draft(cx, draft::accept_all))),
                        ),
                )
                .child(div().flex().flex_col().gap_1p5().children(suggestions))
            })
            .child(note(
                "Review rules (for example \u{201c}every PR is reviewed by a review-only agent\u{201d}) live on the next step with the other guards, so a review-only agent never ends up writing code by accident.",
                &theme,
            ));
        let default_name = d
            .default_agent
            .as_deref()
            .and_then(|id| self.agent(id))
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "none yet".into());
        let note_text = format!("Default: {default_name} · {} rules", d.rules.len());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(
                note_text,
                None,
                ("Continue to Safety & budget".into(), true),
                true,
                cx,
            ))
            .into_any_element()
    }

    fn go_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Screen::Agents, window, cx);
    }
}
