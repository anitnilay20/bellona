//! The New coordinator screen: a coordinator's name, folders and guards, for creating one
//! or changing one the user or the orchestrator made. Saves through
//! [`orchestrator_core::runtime::Runtime::save_coordinator`].

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::component::{
    Selectable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    coordinators::CoordinatorDraft,
    model::{ActorKind, Autonomy, Guards, Snapshot},
};

use super::{CommandCenter, Screen};

/// What the form holds while it's open.
pub(super) struct CoordinatorForm {
    pub project: String,
    /// The coordinator being changed; `None` for a new one.
    pub editing: Option<String>,
    name: Entity<InputState>,
    folders: Entity<TextareaState>,
    exclude: Entity<TextareaState>,
    protected: Entity<TextareaState>,
    brief: Entity<TextareaState>,
    keywords: Entity<InputState>,
    environment: Entity<InputState>,
    budget: Entity<InputState>,
    max_workers: Entity<InputState>,
    autonomy: Option<Autonomy>,
    agent: Option<String>,
    ask_before_merge: bool,
    created_by: Option<ActorKind>,
}

/// Lines (or commas) as a list, without blanks.
fn lines(text: &str) -> Vec<String> {
    text.split(['\n', ','])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

impl CoordinatorForm {
    pub fn new(draft: CoordinatorDraft, window: &mut Window, cx: &mut App) -> Self {
        let input =
            |value: String, placeholder: &'static str, window: &mut Window, cx: &mut App| {
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx).placeholder(placeholder);
                    st.set_value(value, window, cx);
                    st
                })
            };
        let area = |value: Vec<String>,
                    rows: usize,
                    placeholder: &'static str,
                    window: &mut Window,
                    cx: &mut App| {
            cx.new(|cx| {
                let mut st = TextareaState::new(window, cx)
                    .rows(rows)
                    .placeholder(placeholder);
                st.set_value(value.join("\n"), window, cx);
                st
            })
        };
        let g = &draft.guards;
        Self {
            project: draft.project.clone(),
            editing: draft.id.clone(),
            name: input(draft.title.clone(), "payments", window, cx),
            folders: area(draft.scope.clone(), 2, "services/payments/**", window, cx),
            exclude: area(
                g.exclude.clone(),
                2,
                "services/payments/fixtures/**",
                window,
                cx,
            ),
            protected: area(
                g.protected.clone(),
                2,
                "services/payments/migrations/**",
                window,
                cx,
            ),
            brief: area(
                vec![draft.brief.clone()],
                3,
                "Keep the public API stable. Add a test for every fix.",
                window,
                cx,
            ),
            keywords: input(g.keywords.join(", "), "stripe, refunds", window, cx),
            environment: input(
                g.environment.clone().unwrap_or_default(),
                "This computer",
                window,
                cx,
            ),
            budget: input(
                g.budget_usd.map(|n| n.to_string()).unwrap_or_default(),
                "No cap",
                window,
                cx,
            ),
            max_workers: input(
                g.max_workers.map(|n| n.to_string()).unwrap_or_default(),
                "Project limit",
                window,
                cx,
            ),
            autonomy: g.autonomy_cap,
            agent: draft.agent.clone().or_else(|| g.agent.clone()),
            ask_before_merge: g.ask_before_merge,
            created_by: g.created_by.or(Some(ActorKind::User)),
        }
    }

    /// The form as a draft, or what's wrong with a number in it.
    pub fn draft(&self, cx: &App) -> Result<CoordinatorDraft, String> {
        let number = |e: &Entity<InputState>, what: &str| -> Result<Option<u32>, String> {
            let t = e
                .read(cx)
                .value()
                .trim()
                .trim_start_matches('$')
                .to_string();
            if t.is_empty() {
                return Ok(None);
            }
            t.parse::<u32>()
                .map(Some)
                .map_err(|_| format!("{what} should be a whole number."))
        };
        Ok(CoordinatorDraft {
            project: self.project.clone(),
            id: self.editing.clone(),
            title: self.name.read(cx).value().trim().to_string(),
            scope: lines(&self.folders.read(cx).value()),
            agent: self.agent.clone(),
            brief: self.brief.read(cx).value().trim().to_string(),
            guards: Guards {
                exclude: lines(&self.exclude.read(cx).value()),
                protected: lines(&self.protected.read(cx).value()),
                autonomy_cap: self.autonomy,
                budget_usd: number(&self.budget, "The daily spending cap")?,
                max_workers: number(
                    &self.max_workers,
                    &format!("{} at once", crate::words::words().bots()),
                )?
                .map(|n| n.clamp(0, 32) as u8),
                ask_before_merge: self.ask_before_merge,
                keywords: lines(&self.keywords.read(cx).value()),
                agent: self.agent.clone(),
                created_by: self.created_by,
                environment: Some(self.environment.read(cx).value().trim().to_string())
                    .filter(|e| !e.is_empty()),
            },
        })
    }
}

