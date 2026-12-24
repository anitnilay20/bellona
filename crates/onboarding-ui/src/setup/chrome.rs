//! Setup's frame: the step sidebar, the top bar, the footer and the confirm dialog.

use super::*;
use bellona_components::DesignButton as _;

impl SetupView {
    // ---------------------------------------------------------------- chrome

    pub(super) fn outer_steps(&self) -> Vec<OuterStep> {
        let added = self
            .agents
            .iter()
            .filter(|a| a.verification.is_added())
            .count();
        let verified = self.verified_agents().len();
        let agents_done = verified > 0;
        let in_project = matches!(self.screen, Screen::Project(_));
        let agents_status = if added == 0 {
            "Detect the CLIs on this Mac".to_string()
        } else if added > verified {
            format!("{verified} connected · {} needs sign-in", added - verified)
        } else {
            format!("{verified} connected")
        };
        let project_status = match (&self.draft, self.screen) {
            (Some(d), Screen::Project(step)) => {
                let _ = d;
                format!("{} {} of 6", step.label(), step.index() + 1)
            }
            (Some(d), _) => format!("{} (setting up)", d.name),
            (None, _) if agents_done => "Pick a folder to scan".into(),
            _ => "A repo, scanned into Domains".into(),
        };
        let current_agents = matches!(self.screen, Screen::Agents | Screen::AgentManual)
            || (self.screen == Screen::Welcome && !agents_done);
        vec![
            OuterStep {
                label: "Agents".into(),
                status: agents_status,
                mark: if current_agents {
                    StepMark::Current
                } else if agents_done {
                    StepMark::Done
                } else {
                    StepMark::Todo
                },
            },
            OuterStep {
                label: "Project".into(),
                status: project_status,
                mark: if in_project || (self.screen == Screen::Welcome && agents_done) {
                    StepMark::Current
                } else {
                    StepMark::Todo
                },
            },
            OuterStep {
                label: "Import & tools".into(),
                status: "optional · rules, MCP servers, skills".into(),
                mark: StepMark::Todo,
            },
            OuterStep {
                label: "First task".into(),
                status: "Command Center, composer focused".into(),
                mark: StepMark::Todo,
            },
        ]
    }

    pub(super) fn sub_statuses(&self) -> Vec<String> {
        let Some(d) = self.draft.as_ref() else {
            return Vec::new();
        };
        vec![
            String::new(),
            draft::scan_label(d),
            if d.rules.is_empty() {
                String::new()
            } else {
                format!("{} rules", d.rules.len())
            },
            String::new(),
            String::new(),
            String::new(),
        ]
    }

    /// Where setup is, as one title. Top bars carry no breadcrumb slashes and
    /// no project switcher; the project shows only while it is being set up.
    pub(super) fn crumb(&self) -> String {
        match self.screen {
            Screen::Welcome => "Welcome".to_string(),
            Screen::Agents => "Set up · Agents".into(),
            Screen::AgentManual => "Set up · Agents · Add manually".into(),
            Screen::Project(_) => match self.draft.as_ref() {
                Some(d) => format!("Set up · Project · {}", d.name),
                None => "Set up · Project".into(),
            },
        }
    }

    pub(super) fn step_of_four(&self) -> Option<usize> {
        match self.screen {
            Screen::Welcome => None,
            Screen::Agents | Screen::AgentManual => Some(1),
            Screen::Project(_) => Some(2),
        }
    }

