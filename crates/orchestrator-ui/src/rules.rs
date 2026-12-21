//! The project rules editor (§7G): Settings › Projects › *project* › Rules.
//!
//! One page per [`RuleSection`]. Each has the input row (a sentence · an agent · Add ·
//! Suggest), its rules as [`RuleRow`]s, and, where the section is a setting rather than
//! sentences, its controls: approval mode per role, the Budgets table, worker limits and
//! cleanup, the stale-item auto-answer, and agent accounts. The top bar says which file
//! the section saves to. Every change goes through the [`Store`]'s runtime.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonGroup, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    model::{
        AccountPin, Actor, Autonomy, Budget, NeedAnswer, NeedKind, NeedState, ProjectPolicy, Rule,
        RuleSection, Snapshot, WindowAction,
    },
    rules, text,
};

use crate::components::{RuleRow, bar, color, mono_chip, pill, theme};
use crate::store::Store;

/// The section titles, in order, for a host that lists them in its own sidebar.
pub const RULE_SECTIONS: [&str; 9] = [
    "Routing",
    "Review",
    "Autonomy",
    "Merge policy",
    "Approval mode",
    "Budgets",
    "Limits",
    "Protected paths",
    "Accounts",
];

const MODES: [Autonomy; 4] = [
    Autonomy::ReadOnlyPlan,
    Autonomy::AskOnWrite,
    Autonomy::ScopedAutoApprove,
    Autonomy::FullAccess,
];
const AGENTS: [&str; 4] = ["claude", "codex", "gemini", "coderabbit"];
const PARALLEL: [u8; 6] = [1, 2, 4, 6, 8, 12];
const STALE_MIN: [Option<u32>; 4] = [None, Some(10), Some(30), Some(60)];
const CAP_STEP: f64 = 5.0;

