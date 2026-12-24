//! Settings › Projects (spec D2): switch, edit, re-scan or remove. Each Edit opens the
//! same setup step, in place. Removing deletes Bellona's data only; the repo's code,
//! commits and branches are never touched.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::{AgentSpec, ProjectStep, identity};

use crate::components::Monogram;
use crate::empty::{EmptyState, MissingAgentBanner};
use crate::host::{self, ProjectSummary, SetupEvent, SetupHost};
use crate::setup::act;
use crate::style::{R_CARD, bad, bad_bg, hex, mono, note, pill, warn, warn_bg};
use crate::{BackStep, ContinueStep, KEY_CONTEXT};

struct Removing {
    id: String,
    worktrees: bool,
}

pub struct ProjectsSettings {
    host: Rc<dyn SetupHost>,
    projects: Vec<ProjectSummary>,
    agents: Vec<AgentSpec>,
    active: Option<String>,
    selected: Option<String>,
    removing: Option<Removing>,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<SetupEvent> for ProjectsSettings {}

impl Focusable for ProjectsSettings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ProjectsSettings {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            host: host::host(cx),
            projects: Vec::new(),
            agents: Vec::new(),
            active: None,
            selected: None,
            removing: None,
            error: None,
            focus: cx.focus_handle(),
        };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.projects = self.host.projects(cx);
        self.agents = self.host.agents(cx);
        self.active = self.host.active_project(cx);
        if self
            .selected
            .as_ref()
            .is_none_or(|s| !self.projects.iter().any(|p| &p.id == s))
        {
            self.selected = self
                .active
                .clone()
                .filter(|a| self.projects.iter().any(|p| &p.id == a))
                .or_else(|| self.projects.first().map(|p| p.id.clone()));
        }
        cx.notify();
    }

    /// Shows `id` (from the sidebar's project list).
    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = Some(id.to_string());
        cx.notify();
    }

    fn agent(&self, id: &str) -> Option<&AgentSpec> {
        self.agents.iter().find(|a| a.id == id)
    }

    fn name_of(&self, id: &str) -> String {
        self.agent(id)
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.removing.take() else {
            return;
        };
        match self.host.remove_project(&r.id, r.worktrees, cx) {
            Ok(()) => {
                self.selected = None;
                self.refresh(cx);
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
        if self.removing.take().is_some() {
            cx.notify();
        }
    }

    fn edit_button(
        &self,
        id: &str,
        label: &'static str,
        step: ProjectStep,
        cx: &mut Context<Self>,
    ) -> Button {
        let pid = id.to_string();
        Button::new(SharedString::from(format!("edit-{label}")))
            .sm()
            .label(label)
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SetupEvent::EditProject {
                    id: pid.clone(),
                    step,
                })
            }))
    }

    fn section(title: impl Into<SharedString>, cx: &App) -> Div {
        let theme = cx.theme();
        div()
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
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .w(px(280.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .children(self.projects.iter().map(|p| {
                let sel = self.selected.as_deref() == Some(p.id.as_str());
                let current = self.active.as_deref() == Some(p.id.as_str());
                let dangling = p.dangling(&self.agents);
                let meta = format!(
                    "{} Domains · {}",
                    p.domains,
                    p.default_agent
                        .as_deref()
                        .map(|a| format!("{} default", self.name_of(a)))
                        .unwrap_or_else(|| "no default".into())
                );
                let id = p.id.clone();
                div()
                    .id(SharedString::from(format!("proj-{}", p.id)))
                    .p_2p5()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if sel {
                        theme.border
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .when(sel, |el| el.bg(theme.muted))
                    .pressable()
                    .on_click(cx.listener(move |this, _, _, cx| this.select(&id, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(p.name.clone()),
                            )
                            .when(current, |el| {
                                el.child(pill("current", theme.muted_foreground, theme.popover))
                            })
                            .when(!dangling.is_empty(), |el| {
                                el.child(pill("agent missing", warn(&theme), warn_bg(&theme)))
                            }),
                    )
                    .child(
                        mono(onboarding_core::path::tilde(&p.path), &theme)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate(),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(meta),
                    )
            }))
            .child(
                Button::new("add-project")
                    .sm()
                    .quiet()
                    .ghost()
                    .label("Add a project…")
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::AddProject))),
            )
    }

    fn detail(&self, p: &ProjectSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dangling = p.dangling(&self.agents);
        let fallback = p
            .default_agent
            .as_deref()
            .filter(|a| self.agent(a).is_some())
            .map(|a| self.name_of(a));
        let path = p.path.clone();
        let chips =
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(p.domain_names.iter().enumerate().map(|(i, n)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .rounded(px(6.))
                        .bg(theme.popover)
                        .text_xs()
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.))
                                .bg(hex(identity::domain_color(i as u8))),
                        )
                        .child(n.clone())
                }));
        let allowed = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(p.allowed.iter().map(|id| {
                let label = match self.agent(id) {
                    Some(a) => {
                        let mut s = a.display_name.clone();
                        if p.default_agent.as_deref() == Some(id) {
                            s.push_str(" · default");
                        }
                        if !a.verification.is_ok() {
                            s.push_str(" · needs sign-in");
                        }
                        s
                    }
                    None => format!("{id} · removed"),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .when_some(self.agent(id), |el, a| {
                        el.child(Monogram::agent(a).size(18.))
                    })
                    .child(label)
            }));
        let pid = p.id.clone();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(p.name.clone()))
                            .child(mono(onboarding_core::path::tilde(&p.path), &theme).text_xs().text_color(theme.muted_foreground)),
                    )
                    .child(
                        Button::new("open-cc").sm().strong()
                            .primary()
                            .label("Open in Command Center")
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SetupEvent::OpenCommandCenter {
                                    path: path.clone(),
                                    first_task: false,
                                })
                            })),
                    ),
            )
            .when(!dangling.is_empty(), |el| {
                let rules = p.rules.iter().filter(|(_, a)| dangling.contains(a)).count();
                let (e1, e2) = (cx.entity().downgrade(), cx.entity().downgrade());
                let id1 = p.id.clone();
                el.child(
                    MissingAgentBanner::new(
                        p.name.clone(),
                        dangling.iter().map(|d| self.name_of(d)).collect::<Vec<_>>().join(", "),
                        rules,
                        fallback.clone().unwrap_or_else(|| "none".into()),
                    )
                    .action(format!("Reassign the {rules} rules"), move |_, cx| {
                        let id = id1.clone();
                        let _ = e1.update(cx, |_, cx| cx.emit(SetupEvent::EditProject { id, step: ProjectStep::Routing }));
                    })
                    .action("Add the agent again", move |_, cx| {
                        let _ = e2.update(cx, |_, cx| cx.emit(SetupEvent::AddAgent { manual: false }));
                    }),
                )
            })
            .child(
                Self::section(format!("Domains · {}", p.domains), cx)
                    .child(chips)
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                self.edit_button(&pid, "Edit Domains", ProjectStep::Domains, cx)
                                    .tooltip("Re-scan, rename, merge or add, in the same editor as setup."),
                            ),
                    ),
            )
            .child(
                Self::section("Allowed agents & routing", cx)
                    .child(allowed)
                    .child(note(
                        if p.rules.len() == 1 { "1 routing rule".to_string() } else { format!("{} routing rules", p.rules.len()) },
                        &theme,
                    ))
                    .child(div().flex().child(
                        self.edit_button(&pid, "Edit agents & routing", ProjectStep::Routing, cx)
                            .tooltip("Opens the same step as setup, in place."),
                    )),
            )
            .child(
                Self::section("Safety & budget", cx)
                    .child(div().text_sm().child(if p.safety_line.is_empty() {
                        format!("Sandbox {}", if p.sandbox { "on" } else { "off" })
                    } else {
                        p.safety_line.clone()
                    }))
                    .child(div().flex().child(self.edit_button(&pid, "Edit safety & budget", ProjectStep::Safety, cx))),
            )
            .child(
                Self::section("Unit names & icons", cx)
                    .child(div().flex().child(self.edit_button(&pid, "Edit units & icons", ProjectStep::Units, cx))),
            )
            .child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(R_CARD))
                    .border_1()
                    .border_color(bad(&theme).opacity(0.4))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Remove from Bellona"))
                    .child(note(
                        "Deletes .bellona/ inside the repo and this project's personal settings. Your code, branches and open PRs stay exactly as they are. Worker worktrees under .bellona/worktrees/ are removed only if you tick the box.",
                        &theme,
                    ))
                    .child(
                        div().flex().child(
                            Button::new("remove-project").sm()
                                .danger()
                                .label(format!("Remove {}…", p.name))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.removing = Some(Removing {
                                        id: pid.clone(),
                                        worktrees: false,
                                    });
                                    // Esc and Enter cancel (Enter never confirms).
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }

    fn render_remove(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.removing.as_ref()?;
        let p = self.projects.iter().find(|p| p.id == r.id)?;
        let theme = cx.theme().clone();
        let root = onboarding_core::path::tilde(&p.path);
        let ticked = r.worktrees;
        let line = |tag: &str, text: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(pill(tag.to_string(), bad(&theme), bad_bg(&theme)))
                .child(text)
        };
        let affected = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(line(
                "deleted",
                format!("{root}/.bellona/project.json, brief.md, rules/"),
            ))
            .child(line(
                "deleted",
                "personal settings · budgets, accounts, overrides".into(),
            ))
            .when(p.worktrees > 0, |el| {
                el.child(
                    Checkbox::new("remove-worktrees")
                        .checked(ticked)
                        .label(format!(
                            "Also delete {} Worker worktrees under .bellona/worktrees/",
                            p.worktrees
                        ))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, v: &bool, _, cx| {
                            if let Some(r) = this.removing.as_mut() {
                                r.worktrees = *v;
                            }
                            cx.notify();
                        })),
                )
            });
        Some(
            crate::components::ConfirmDialog::new(
                "remove-project",
                format!("Remove {} from Bellona?", p.name),
                "This deletes Bellona's data for the project. It never deletes repo files, commits or branches.",
                "Remove project",
            )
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

impl Render for ProjectsSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let selected = self
            .selected
            .as_ref()
            .and_then(|s| self.projects.iter().find(|p| &p.id == s))
            .cloned();
        let body = div()
            .id("settings-projects")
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
                    .child(
                        crate::style::heading(
                            "Projects",
                            "Switch, edit, rename, re-scan or remove. Removing deletes Bellona's data only; the repo is never touched.",
                            &theme,
                        )
                        .flex_1(),
                    )
                    .child(
                        Button::new("add-project-top").sm().strong()
                            .primary()
                            .label("Add a project")
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::AddProject))),
                    ),
            )
            .map(|el| match selected {
                None => {
                    let v = cx.entity().downgrade();
                    el.child(
                        EmptyState::new(
                            "No projects yet",
                            "The Orchestrator needs a repo to work in. Adding one takes about two minutes.",
                        )
                        .primary("Add a project", move |_, cx| {
                            let _ = v.update(cx, |_, cx| cx.emit(SetupEvent::AddProject));
                        }),
                    )
                }
                Some(p) => el.child(div().flex().gap_6().items_start().child(self.list(cx)).child(self.detail(&p, cx))),
            })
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
