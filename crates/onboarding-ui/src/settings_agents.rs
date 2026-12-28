//! Settings › Agents (spec D1): the setup cards without the wizard. Re-test any agent,
//! add one (opens setup), remove one with the destructive confirm.

use bellona_components::DesignButton as _;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    radio::Radio,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::{AgentSpec, Capability, Verification, WarnReason, verify};

use crate::components::{CapabilityBadges, ConfirmDialog, Monogram};
use crate::host::{self, ProjectSummary, RemoveChoice, SetupEvent, SetupHost};
use crate::jobs::{Job, POLL};
use crate::setup::{act, caps_of, role};
use crate::style::{R_CARD, bad, note, ok, ok_bg, pill, warn, warn_bg};
use crate::{BackStep, ContinueStep, KEY_CONTEXT};

/// A test's progress (`Some(text)`) or result, by agent id.
type TestMsg = (String, Option<String>, Option<Verification>);

/// The remove confirm: which agent, and what happens to the projects that use it.
struct Removing {
    id: String,
    keep_rules: bool,
}

pub struct AgentsSettings {
    host: Rc<dyn SetupHost>,
    agents: Vec<AgentSpec>,
    projects: Vec<ProjectSummary>,
    /// What's running, by agent id.
    testing: HashMap<String, String>,
    jobs: Vec<Job<TestMsg>>,
    polling: bool,
    removing: Option<Removing>,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<SetupEvent> for AgentsSettings {}

impl Focusable for AgentsSettings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AgentsSettings {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = host::host(cx);
        let mut this = Self {
            agents: Vec::new(),
            projects: Vec::new(),
            host,
            testing: HashMap::new(),
            jobs: Vec::new(),
            polling: false,
            removing: None,
            error: None,
            focus: cx.focus_handle(),
        };
        this.refresh(cx);
        this
    }