    pub(super) fn sidebar_hint(&self) -> &'static str {
        match self.screen {
            Screen::Welcome => {
                "You can quit at any point. Bellona reopens here, on the step you left."
            }
            Screen::Agents | Screen::AgentManual => {
                "An agent is any CLI, API or remote that can write code. Bellona runs them in their own worktrees; it never signs you in to a provider."
            }
            Screen::Project(ProjectStep::Folder) => {
                "A Project is one git repo. Bellona keeps its own files in .bellona/ inside it and never changes your code during setup."
            }
            Screen::Project(ProjectStep::Domains) => {
                "A Domain is one area of the code. Each gets a Coordinator that plans and dispatches Workers inside that area's files."
            }
            Screen::Project(ProjectStep::Routing) => {
                "Rules read top to bottom; the first match wins. Anything no rule matches goes to the default agent."
            }
            Screen::Project(ProjectStep::Safety) => {
                "Every Worker runs in its own git worktree. These settings decide what it may touch and how much it may spend."
            }
            Screen::Project(ProjectStep::Units) => {
                "Names and pieces are cosmetic. The three levels keep their roles whatever you call them, and the defaults are fine to launch with."
            }
            Screen::Project(ProjectStep::Review) => {
                "Launch writes .bellona/project.json and the files listed here. Nothing else in the repo changes."
            }
        }
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut stepper = StepperSidebar::new(self.outer_steps())
            .on_outer({
                let view = cx.entity().downgrade();
                move |i, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if i == 0 {
                            this.go(Screen::Agents, window, cx);
                        }
                    });
                }
            })
            .on_inner({
                let view = cx.entity().downgrade();
                move |j, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(step) = ProjectStep::ALL.get(j) {
                            this.go(Screen::Project(*step), window, cx);
                        }
                    });
                }
            });
        if let Screen::Project(step) = self.screen {
            stepper = stepper.project(step, self.sub_statuses());
        }
        div()
            .w(px(264.))
            .flex_none()
            .h_full()
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .rounded(px(R_ISLAND))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.border)
            .child(stepper)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.sidebar_hint()),
            )
    }

    pub(super) fn render_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = self.crumb();
        div()
            .h(px(40.))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .text_color(theme.foreground)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().flex_1())
            .when_some(self.step_of_four(), |el, n| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Step {n} of 4")),
                )
            })
            .child(
                Button::new("setup-quit")
                    .sm()
                    .quiet()
                    .ghost()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(if self.screen == Screen::AgentManual {
                                "Back to detected"
                            } else {
                                "Quit setup"
                            })
                            .child(kbd("esc", &theme)),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.screen == Screen::AgentManual {
                            this.on_back(&BackStep, window, cx);
                        } else {
                            cx.emit(SetupEvent::Quit);
                        }
                    })),
            )
    }

    /// The footer: Back · a note · secondary · the primary button.
    pub(crate) fn footer(
        &self,
        note: impl Into<SharedString>,
        secondary: Option<(SharedString, ViewAction)>,
        primary: (SharedString, bool),
        back: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let (label, enabled) = primary;
        div()
            .flex_none()
            .h(px(56.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(theme.border)
            .when(back, |el| {
                el.child(
                    Button::new("setup-back")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Back")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.on_back(&BackStep, window, cx)),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.into()),
            )
            .when_some(secondary, |el, (label, f)| {
                el.child(
                    Button::new("setup-secondary")
                        .sm()
                        .quiet()
                        .ghost()
                        .label(label)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))),
                )
            })
            .child(
                Button::new("setup-primary")
                    .sm()
                    .strong()
                    .primary()
                    .disabled(!enabled)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(label)
                            .child(div().text_size(px(10.)).opacity(0.7).child("⏎")),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.primary(window, cx))),
            )
    }

    pub(super) fn render_confirm(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.confirm.as_ref()?;
        match confirm {
            Confirm::ReplaceDomains => {
                let changes = self.draft.as_ref().map(|d| d.domains.len()).unwrap_or(0);
                Some(
                    crate::components::ConfirmDialog::new(
                        "confirm-rescan",
                        "Replace your edited Domains?",
                        "A new scan proposes Domains from scratch. Your renames, globs and merges are lost.",
                        "Re-scan and replace",
                    )
                    .affected(format!("{changes} Domains you edited"))
                    .on_cancel(act(cx, |this, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    }))
                    .on_confirm(act(cx, |this, window, cx| {
                        this.confirm = None;
                        this.edit_draft(cx, |d| d.domains_edited = false);
                        this.rescan(true, window, cx);
                    }))
                    .into_any_element(),
                )
            }
        }
    }
}