impl CommandCenter {
    /// Opens the form for a new coordinator in `project` (the first one when empty).
    pub fn new_coordinator(&mut self, project: &str, window: &mut Window, cx: &mut Context<Self>) {
        let project = match project {
            "" => Self::store(cx)
                .and_then(|s| s.read().projects.first().map(|p| p.id.clone()))
                .unwrap_or_default(),
            p => p.to_string(),
        };
        let draft = CoordinatorDraft {
            project: project.clone(),
            ..Default::default()
        };
        self.form = Some(CoordinatorForm::new(draft, window, cx));
        self.navigate(Screen::NewCoordinator { project }, cx);
    }

    /// Opens the form on coordinator `id`, to change its folders and guards.
    pub fn edit_coordinator(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) =
            Self::store(cx).and_then(|s| s.read().coordinator(id).map(CoordinatorDraft::of))
        else {
            return;
        };
        let project = draft.project.clone();
        self.form = Some(CoordinatorForm::new(draft, window, cx));
        self.navigate(Screen::NewCoordinator { project }, cx);
    }

    fn save_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let draft = match form.draft(cx) {
            Ok(d) => d,
            Err(why) => {
                self.error = Some(why.into());
                cx.notify();
                return;
            }
        };
        let editing = draft.id.is_some();
        let title = draft.title.clone();
        let mut id = None;
        if self.run(cx, |rt| {
            id = Some(rt.save_coordinator(draft)?);
            Ok(())
        }) {
            self.form = None;
            self.back(cx);
            self.show_toast(
                if editing {
                    format!("Saved {title}")
                } else {
                    format!("Created {} {title}", crate::words::words().mate)
                },
                cx,
            );
            if let Some(id) = id {
                self.map.selected = Some(id);
            }
        }
    }

    pub(super) fn coordinator_form_view(
        &mut self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(form) = &self.form else {
            return div().into_any_element();
        };
        let editing = form.editing.is_some();
        let project_name = s
            .project(&form.project)
            .map_or(form.project.clone(), |p| p.name.clone());
        let agents: Vec<String> = {
            let mut a: Vec<String> = s.accounts.iter().map(|a| a.agent.clone()).collect();
            a.sort();
            a.dedup();
            a
        };
        let label = |text: SharedString, hint: SharedString| {
            v_flex()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(text))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                )
        };
        let field = |name: Div, input: AnyElement| v_flex().gap_1p5().child(name).child(input);
        let section = |title: &'static str| {
            div()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(title.to_uppercase())
        };

        let autonomy = form.autonomy;
        let cap_buttons = h_flex()
            .gap_1()
            .flex_wrap()
            .child(
                Button::new("cap-none")
                    .sm()
                    .label("Project's")
                    .selected(autonomy.is_none())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(f) = &mut this.form {
                            f.autonomy = None;
                        }
                        cx.notify();
                    })),
            )
            .children(Autonomy::ALL.into_iter().map(|a| {
                Button::new(SharedString::from(format!("cap-{a:?}")))
                    .sm()
                    .label(a.label())
                    .selected(autonomy == Some(a))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = &mut this.form {
                            f.autonomy = Some(a);
                        }
                        cx.notify();
                    }))
            }));
        let agent = form.agent.clone();
        let agent_buttons = h_flex()
            .gap_1()
            .flex_wrap()
            .child(
                Button::new("agent-routing")
                    .sm()
                    .label("Project's routing")
                    .selected(agent.is_none())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(f) = &mut this.form {
                            f.agent = None;
                        }
                        cx.notify();
                    })),
            )
            .children(agents.into_iter().map(|a| {
                let selected = agent.as_deref() == Some(a.as_str());
                Button::new(SharedString::from(format!("agent-{a}")))
                    .sm()
                    .label(a.clone())
                    .selected(selected)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = &mut this.form {
                            f.agent = Some(a.clone());
                        }
                        cx.notify();
                    }))
            }));
        let error = self.error.clone();

        div()
            .id("coordinator-form")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .max_w(px(640.))
                    .mx_auto()
                    .p_6()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(
                                if editing {
                                    format!("{} settings", crate::words::words().mate)
                                } else {
                                    format!("New {}", crate::words::words().mate)
                                },
                            ))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(
                                format!(
                                    "Owns one area of {project_name}: tasks there go to it, \
                                         and its workers stay inside these boundaries. Saved to \
                                         .bellona/project.json."
                                ),
                            )),
                    )
                    .child(field(
                        label("Name".into(), "Short, after the area.".into()),
                        Input::new(&form.name).field().into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Folders it owns".into(),
                            "One glob per line, relative to the project.".into(),
                        ),
                        Textarea::new(&form.folders).field().into_any_element(),
                    ))
                    .child(section("Boundaries"))
                    .child(field(
                        label(
                            "Skips".into(),
                            "Inside its folders but not its own: writing there asks you.".into(),
                        ),
                        Textarea::new(&form.exclude).field().into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Never changes".into(),
                            format!(
                                "Its {} are refused, and the merge gate flags them again.",
                                crate::words::words().bots()
                            )
                            .into(),
                        ),
                        Textarea::new(&form.protected).field().into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Approval cap".into(),
                            format!(
                                "The most its {} do without asking, whatever the project allows.",
                                crate::words::words().bots()
                            )
                            .into(),
                        ),
                        cap_buttons.into_any_element(),
                    ))
                    .child(
                        h_flex()
                            .gap_4()
                            .child(div().flex_1().child(field(
                                label(
                                    "Daily spending cap ($)".into(),
                                    "Past it, new work waits for tomorrow.".into(),
                                ),
                                Input::new(&form.budget).field().into_any_element(),
                            )))
                            .child(
                                div().flex_1().child(field(
                                    label(
                                        format!("{} at once", crate::words::words().bots()).into(),
                                        format!(
                                            "At most, for this {}.",
                                            crate::words::words().mate
                                        )
                                        .into(),
                                    ),
                                    Input::new(&form.max_workers).field().into_any_element(),
                                )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                Switch::new("ask-before-merge")
                                    .checked(form.ask_before_merge)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        if let Some(f) = &mut this.form {
                                            f.ask_before_merge = *on;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(label(
                                "Ask before merging".into(),
                                "Each of its PRs waits for you in the Inbox.".into(),
                            )),
                    )
                    .child(section("How it works"))
                    .child(field(
                        label(
                            "Agent".into(),
                            format!("Who its {} run.", crate::words::words().bots()).into(),
                        ),
                        agent_buttons.into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Brief".into(),
                            format!(
                                "Standing instructions for every {} it starts.",
                                crate::words::words().bot
                            )
                            .into(),
                        ),
                        Textarea::new(&form.brief).field().into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Keywords".into(),
                            "Words that send a task here, beyond its name and folders.".into(),
                        ),
                        Input::new(&form.keywords).field().into_any_element(),
                    ))
                    .child(field(
                        label(
                            "Runs on".into(),
                            format!(
                                "The environment its {} run on, unless a task says where.",
                                crate::words::words().bots()
                            )
                            .into(),
                        ),
                        Input::new(&form.environment).field().into_any_element(),
                    ))
                    .when_some(error, |el, e| {
                        el.child(div().text_sm().text_color(theme.danger).child(e))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("form-cancel")
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Cancel")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form = None;
                                        this.back(cx);
                                    })),
                            )
                            .child(
                                Button::new("form-save")
                                    .sm()
                                    .strong()
                                    .primary()
                                    .label(if editing {
                                        "Save".to_string()
                                    } else {
                                        format!("Create {}", crate::words::words().mate)
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.save_form(cx))),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::lines;

    #[test]
    fn globs_come_one_per_line_or_comma() {
        assert_eq!(
            lines("services/payments/**\n\n  libs/billing/**, docs/payments/**  "),
            vec![
                "services/payments/**",
                "libs/billing/**",
                "docs/payments/**"
            ]
        );
    }
}