pub struct RulesView {
    focus_handle: FocusHandle,
    /// The project shown; `None` for the first one.
    project: Option<String>,
    section: usize,
    /// The host lists the sections in its own sidebar, so the view hides its nav.
    embedded: bool,
    input: Entity<InputState>,
    /// The input row's agent; `None` lets the sentence decide.
    agent: Option<&'static str>,
    suggestions: Vec<String>,
    message: Option<(SharedString, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl RulesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Write a rule, e.g. “Send auth work to Codex”")
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.add(window, cx);
            }
        });
        Self {
            focus_handle: cx.focus_handle(),
            project: None,
            section: 0,
            embedded: false,
            input,
            agent: None,
            suggestions: Vec::new(),
            message: None,
            _subscriptions: vec![enter],
        }
    }

    /// Shows `project`'s rules (`None`: the first project).
    pub fn set_project(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            self.suggestions.clear();
            self.message = None;
            cx.notify();
        }
    }

    pub fn set_embedded(&mut self, embedded: bool, cx: &mut Context<Self>) {
        self.embedded = embedded;
        cx.notify();
    }

    /// The index in [`RULE_SECTIONS`] on display.
    pub fn section(&self) -> usize {
        self.section
    }

    pub fn select_section(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.section = ix.min(RuleSection::ALL.len() - 1);
        self.suggestions.clear();
        self.message = None;
        cx.notify();
    }

    fn current(&self) -> RuleSection {
        RuleSection::ALL[self.section]
    }

    fn project_id(&self, s: &Snapshot) -> Option<String> {
        let own = |id: &str| s.project(id).is_some_and(|p| !p.linked);
        self.project
            .clone()
            .filter(|p| own(p))
            .or_else(|| s.projects.iter().find(|p| !p.linked).map(|p| p.id.clone()))
    }

    /// Runs `f` against the runtime and shows `done`, or the error.
    fn run(
        &mut self,
        done: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&dyn orchestrator_core::runtime::Runtime) -> anyhow::Result<()>,
    ) -> bool {
        let Some(runtime) = Store::global(cx).and_then(|s| s.runtime()) else {
            self.message = Some(("No runtime is connected.".into(), true));
            cx.notify();
            return false;
        };
        let ok = match f(runtime.as_ref()) {
            Ok(()) => {
                self.message = Some((done.into(), false));
                true
            }
            Err(err) => {
                self.message = Some((err.to_string().into(), true));
                false
            }
        };
        crate::store::changed(cx);
        cx.notify();
        ok
    }

    /// Adds the input's sentence as a rule, in the section it belongs to.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sentence = self.input.read(cx).value().trim().to_string();
        let Some(store) = Store::global(cx).cloned() else {
            return;
        };
        if sentence.is_empty() {
            return;
        }
        let rule = {
            let s = store.read();
            let Some(project) = self.project_id(&s) else {
                self.message = Some(("Onboard a project first.".into(), true));
                cx.notify();
                return;
            };
            let areas: Vec<&str> = s
                .coordinators
                .iter()
                .filter(|c| c.project == project)
                .map(|c| c.id.as_str())
                .collect();
            let (section, when, then) = rules::draft(&sentence, self.current(), self.agent, &areas);
            let taken: Vec<&str> = s.rules.iter().map(|r| r.id.as_str()).collect();
            Rule {
                id: rules::new_id(&sentence, &taken),
                project,
                section,
                sentence: sentence.clone(),
                when,
                then,
                enabled: true,
                last_fired_at: None,
                fired_this_week: 0,
            }
        };
        let section = rule.section;
        let done = format!("Added to {}", section.label());
        if self.run(done, cx, |rt| rt.save_rule(rule)) {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.suggestions.retain(|s| *s != sentence);
            if let Some(ix) = RuleSection::ALL.iter().position(|s| *s == section) {
                self.section = ix;
            }
        }
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        let Some(store) = Store::global(cx).cloned() else {
            return;
        };
        let s = store.read();
        self.suggestions = self
            .project_id(&s)
            .map(|p| rules::suggest(&s, &p))
            .unwrap_or_default();
        self.message = self.suggestions.is_empty().then(|| {
            (
                "Nothing to suggest: this project has the usual rules.".into(),
                false,
            )
        });
        drop(s);
        cx.notify();
    }

    fn toggle(&mut self, mut rule: Rule, on: bool, cx: &mut Context<Self>) {
        rule.enabled = on;
        let done = if on { "Rule on" } else { "Rule off" };
        self.run(done, cx, |rt| rt.save_rule(rule));
    }

    fn remove(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        self.run("Rule removed", cx, |rt| rt.remove_rule(&project, &id));
    }

    /// Changes `scope`'s budget with `f`, adding it at no cap first. A budget left without
    /// a cap is dropped.
    fn edit_budget(
        &mut self,
        scope: String,
        label: String,
        f: fn(&mut Budget),
        cx: &mut Context<Self>,
    ) {
        self.update_policy(cx, |p| {
            let ix = match p.budgets.iter().position(|b| b.scope == scope) {
                Some(ix) => ix,
                None => {
                    p.budgets.push(Budget {
                        scope,
                        label,
                        cap_usd: 0.0,
                        used_usd: 0.0,
                        pause: true,
                    });
                    p.budgets.len() - 1
                }
            };
            f(&mut p.budgets[ix]);
            p.budgets.retain(|b| b.cap_usd > 0.0);
        });
    }

    /// Changes the shown project's policy with `f`.
    fn update_policy(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ProjectPolicy)) {
        let Some(store) = Store::global(cx).cloned() else {
            return;
        };
        let policy = {
            let s = store.read();
            let Some(project) = self.project_id(&s) else {
                return;
            };
            let mut policy = s.policy(&project);
            f(&mut policy);
            policy
        };
        self.run("Saved", cx, |rt| rt.set_policy(policy));
    }
}

impl Focusable for RulesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A segmented control over `labels`, `selected` highlighted. `on_pick` gets the index.
fn segmented(
    id: impl Into<SharedString>,
    labels: impl IntoIterator<Item = String>,
    selected: Option<usize>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> ButtonGroup {
    let id: SharedString = id.into();
    ButtonGroup::new(id.clone())
        .small()
        .outline()
        .children(labels.into_iter().enumerate().map(|(ix, label)| {
            Button::new(SharedString::from(format!("{id}-{ix}")))
                .label(label)
                .selected(selected == Some(ix))
        }))
        .on_click(move |clicks, window, cx| {
            if let Some(ix) = clicks.first() {
                on_pick(*ix, window, cx)
            }
        })
}

fn mode_label(mode: Autonomy) -> String {
    match mode {
        Autonomy::ReadOnlyPlan => "Read-only plan",
        Autonomy::AskOnWrite => "Ask on write / shell",
        Autonomy::ScopedAutoApprove => "Scoped auto-approve",
        Autonomy::FullAccess => "Full access",
    }
    .into()
}

fn section_title(theme: &Theme, title: &str, detail: &str) -> Div {
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(detail.to_string()),
        )
}

