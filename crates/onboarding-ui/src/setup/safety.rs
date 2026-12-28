//! Safety & budget: protections (each saying which agents it covers), autonomy, the
//! daily cap and parallel Workers, and optional per-Domain overrides.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::Input,
    switch::Switch,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::{AgentSpec, Autonomy, Capability, draft};

use super::routing::caps_of;
use super::{SetupView, act_with, scroll_body};
use crate::components::{AppliesTo, Monogram, SafetyToggleCard};
use crate::style::{R_CARD, R_CONTROL, mono, note};

const CAPS: [u32; 4] = [10, 25, 50, 100];
const WORKERS: [u8; 4] = [2, 4, 6, 8];

impl SetupView {
    /// Suggestions for the step, made once per draft: protected paths from the repo,
    /// Domain overrides, and a review-only agent as reviewer.
    pub(crate) fn prepare_safety(&mut self, cx: &mut Context<Self>) {
        if self.safety_prepared {
            return;
        }
        self.safety_prepared = true;
        let reviewer = self.allowed_specs().into_iter().find(|a| {
            let c = caps_of(a);
            !c.has(Capability::Chat) && c.has(Capability::RunWorkers) && a.verification.is_ok()
        });
        self.edit_draft(cx, |d| {
            let defaults = onboarding_core::SafetyConfig::default().protected_paths;
            if d.safety.protected_paths == defaults {
                d.safety.protected_paths = draft::suggest_protected(&d.key.path);
            }
            draft::suggest_overrides(&mut d.domains);
            if d.safety.review_agent.is_none() {
                d.safety.review_agent = reviewer.map(|a| a.id.clone());
            }
        });
    }

    pub(crate) fn allowed_specs(&self) -> Vec<AgentSpec> {
        let Some(d) = self.draft.as_ref() else {
            return Vec::new();
        };
        self.agents
            .iter()
            .filter(|a| d.allowed_agents.contains(&a.id))
            .cloned()
            .collect()
    }

