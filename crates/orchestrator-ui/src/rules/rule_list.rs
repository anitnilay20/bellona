//! The rules list: adding, suggesting and running rules, and approvals.

use super::*;
use bellona_components::{DesignButton as _, DesignInput as _};

impl RulesView {
    /// Runs `f` against the runtime and shows `done`, or the error.
    pub(super) fn run(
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
    pub(super) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn suggest(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn input_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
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
                            .child(Input::new(&self.input).field_sm().small()),
                    )
                    .child(
                        Button::new("rules-add")
                            .sm()
                            .strong()
                            .primary()
                            .icon(IconName::Plus)
                            .label("Add")
                            .tooltip("Add the rule (enter)")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .child(
                        Button::new("rules-suggest")
                            .sm()
                            .quiet()
                            .ghost()
                            .icon(IconName::Sparkles)
                            .label("Suggest")
                            .tooltip("Rules this project is missing")
                            .cursor_pointer()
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
                            .sm()
                            .label(idea.clone())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.input.update(cx, |input, cx| {
                                    input.set_value(idea.clone(), window, cx)
                                });
                            }))
                    }),
                ))
            })
    }

    pub(super) fn rule_rows(
        &self,
        s: &Snapshot,
        project: &str,
        section: RuleSection,
        theme: &Theme,
        window: &Window,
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
        v_flex().children(rows.into_iter().enumerate().map(|(ix, rule)| {
            let focus = self
                .row_focus
                .borrow_mut()
                .entry(rule.id.clone())
                .or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone();
            // The structured form: always on the group's first row; on the others while
            // the row is hovered or focused (fading in).
            let hovered = self.hovered.as_deref() == Some(rule.id.as_str());
            let focused = focus.contains_focused(window, cx);
            let reveal = ix > 0 && (hovered || focused);
            let show_form = ix == 0 || reveal;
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
                RuleRow::new(rule)
                    .on_toggle(toggle)
                    .show_form(show_form, reveal)
                    .into_any_element()
            };
            let hover_id = rule.id.clone();
            let row = h_flex()
                .id(SharedString::from(format!("rule-row-{}", rule.id)))
                .track_focus(&focus);
            // Keyboard focus: a 2 px accent-text ring, 2 px outside the row.
            bellona_components::focus_ring(row, px(10.), cx)
                .px(px(bellona_components::focus::OFFSET + 4.))
                .gap_2()
                .items_center()
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if *on {
                        this.hovered = Some(hover_id.clone());
                    } else if this.hovered.as_deref() == Some(hover_id.as_str()) {
                        this.hovered = None;
                    }
                    cx.notify();
                }))
                .child(div().flex_1().min_w_0().child(body))
                .child(
                    Button::new(SharedString::from(format!("rule-remove-{}", rule.id)))
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Remove the rule")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove(project.clone(), id.clone(), cx)
                        })),
                )
        }))
    }

    /// A protected path: a toggle · the glob · its policy · how often it blocked.
    pub(super) fn path_row(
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
            "owner" => Token::Info,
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
                    .cursor_pointer()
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

    pub(super) fn approval(
        &self,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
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
        let w = crate::words::words();
        let overrides: Vec<String> = [
            (w.mates(), policy.coordinator_approval),
            (w.bots(), policy.worker_approval),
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
            .child(row(w.mates(), theme).child(role(
                "approval-coordinator",
                policy.coordinator_approval,
                |p, m| p.coordinator_approval = m,
            )))
            .child(row(w.bots(), theme).child(role(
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
}