fn row(label: impl Into<SharedString>, theme: &Theme) -> Div {
    h_flex().gap_3().items_center().min_h(px(36.)).child(
        div()
            .w(px(150.))
            .flex_none()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(label.into()),
    )
}

impl RulesView {
    fn nav(&self, s: &Snapshot, project: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        v_flex()
            .w(px(190.))
            .flex_none()
            .h_full()
            .p_2()
            .gap_0p5()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .children(RuleSection::ALL.iter().enumerate().map(|(ix, section)| {
                let count = s
                    .rules
                    .iter()
                    .filter(|r| r.project == project && r.section == *section)
                    .count();
                let active = ix == self.section;
                let hover = theme.accent;
                h_flex()
                    .id(("rules-nav", ix))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |el| el.bg(theme.secondary))
                    .hover(move |el| el.bg(hover))
                    .child(div().flex_1().child(section.label()))
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(count.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.select_section(ix, cx)))
            }))
    }

    fn input_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let agent = self.agent;
        let agent_ix = agent
            .and_then(|a| AGENTS.iter().position(|x| *x == a))
            .map(|ix| ix + 1);
        let labels = std::iter::once("Any agent".to_string())
            .chain(AGENTS.iter().map(|a| text::agent_name(a).to_string()));
        let this = cx.entity().downgrade();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_0p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .child(Input::new(&self.input).appearance(false)),
                    )
                    .child(
                        Button::new("rules-add")
                            .small()
                            .primary()
                            .icon(IconName::Plus)
                            .label("Add")
                            .tooltip("Add the rule (enter)")
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .child(
                        Button::new("rules-suggest")
                            .small()
                            .ghost()
                            .icon(IconName::Sparkles)
                            .label("Suggest")
                            .tooltip("Rules this project is missing")
                            .on_click(cx.listener(|this, _, _, cx| this.suggest(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("For"),
                    )
                    .child(segmented("rules-agent", labels, agent_ix.or(Some(0)), {
                        let this = this.clone();
                        move |ix, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.agent = ix.checked_sub(1).map(|i| AGENTS[i]);
                                cx.notify();
                            });
                        }
                    })),
            )
            .when(!self.suggestions.is_empty(), |el| {
                el.child(h_flex().flex_wrap().gap_1p5().children(
                    self.suggestions.iter().enumerate().map(|(ix, idea)| {
                        let idea = idea.clone();
                        Button::new(("rules-idea", ix))
                            .xsmall()
                            .outline()
                            .label(idea.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.input.update(cx, |input, cx| {
                                    input.set_value(idea.clone(), window, cx)
                                });
                            }))
                    }),
                ))
            })
    }

    fn rule_rows(
        &self,
        s: &Snapshot,
        project: &str,
        section: RuleSection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows: Vec<&Rule> = s
            .rules
            .iter()
            .filter(|r| r.project == project && r.section == section)
            .collect();
        if rows.is_empty() {
            return div()
                .py_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("No rules here yet. Write one above.");
        }
        let this = cx.entity().downgrade();
        v_flex().children(rows.into_iter().map(|rule| {
            let toggle = {
                let this = this.clone();
                let rule = rule.clone();
                move |on: bool, _: &mut Window, cx: &mut App| {
                    let rule = rule.clone();
                    let _ = this.update(cx, |this, cx| this.toggle(rule, on, cx));
                }
            };
            let (project, id) = (rule.project.clone(), rule.id.clone());
            let body: AnyElement = if section == RuleSection::Paths {
                self.path_row(rule, toggle, theme).into_any_element()
            } else {
                RuleRow::new(rule).on_toggle(toggle).into_any_element()
            };
            h_flex()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().child(body))
                .child(
                    Button::new(SharedString::from(format!("rule-remove-{}", rule.id)))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Remove the rule")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove(project.clone(), id.clone(), cx)
                        })),
                )
        }))
    }

    /// A protected path: a toggle · the glob · its policy · how often it blocked.
    fn path_row(
        &self,
        rule: &Rule,
        toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
        theme: &Theme,
    ) -> Div {
        let glob = rule
            .when
            .strip_prefix("path ~ ")
            .unwrap_or(&rule.when)
            .to_string();
        let policy = rule.then.strip_prefix("policy: ").unwrap_or(&rule.then);
        let tone = match policy {
            "never" => Token::Bad,
            "owner" => Token::Warn,
            _ => Token::MutedForeground,
        };
        let blocked = match rule.fired_this_week {
            0 => "never blocked".to_string(),
            n => format!("blocked {n}× this week"),
        };
        h_flex()
            .min_h(px(36.))
            .gap_2()
            .items_center()
            .text_sm()
            .when(!rule.enabled, |el| el.opacity(0.6))
            .child(
                Switch::new(SharedString::from(format!("path-{}", rule.id)))
                    .checked(rule.enabled)
                    .on_click(move |on: &bool, w, cx| toggle(*on, w, cx)),
            )
            .child(mono_chip(
                if glob.is_empty() {
                    rule.sentence.clone()
                } else {
                    glob
                },
                theme,
            ))
            .child(pill(policy.to_string(), tone, theme))
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(blocked),
            )
    }

    fn approval(&self, policy: &ProjectPolicy, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let pick = |f: fn(&mut ProjectPolicy, Option<Autonomy>)| {
            let this = this.clone();
            move |ix: usize, _: &mut Window, cx: &mut App| {
                let mode = ix.checked_sub(1).map(|i| MODES[i]);
                let _ = this.update(cx, |this, cx| this.update_policy(cx, |p| f(p, mode)));
            }
        };
        let modes = || MODES.iter().map(|m| mode_label(*m));
        let role = |id: &'static str,
                    mode: Option<Autonomy>,
                    f: fn(&mut ProjectPolicy, Option<Autonomy>)| {
            let selected = mode
                .and_then(|m| MODES.iter().position(|x| *x == m))
                .map_or(Some(0), |ix| Some(ix + 1));
            segmented(
                id,
                std::iter::once("Same as project".to_string()).chain(modes()),
                selected,
                pick(f),
            )
        };
        let base = MODES.iter().position(|m| *m == policy.approval);
        let overrides: Vec<String> = [
            ("coordinators", policy.coordinator_approval),
            ("workers", policy.worker_approval),
        ]
        .into_iter()
        .filter_map(|(who, m)| m.map(|m| format!("{who} {}", m.label())))
        .collect();
        v_flex()
            .gap_1()
            .child(
                row("Project", theme).child(segmented("approval-project", modes(), base, {
                    let this = this.clone();
                    move |ix, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.update_policy(cx, |p| p.approval = MODES[ix])
                        });
                    }
                })),
            )
            .child(row("Coordinators", theme).child(role(
                "approval-coordinator",
                policy.coordinator_approval,
                |p, m| p.coordinator_approval = m,
            )))
            .child(row("Workers", theme).child(role(
                "approval-worker",
                policy.worker_approval,
                |p, m| p.worker_approval = m,
            )))
            .child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if overrides.is_empty() {
                        "No overrides: every role follows the project.".to_string()
                    } else {
                        format!("Overrides: {}", overrides.join(" · "))
                    }),
            )
    }

    fn budgets(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // The project, with or without a cap, then every other capped scope.
        let mut scopes: Vec<(String, String)> = vec![(
            policy.project.clone(),
            s.project(&policy.project)
                .map_or(policy.project.clone(), |p| p.name.clone()),
        )];
        for b in &policy.budgets {
            if !scopes.iter().any(|(id, _)| *id == b.scope) {
                scopes.push((b.scope.clone(), b.label.clone()));
            }
        }
        let header = h_flex()
            .gap_3()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(150.)).child("Scope"))
            .child(div().w(px(150.)).child("Daily cap"))
            .child(div().w(px(190.)).child("Used today"))
            .child(div().child("On limit"));
        let this = cx.entity().downgrade();
        v_flex()
            .child(header)
            .children(scopes.into_iter().enumerate().map(|(ix, (scope, label))| {
                let budget = policy.budgets.iter().find(|b| b.scope == scope).cloned();
                let edit = |f: fn(&mut Budget)| {
                    let (scope, label) = (scope.clone(), label.clone());
                    cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.edit_budget(scope.clone(), label.clone(), f, cx)
                    })
                };
                let cap = budget.as_ref().map_or(0.0, |b| b.cap_usd);
                let used = budget.as_ref().map_or(0.0, |b| b.used_usd);
                let pct = if cap > 0.0 {
                    ((used / cap) * 100.0).round().clamp(0.0, 100.0) as u8
                } else {
                    0
                };
                let fill = color(
                    if pct >= 90 {
                        Token::Bad
                    } else if pct >= 70 {
                        Token::Warn
                    } else {
                        Token::Ok
                    },
                    theme,
                );
                h_flex()
                    .gap_3()
                    .min_h(px(36.))
                    .items_center()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().w(px(150.)).truncate().child(label.clone()))
                    .child(
                        h_flex()
                            .w(px(150.))
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new(("cap-down", ix))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Minus)
                                    .tooltip("Lower the cap")
                                    .disabled(cap <= 0.0)
                                    .on_click(edit(|b| {
                                        b.cap_usd = (b.cap_usd - CAP_STEP).max(0.0)
                                    })),
                            )
                            .child(div().w(px(52.)).text_center().child(if cap > 0.0 {
                                format!("${cap:.0}")
                            } else {
                                "none".into()
                            }))
                            .child(
                                Button::new(("cap-up", ix))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip("Raise the cap")
                                    .on_click(edit(|b| b.cap_usd += CAP_STEP)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w(px(190.))
                            .gap_2()
                            .items_center()
                            .child(bar(pct, px(110.), fill, theme))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("${used:.2}")),
                            ),
                    )
                    .child(
                        segmented(
                            format!("on-limit-{ix}"),
                            ["Pause".to_string(), "Ask me".to_string()],
                            budget.as_ref().map(|b| if b.pause { 0 } else { 1 }),
                            {
                                let (this, scope, label) =
                                    (this.clone(), scope.clone(), label.clone());
                                move |pick, _, cx| {
                                    let (scope, label) = (scope.clone(), label.clone());
                                    let _ = this.update(cx, |this, cx| {
                                        let f: fn(&mut Budget) = if pick == 0 {
                                            |b| b.pause = true
                                        } else {
                                            |b| b.pause = false
                                        };
                                        this.edit_budget(scope, label, f, cx)
                                    });
                                }
                            },
                        )
                        .when(budget.is_none(), |g| g.disabled(true)),
                    )
            }))
    }

    fn limits(&self, policy: &ProjectPolicy, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let switch =
            |id: &'static str, label: &'static str, on: bool, f: fn(&mut ProjectPolicy, bool)| {
                let this = this.clone();
                Switch::new(id)
                    .checked(on)
                    .label(label)
                    .on_click(move |on: &bool, _, cx| {
                        let on = *on;
                        let _ = this.update(cx, |this, cx| this.update_policy(cx, |p| f(p, on)));
                    })
            };
        v_flex()
            .gap_2()
            .child(
                row("Workers at once", theme).child(segmented(
                    "max-parallel",
                    PARALLEL.iter().map(u8::to_string),
                    PARALLEL
                        .iter()
                        .position(|n| *n == policy.max_parallel_workers),
                    {
                        let this = this.clone();
                        move |ix, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.update_policy(cx, |p| p.max_parallel_workers = PARALLEL[ix])
                            });
                        }
                    },
                )),
            )
            .child(
                div()
                    .pt_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Cleanup"),
            )
            .child(switch(
                "archive-on-merge",
                "Archive a worktree when its PR merges",
                policy.archive_on_merge,
                |p, on| p.archive_on_merge = on,
            ))
            .child(switch(
                "delete-branch-on-merge",
                "Delete the branch after merge (merged branches only)",
                policy.delete_branch_on_merge,
                |p, on| p.delete_branch_on_merge = on,
            ))
    }

    /// Open level-up items for this project (spec §7G: the card lives in Autonomy).
    fn level_ups(&self, s: &Snapshot, project: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let ups: Vec<_> = s
            .needs
            .iter()
            .filter(|n| {
                n.kind == NeedKind::Level
                    && n.asker.project == project
                    && n.state == NeedState::Open
            })
            .cloned()
            .collect();
        v_flex().gap_2().children(ups.into_iter().map(move |n| {
            let buttons = n.options.iter().enumerate().map(|(ix, option)| {
                let (this, id) = (this.clone(), n.id.clone());
                let button = Button::new(SharedString::from(format!("level-{}-{ix}", n.id)))
                    .label(option.clone())
                    .small()
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        let _ = this.update(cx, |this, cx| {
                            let at = Store::global(cx).map_or(0, |s| s.now());
                            let answer = NeedAnswer {
                                option: Some(ix),
                                text: None,
                                by: Actor::user(),
                                at,
                            };
                            let done = if ix == 0 {
                                "Saved as a rule"
                            } else {
                                "Answered"
                            };
                            this.run(done, cx, |rt| rt.answer(&id, answer, false));
                        });
                    });
                if ix == n.recommended {
                    button.primary()
                } else {
                    button.outline()
                }
            });
            v_flex()
                .p_3()
                .gap_2()
                .rounded(px(13.))
                .border_1()
                .border_color(color(Token::Warn, theme))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(pill(NeedKind::Level.label(), Token::Warn, theme))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(orchestrator_core::text::question_title(&n.question)),
                        ),
                )
                .children(
                    n.why
                        .text
                        .clone()
                        .map(|t| div().text_xs().text_color(theme.muted_foreground).child(t)),
                )
                .child(h_flex().gap_2().children(buttons))
        }))
    }

    fn autonomy(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let level_ups = self.level_ups(s, &policy.project, theme, cx);
        let this = cx.entity().downgrade();
        let labels = STALE_MIN
            .iter()
            .map(|m| m.map_or("Off".to_string(), |m| format!("{m} min")));
        let never = rules::NEVER_AUTO_ANSWER;
        v_flex()
            .gap_2()
            .child(level_ups)
            .child(
                row("Auto-answer stale items", theme).child(segmented(
                    "auto-answer",
                    labels,
                    STALE_MIN
                        .iter()
                        .position(|m| *m == policy.auto_answer_after_min),
                    move |ix, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.update_policy(cx, |p| p.auto_answer_after_min = STALE_MIN[ix])
                        });
                    },
                )),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "When an item waits this long, its recommended option is sent for you. Never for:",
            ))
            .child(
                h_flex().flex_wrap().gap_1().children(
                    never
                        .iter()
                        .map(|k| pill(k.plural(), Token::MutedForeground, theme).opacity(0.7)),
                ),
            )
    }

    fn accounts(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // Agents this project uses, plus any already pinned.
        let mut agents: Vec<String> = s
            .coordinators
            .iter()
            .filter(|c| c.project == policy.project && !c.agent.is_empty())
            .map(|c| c.agent.clone())
            .chain(policy.accounts.iter().map(|a| a.agent.clone()))
            .collect();
        agents.sort();
        agents.dedup();
        let this = cx.entity().downgrade();
        let set_pin = |agent: String, fallback: bool| {
            let this = this.clone();
            move |account: Option<String>| {
                let (this, agent) = (this.clone(), agent.clone());
                move |cx: &mut App| {
                    let (agent, account) = (agent.clone(), account.clone());
                    let _ = this.update(cx, |this, cx| {
                        this.update_policy(cx, |p| {
                            let pin = match p.accounts.iter().position(|a| a.agent == agent) {
                                Some(ix) => &mut p.accounts[ix],
                                None => {
                                    p.accounts.push(AccountPin {
                                        agent,
                                        ..Default::default()
                                    });
                                    p.accounts.last_mut().expect("just pushed")
                                }
                            };
                            if fallback {
                                pin.fallback = account;
                            } else {
                                pin.account = account;
                            }
                        })
                    });
                }
            }
        };
        let window_action = {
            let this = this.clone();
            segmented(
                "on-window",
                WindowAction::ALL.iter().map(|a| a.label().to_string()),
                WindowAction::ALL
                    .iter()
                    .position(|a| *a == policy.on_window_limit),
                move |ix, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.update_policy(cx, |p| p.on_window_limit = WindowAction::ALL[ix])
                    });
                },
            )
        };
        v_flex()
            .gap_2()
            .when(agents.is_empty(), |el| {
                el.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No agents work in this project yet."),
                )
            })
            .children(agents.into_iter().enumerate().map(|(ix, agent)| {
                let accounts: Vec<_> = s.accounts.iter().filter(|a| a.agent == agent).collect();
                let pin = policy.accounts.iter().find(|a| a.agent == agent);
                let names: Vec<String> = accounts
                    .iter()
                    .map(|a| text::account_name(text::agent_name(&a.agent), &a.label))
                    .collect();
                let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
                let picker = |id: String, current: Option<&String>, fallback: bool| {
                    let selected = current
                        .and_then(|c| ids.iter().position(|i| i == c))
                        .map_or(Some(0), |ix| Some(ix + 1));
                    let set = set_pin(agent.clone(), fallback);
                    let ids = ids.clone();
                    segmented(
                        id,
                        std::iter::once(if fallback { "None" } else { "Default" }.to_string())
                            .chain(names.iter().cloned()),
                        selected,
                        move |ix, _, cx| {
                            let account = ix.checked_sub(1).map(|i| ids[i].clone());
                            set(account)(cx)
                        },
                    )
                };
                v_flex()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text::agent_name(&agent).to_string()),
                    )
                    .child(row("Account", theme).child(picker(
                        format!("pin-{ix}"),
                        pin.and_then(|p| p.account.as_ref()),
                        false,
                    )))
                    .child(row("Fallback", theme).child(picker(
                        format!("fallback-{ix}"),
                        pin.and_then(|p| p.fallback.as_ref()),
                        true,
                    )))
            }))
            .child(row("When a window runs out", theme).child(window_action))
    }
}