    fn choice_row<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: Vec<(T, String)>,
        current: T,
        on_pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let on_pick = std::rc::Rc::new(on_pick);
        div()
            .flex()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(R_CONTROL))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.border)
            .children(options.into_iter().enumerate().map(|(i, (value, label))| {
                let on = value == current;
                let f = on_pick.clone();
                div()
                    .id(SharedString::from(format!("{id}-{i}")))
                    .flex_1()
                    .h(px(28.))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .text_sm()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(on, |el| {
                        el.bg(theme.popover).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!on, |el| el.text_color(theme.muted_foreground))
                    .pressable()
                    .on_click(cx.listener(move |this, _, _, cx| f(this, value, cx)))
                    .child(label)
            }))
    }

    pub(super) fn render_safety(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(d) = self.draft.clone() else {
            return div().into_any_element();
        };
        let s = d.safety.clone();
        let allowed = self.allowed_specs();
        let applies: Vec<AppliesTo> = allowed
            .iter()
            .filter(|a| {
                a.kind == onboarding_core::AgentKind::Cli
                    || a.kind == onboarding_core::AgentKind::Protocol
            })
            .map(|a| AppliesTo {
                monogram: Monogram::agent(a),
                name: a.display_name.clone(),
                exempt: caps_of(a)
                    .sandboxes_itself
                    .then(|| "brings its own sandbox, so it is skipped".to_string()),
            })
            .collect();
        let reviewer = s
            .review_agent
            .as_deref()
            .and_then(|id| self.agent(id))
            .cloned();
        let sandbox = SafetyToggleCard::new(
            "safety-sandbox",
            "macOS sandbox",
            if s.sandbox.is_some() { "CLI agents that don't sandbox themselves" } else { "unavailable here" },
            if s.sandbox.is_some() {
                "Confines each Worker's writes to its own worktree with Seatbelt. Nothing outside the repo can be changed, even by a misbehaving agent."
            } else {
                "The sandbox needs macOS. On this system Bellona relies on each agent's own sandbox and on git worktrees. Protected paths and autonomy still apply."
            },
            s.sandbox,
        )
        .applies(applies)
        .on_toggle(act_with(cx, |this, on: &bool, _, cx| {
            let on = *on;
            this.edit_draft(cx, |d| d.safety.sandbox = Some(on))
        }));
        let worktree = SafetyToggleCard::new(
            "safety-worktree",
            "A worktree per Worker",
            "all agents",
            "Every Worker gets its own branch and folder (an APFS clone when available, so it is instant). Your checkout is never touched.",
            Some(s.worktree_per_worker),
        )
        .on_toggle(act_with(cx, |this, on: &bool, _, cx| {
            let on = *on;
            this.edit_draft(cx, |d| d.safety.worktree_per_worker = on)
        }));
        let protected = div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(R_CARD))
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Protected paths"))
                    .child(crate::style::pill("all agents", theme.muted_foreground, theme.popover)),
            )
            .child(note("Agents can read these but must ask you before writing. Suggested from the scan; edit freely.", &theme))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(s.protected_paths.iter().enumerate().map(|(i, p)| {
                        let p2 = p.clone();
                        div()
                            .id(SharedString::from(format!("protected-{i}")))
                            .h(px(24.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .rounded(px(8.))
                            .bg(theme.popover)
                            .child(mono(p.clone(), &theme))
                            .child(
                                div()
                                    .id(SharedString::from(format!("protected-rm-{i}")))
                                    .cursor_pointer()
                                    .text_color(theme.muted_foreground)
                                    .hover(|s| s.text_color(theme.foreground))
                                    .press()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let p = p2.clone();
                                        this.edit_draft(cx, |d| d.safety.protected_paths.retain(|x| *x != p))
                                    }))
                                    .child("×"),
                            )
                    }))
                    .child(div().w(px(260.)).child(Input::new(&self.protected_input).field_sm().small())),
            );
        let review = reviewer.clone().map(|r| {
            let on = true;
            SafetyToggleCard::new(
                "safety-review",
                "Every PR is reviewed first",
                format!("by {}", r.display_name),
                "A review-only agent reads each PR before it reaches you. Merge waits for a passing review and green CI.",
                Some(on),
            )
            .on_toggle(act_with(cx, |this, on: &bool, _, cx| {
                if !*on {
                    this.edit_draft(cx, |d| d.safety.review_agent = None)
                }
            }))
        });
        let level = s.autonomy;
        let cap = s.daily_cap_usd;
        let workers = s.max_workers;
        let n_domains = d.domains.len().max(1);
        let overrides = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().w(px(140.)).child("Domain"))
                    .child(div().w(px(170.)).child("Autonomy"))
                    .child(div().w(px(100.)).child("Daily cap"))
                    .child(div().w(px(80.)).child("Workers"))
                    .child(div().flex_1().child("Ask before merge")),
            )
            .children(d.domains.iter().enumerate().map(|(i, dom)| {
                let auto = dom
                    .autonomy_override
                    .map(|a| a.label().to_string())
                    .unwrap_or_else(|| "project default".into());
                let merge = dom.ask_before_merge;
                div()
                    .h(px(34.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .hover(|s| s.bg(theme.muted))
                    .text_sm()
                    .child(
                        div()
                            .w(px(140.))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().size(px(10.)).rounded(px(3.)).bg(crate::style::hex(onboarding_core::identity::domain_color(dom.colour_slot))))
                            .child(dom.name.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("ov-auto-{i}")))
                            .w(px(170.))
                            .cursor_pointer()
                            .text_color(if dom.autonomy_override.is_some() { theme.foreground } else { theme.muted_foreground })
                            .hover(|s| s.underline())
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_draft(cx, |d| {
                                    if let Some(dom) = d.domains.get_mut(i) {
                                        dom.autonomy_override = next_override(dom.autonomy_override);
                                    }
                                })
                            }))
                            .child(auto),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("ov-cap-{i}")))
                            .w(px(100.))
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.underline())
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_draft(cx, |d| {
                                    if let Some(dom) = d.domains.get_mut(i) {
                                        dom.cap_override = next_in(dom.cap_override, &CAPS);
                                    }
                                })
                            }))
                            .child(dom.cap_override.map(|c| format!("${c}")).unwrap_or_else(|| "—".into())),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("ov-workers-{i}")))
                            .w(px(80.))
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.underline())
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_draft(cx, |d| {
                                    if let Some(dom) = d.domains.get_mut(i) {
                                        dom.workers_override = next_in(dom.workers_override, &WORKERS);
                                    }
                                })
                            }))
                            .child(dom.workers_override.map(|w| w.to_string()).unwrap_or_else(|| "—".into())),
                    )
                    .child(
                        div().flex_1().child(
                            Switch::new(SharedString::from(format!("ov-merge-{i}")))
                                .checked(merge)
                                .xsmall()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    let on = *on;
                                    this.edit_draft(cx, |d| {
                                        if let Some(dom) = d.domains.get_mut(i) {
                                            dom.ask_before_merge = on;
                                        }
                                    })
                                })),
                        ),
                    )
            }))
            .child(note("Click a cell to change it. Suggested: data and infra start read-only; money and auth ask before writing.", &theme));
        let body = scroll_body("safety-body")
            .child(crate::style::heading_hint(
                "safety-heading",
                "Safety & budget",
                "What agents may touch, how much they may decide on their own, and how much they may spend today.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_sm()
                    .child(bellona_components::hint_label(
                        "safety-protections-hint",
                        div().font_weight(FontWeight::SEMIBOLD).child("Protections"),
                        "each one says which agents it applies to",
                        cx,
                    )),
            )
            .child(div().grid().grid_cols(2).gap_3().child(sandbox).child(worktree))
            .child(protected)
            .children(review)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_sm()
                    .child(bellona_components::hint_label(
                        "safety-autonomy-hint",
                        div().font_weight(FontWeight::SEMIBOLD).child("Autonomy"),
                        "what agents may decide without asking",
                        cx,
                    )),
            )
            .child(self.choice_row(
                "autonomy",
                Autonomy::ALL.iter().map(|a| (*a, a.label().to_string())).collect(),
                level,
                |this, v, cx| this.edit_draft(cx, |d| d.safety.autonomy = v),
                cx,
            ))
            .child(div().text_sm().child(draft::autonomy_explainer(level)))
            .child(note(
                "Applies to every allowed agent · Coordinators may approve a Worker's plan · merges need green CI and a passing review",
                &theme,
            ))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Budget & limits"))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().child("Daily spending cap"))
                            .child(self.choice_row(
                                "cap",
                                CAPS.iter().map(|c| (Some(*c), format!("${c}"))).chain([(None, "No cap".to_string())]).collect(),
                                cap,
                                |this, v, cx| this.edit_draft(cx, |d| d.safety.daily_cap_usd = v),
                                cx,
                            ))
                            .child(note("Warns at 80 %, pauses the project at 100 %. Per-agent usage windows are separate and shown in the Command Center.", &theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().child("Max Workers in parallel per Coordinator"))
                            .child(self.choice_row(
                                "workers",
                                WORKERS.iter().map(|w| (*w, w.to_string())).collect(),
                                workers,
                                |this, v, cx| this.edit_draft(cx, |d| d.safety.max_workers = v),
                                cx,
                            ))
                            .child(note(
                                format!("{n_domains} Domains × {workers} = up to {} Workers at once.", n_domains * workers as usize),
                                &theme,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Per-Domain overrides"))
                    .child(div().text_color(theme.muted_foreground).child("· optional"))
                    .child(div().flex_1())
                    .child(
                        Button::new("ov-toggle").sm().quiet()
                            .ghost()
                            .label(if self.show_overrides { "Hide" } else { "Show" })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_overrides = !this.show_overrides;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.show_overrides, |el| el.child(overrides));
        let sandbox_foot = match s.sandbox {
            Some(true) => "sandbox on",
            Some(false) => "sandbox off",
            None => "no sandbox on this OS",
        };
        let note_text = format!(
            "{} · {} · {workers} Workers per Coordinator · {sandbox_foot}",
            level.label(),
            cap.map(|c| format!("${c}/day"))
                .unwrap_or_else(|| "no cap".into())
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(
                note_text,
                None,
                ("Continue to Units & icons".into(), true),
                true,
                cx,
            ))
            .into_any_element()
    }
}

/// project default → each level → project default.
fn next_override(cur: Option<Autonomy>) -> Option<Autonomy> {
    match cur {
        None => Some(Autonomy::ALL[0]),
        Some(a) => Autonomy::ALL
            .iter()
            .position(|x| *x == a)
            .and_then(|i| Autonomy::ALL.get(i + 1))
            .copied(),
    }
}

/// none → each option → none.
fn next_in<T: Copy + PartialEq>(cur: Option<T>, options: &[T]) -> Option<T> {
    match cur {
        None => options.first().copied(),
        Some(v) => options
            .iter()
            .position(|x| *x == v)
            .and_then(|i| options.get(i + 1))
            .copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::{next_in, next_override};
    use onboarding_core::Autonomy;

    #[test]
    fn overrides_cycle_back_to_the_project_default() {
        let mut v = None;
        let mut seen = 0;
        loop {
            v = next_override(v);
            seen += 1;
            if v.is_none() {
                break;
            }
        }
        assert_eq!(seen, Autonomy::ALL.len() + 1);
        assert_eq!(next_in(Some(8u8), &[2, 4, 6, 8]), None);
        assert_eq!(next_in(None, &[2u8, 4]), Some(2));
    }
}