    /// Reloads agents and projects from the host (after setup changed them).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.agents = self.host.agents(cx);
        self.projects = self.host.projects(cx);
        cx.notify();
    }

    pub fn retest(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(spec) = self.agents.iter().find(|a| a.id == id).cloned() else {
            return;
        };
        if self.testing.contains_key(id) {
            return;
        }
        self.testing.insert(id.to_string(), "Starting…".into());
        let vh = self.host.verify_host(cx);
        let tester = self.host.tester();
        let id = id.to_string();
        self.jobs.push(Job::start(move |emit, _| {
            let v = tester(&spec, vh.as_ref(), &mut |e| {
                let verify::VerifyEvent::Running(t) = e;
                emit((id.clone(), Some(t), None));
            });
            emit((id, None, Some(v)));
        }));
        if !self.polling {
            self.polling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    if !this.update(cx, |this, cx| this.poll(cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn retest_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.agents.iter().map(|a| a.id.clone()).collect();
        for id in ids {
            self.retest(&id, cx);
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let mut msgs = Vec::new();
        self.jobs.retain(|j| {
            let finished = j.finished();
            msgs.extend(j.drain());
            !finished
        });
        let mut changed = false;
        for (id, running, result) in msgs {
            if let Some(t) = running {
                self.testing.insert(id, t);
                continue;
            }
            self.testing.remove(&id);
            if let (Some(v), Some(spec)) = (result, self.agents.iter_mut().find(|a| a.id == id)) {
                spec.verification = v;
                let spec = spec.clone();
                if let Err(e) = self.host.save_agent(&spec, cx) {
                    self.error = Some(e);
                }
                changed = true;
            }
        }
        if changed {
            cx.emit(SetupEvent::AgentsChanged);
        }
        cx.notify();
        let running = !self.jobs.is_empty();
        self.polling = running;
        running
    }

    fn default_for(&self, id: &str) -> Vec<String> {
        self.projects
            .iter()
            .filter(|p| p.default_agent.as_deref() == Some(id))
            .map(|p| p.name.clone())
            .collect()
    }

    /// Projects that use the agent (default, allowed or in a rule), with rule counts.
    fn usage(&self, id: &str) -> Vec<(String, usize, bool)> {
        self.projects
            .iter()
            .filter(|p| p.default_agent.as_deref() == Some(id) || p.allowed.iter().any(|a| a == id))
            .map(|p| {
                let rules = p.rules.iter().filter(|(_, a)| a == id).count();
                (
                    p.name.clone(),
                    rules,
                    p.default_agent.as_deref() == Some(id),
                )
            })
            .collect()
    }

    /// The agent that takes over where a removed one was the default.
    fn replacement(&self, id: &str) -> Option<&AgentSpec> {
        self.agents
            .iter()
            .filter(|a| a.id != id && a.verification.is_ok())
            .find(|a| caps_of(a).can_be_default())
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.removing.take() else {
            return;
        };
        let choice = match (r.keep_rules, self.replacement(&r.id)) {
            (false, Some(a)) => RemoveChoice::Replace(a.id.clone()),
            _ => RemoveChoice::KeepRules,
        };
        match self.host.remove_agent(&r.id, choice, cx) {
            Ok(()) => {
                self.refresh(cx);
                cx.emit(SetupEvent::AgentsChanged);
                cx.emit(SetupEvent::ProjectsChanged);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn cancel(&mut self, _: &BackStep, _: &mut Window, cx: &mut Context<Self>) {
        if self.removing.take().is_some() {
            cx.notify();
        }
    }

    fn enter(&mut self, _: &ContinueStep, _: &mut Window, cx: &mut Context<Self>) {
        // Enter never confirms a destructive action.
        if self.removing.take().is_some() {
            cx.notify();
        }
    }

    fn status(&self, a: &AgentSpec, cx: &App) -> AnyElement {
        let theme = cx.theme();
        if self.testing.contains_key(&a.id) {
            return pill("testing…", theme.muted_foreground, theme.popover).into_any_element();
        }
        match &a.verification {
            Verification::Ok { .. } => pill("verified", ok(theme), ok_bg(theme)),
            Verification::Warn { .. } => pill("needs sign-in", warn(theme), warn_bg(theme)),
            Verification::Failed { .. } => pill("failing", bad(theme), crate::style::bad_bg(theme)),
            Verification::Unverified | Verification::Probing => {
                pill("unverified", theme.muted_foreground, theme.popover)
            }
        }
        .into_any_element()
    }

    fn row(&self, ix: usize, a: &AgentSpec, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = a.id.clone();
        let version = match &a.verification {
            Verification::Ok { version, .. } => version.clone(),
            Verification::Warn {
                reason: WarnReason::NotSignedIn { version, .. },
            } => version.clone(),
            _ => String::new(),
        };
        let place = a
            .cli
            .as_ref()
            .map(|c| format!("{} · {}", a.runs_on.label(), c.binary))
            .or_else(|| a.http.as_ref().map(|h| format!("HTTP · {}", h.base_url)))
            .unwrap_or_else(|| a.runs_on.label().to_string());
        let defaults = self.default_for(&a.id);
        let testing = self.testing.get(&a.id).cloned();
        let detail = match &a.verification {
            Verification::Warn {
                reason: WarnReason::NotSignedIn { login_cmd, .. },
            } => Some((
                format!("Not signed in. Run {login_cmd} in Terminal, then Re-test."),
                Some(login_cmd.clone()),
            )),
            Verification::Failed { .. } => Some((verify::describe(&a.verification, a), None)),
            _ => None,
        };
        let (id2, id3) = (id.clone(), id.clone());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2p5()
            .when(ix > 0, |el| el.border_t_1().border_color(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(300.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(Monogram::agent(a).size(28.))
                            .child(
                                div()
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
                                            .when(!version.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(version),
                                                )
                                            })
                                            .child(self.status(a, cx)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(place),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(role(a)),
                                    ),
                            ),
                    )
                    .child(div().flex_1().min_w_0().child(CapabilityBadges::new(
                        SharedString::from(format!("caps-{id}")),
                        caps_of(a),
                    )))
                    .child(
                        div()
                            .w(px(140.))
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(if defaults.is_empty() {
                                "—".to_string()
                            } else {
                                defaults.join(", ")
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .flex_none()
                            .child(
                                Button::new(SharedString::from(format!("retest-{id}")))
                                    .sm()
                                    .label("Re-test")
                                    .loading(testing.is_some())
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.retest(&id2, cx)),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!("remove-{id}")))
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Remove")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.removing = Some(Removing {
                                            id: id3.clone(),
                                            keep_rules: false,
                                        });
                                        // Esc and Enter cancel (Enter never confirms).
                                        this.focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(testing, |el, t| el.child(note(t, &theme).pl(px(40.))))
            .when_some(detail, |el, (text, cmd)| {
                el.child(
                    div()
                        .pl(px(40.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(warn(&theme)).child(text))
                        .when_some(cmd, |el, cmd| {
                            el.child(
                                Button::new(SharedString::from(format!("term-{id}")))
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Open Terminal")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(SetupEvent::OpenTerminal {
                                            cwd: None,
                                            command: Some(cmd.clone()),
                                        })
                                    })),
                            )
                        }),
                )
            })
    }

    fn render_remove(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.removing.as_ref()?;
        let a = self.agents.iter().find(|a| a.id == r.id)?;
        let theme = cx.theme().clone();
        let usage = self.usage(&a.id);
        let replacement = self.replacement(&a.id).map(|a| a.display_name.clone());
        let usage_line = if usage.is_empty() {
            "No project uses this agent.".to_string()
        } else {
            usage
                .iter()
                .map(|(name, rules, default)| {
                    let mut s = name.clone();
                    if *default {
                        s.push_str(" · default");
                    }
                    if *rules > 0 {
                        s.push_str(&format!(" · {rules} rules"));
                    }
                    s
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        let keep = r.keep_rules;
        let affected = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().child(usage_line))
            .when(!usage.is_empty(), |el| {
                el.when_some(replacement.clone(), |el, name| {
                    el.child(
                        Radio::new("remove-replace")
                            .checked(!keep)
                            .label(format!("Make {name} the default where this agent was, and drop its routing rules"))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(r) = this.removing.as_mut() {
                                    r.keep_rules = false;
                                }
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Radio::new("remove-keep")
                        .checked(keep || replacement.is_none())
                        .label("Keep the rules pointing at it; the Orchestrator skips them until an agent with this name is added again")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(r) = this.removing.as_mut() {
                                r.keep_rules = true;
                            }
                            cx.notify();
                        })),
                )
            })
            .child(note("Running Workers from this agent finish their current step and then stop.", &theme));
        Some(
            ConfirmDialog::new(
                "remove-agent",
                format!("Remove {}?", a.display_name),
                "Bellona forgets this agent. Nothing is uninstalled and no project files change.",
                "Remove agent",
            )
            .monogram(Monogram::agent(a).size(28.))
            .affected(affected)
            .on_cancel(act(cx, |this: &mut Self, _, cx| {
                this.removing = None;
                cx.notify();
            }))
            .on_confirm(act(cx, |this: &mut Self, _, cx| this.confirm_remove(cx)))
            .into_any_element(),
        )
    }
}

impl Render for AgentsSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let any_testing = !self.testing.is_empty();
        let agents = self.agents.clone();
        let rows: Vec<AnyElement> = agents
            .iter()
            .enumerate()
            .map(|(i, a)| self.row(i, a, cx).into_any_element())
            .collect();
        let chat_ok = agents
            .iter()
            .any(|a| a.verification.is_ok() && caps_of(a).has(Capability::Chat));
        let body = div()
            .id("settings-agents")
            .size_full()
            .overflow_y_scroll()
            .px(px(32.))
            .py_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(crate::style::heading_hint(
                        "agents-settings-heading",
                        "Connected agents",
                        "The same cards as setup, without the wizard. Re-test any time; Bellona also re-tests on launch and when a project selects an agent.",
                        cx,
                    ).flex_1())
                    .child(
                        Button::new("retest-all").sm()
                            .label(if any_testing { "Re-testing…" } else { "Re-test all" })
                            .loading(any_testing)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.retest_all(cx))),
                    )
                    .child(
                        Button::new("add-agent").sm().strong()
                            .primary()
                            .label("Add agent")
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::AddAgent { manual: false }))),
                    ),
            )
            .when(agents.is_empty(), |el| {
                let (v1, v2) = (cx.entity().downgrade(), cx.entity().downgrade());
                el.child(
                    crate::empty::EmptyState::new(
                        "No agents yet",
                        "Agents do the work: Bellona finds the coding-agent CLIs already on this Mac and runs each in its own worktree.",
                    )
                    .primary("Detect agents", move |_, cx| {
                        let _ = v1.update(cx, |_, cx| cx.emit(SetupEvent::AddAgent { manual: false }));
                    })
                    .ghost("Add manually", move |_, cx| {
                        let _ = v2.update(cx, |_, cx| cx.emit(SetupEvent::AddAgent { manual: true }));
                    }),
                )
            })
            .when(!agents.is_empty(), |el| {
                el.child(
                    div()
                        .rounded(px(R_CARD))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted)
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(theme.border)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(div().w(px(300.)).child("Agent"))
                                .child(div().flex_1().child("Can do"))
                                .child(div().w(px(140.)).child("Default for"))
                                .child(div().w(px(130.))),
                        )
                        .children(rows),
                )
            })
            .when(!agents.is_empty() && !chat_ok, |el| {
                el.child(div().text_sm().text_color(warn(&theme)).child(
                    "No verified agent can chat yet. Chat and the Orchestrator need one; sign one in and Re-test.",
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(note(
                        "Where an agent runs (this Mac, an SSH host, a cloud environment) is part of the agent, set when you add it. The hosts themselves live under",
                        &theme,
                    ))
                    .child(
                        Button::new("open-envs").sm().quiet()
                            .ghost()
                            .label("Environments")
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::OpenEnvironments))),
                    ),
            )
            .when_some(self.error.clone(), |el, e| el.child(div().text_sm().text_color(bad(&theme)).child(e)));
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::enter))
            .relative()
            .size_full()
            .child(body)
            .children(self.render_remove(cx))
    }
}