impl Render for RulesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let store = Store::global(cx).cloned();
        let Some(store) = store else {
            return div().size_full().into_any_element();
        };
        let s = store.read();
        let Some(project) = self.project_id(&s) else {
            drop(s);
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No project yet"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Onboard a project to give it rules."),
                )
                .into_any_element();
        };
        let section = self.current();
        let policy = s.policy(&project);
        let name = s
            .project(&project)
            .map_or(project.clone(), |p| p.name.clone());
        let top = h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().text_color(theme.muted_foreground).child("›"))
            .child(section.label())
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(section.storage().label()),
            );
        let controls: Option<Div> = match section {
            RuleSection::Approval => Some(self.approval(&policy, &theme, cx)),
            RuleSection::Budgets => Some(self.budgets(&s, &policy, &theme, cx)),
            RuleSection::Limits => Some(self.limits(&policy, &theme, cx)),
            RuleSection::Autonomy => Some(self.autonomy(&s, &policy, &theme, cx)),
            RuleSection::Accounts => Some(self.accounts(&s, &policy, &theme, cx)),
            RuleSection::Routing
            | RuleSection::Review
            | RuleSection::Merge
            | RuleSection::Paths => None,
        };
        // The line keeps its height when empty, so controls below don't jump after a click.
        let (text, bad) = self.message.clone().unwrap_or_default();
        let message = div()
            .h(px(16.))
            .text_xs()
            .text_color(if bad {
                color(Token::Bad, &theme)
            } else {
                theme.muted_foreground
            })
            .child(text);
        let rows = self.rule_rows(&s, &project, section, &theme, cx);
        let nav = (!self.embedded).then(|| self.nav(&s, &project, &theme, cx));
        drop(s);
        let content = v_flex()
            .id("rules-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(section_title(
                &theme,
                section.label(),
                section.description(),
            ))
            .child(self.input_row(&theme, cx))
            .child(message)
            .children(controls)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child("RULES"),
                    )
                    .child(rows),
            );
        v_flex()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(top)
            .child(h_flex().flex_1().min_h_0().children(nav).child(content))
            .into_any_element()
    }
}
