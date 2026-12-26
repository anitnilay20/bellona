//! The dock's pickers, the same as the chat box's: permission mode, agent · model and
//! effort inside the input, and where it runs under it. What's picked goes with the next
//! task ([`TaskPicks`]) to the orchestrator and on to the worker; a pick that goes past
//! a rule makes the orchestrator ask first.
//!
//! The host says which agents and models there are ([`set_agent_choices`]); environments
//! come from the snapshot.

use bellona_components::DesignButton as _;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    popover::Popover,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::model::{Autonomy, RunEnvironmentKind, Snapshot};
use orchestrator_core::runtime::TaskPicks;

use super::CommandCenter;

/// A model an agent offers, as the chat's model picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    /// What the agent calls it (`"default"` is the agent's own default).
    pub value: String,
    pub name: String,
    pub description: String,
    /// Its effort levels (`"low"`, `"medium"`, `"high"`); empty when it has none.
    pub efforts: Vec<String>,
}

/// An onboarded agent the next task can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentChoice {
    /// Its agent id (`"claude"`, `"codex"`).
    pub id: String,
    pub name: String,
    pub models: Vec<ModelChoice>,
}

/// The agents the host offers ([`set_agent_choices`]).
#[derive(Default)]
struct AgentChoices(Vec<AgentChoice>);

impl Global for AgentChoices {}

/// Tells the dock which agents (and their models) the user has onboarded.
pub fn set_agent_choices(choices: Vec<AgentChoice>, cx: &mut App) {
    cx.set_global(AgentChoices(choices));
}

fn agent_choices(cx: &App) -> Vec<AgentChoice> {
    cx.try_global::<AgentChoices>()
        .map(|c| c.0.clone())
        .unwrap_or_default()
}

/// The permission modes, as the chat box names them, with what each lets a worker do.
const MODES: [(Option<Autonomy>, &str, &str); 5] = [
    (
        None,
        "{mate}'s setting",
        "As the {mate} and project rules say",
    ),
    (
        Some(Autonomy::AskOnWrite),
        "Ask permissions",
        "Ask before edits and commands",
    ),
    (
        Some(Autonomy::ScopedAutoApprove),
        "Accept edits",
        "Edit files without asking; ask before commands",
    ),
    (
        Some(Autonomy::ReadOnlyPlan),
        "Plan",
        "Read and plan; no changes",
    ),
    (
        Some(Autonomy::FullAccess),
        "Bypass permissions",
        "Run everything without asking (careful)",
    ),
];

fn mode_label(mode: Option<Autonomy>) -> String {
    MODES
        .iter()
        .find(|(m, _, _)| *m == mode)
        .map_or("Ask permissions".into(), |(_, label, _)| named(label))
}

/// A mode's words with the project's name for a Mate.
fn named(text: &str) -> String {
    text.replace("{mate}", &crate::words::words().mate)
}

/// One row of a picker.
struct Choice {
    label: String,
    description: Option<String>,
    icon: Option<IconName>,
}

impl Choice {
    fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: None,
            icon: None,
        }
    }

    fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }

    fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// A picker: a ghost button with a caret, opening a list of choices (the picked one
/// checked). `pick` gets the chosen row's index.
#[allow(clippy::too_many_arguments)]
/// What a picker does with the row the user picked.
type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What the Attach menu offers. A link source starts the message with a short label to
/// paste the link after (the orchestrator reads the kind from the link itself); the
/// others pick files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachSource {
    /// Starts the message with this label.
    Link(&'static str, &'static str),
    /// Picks files, folders or images.
    Files(&'static str, &'static str),
}

/// The Attach menu's items, in order (handoff §3: one menu replaces the source chips).
const ATTACH_SOURCES: [AttachSource; 9] = [
    AttachSource::Link("GitHub issue / PR", "GitHub issue or PR: "),
    AttachSource::Link("Linear", "Linear issue: "),
    AttachSource::Link("Jira", "Jira ticket: "),
    AttachSource::Link("Slack thread", "Slack thread: "),
    AttachSource::Link("Sentry error", "Sentry error: "),
    AttachSource::Link("Email", "From an email: "),
    AttachSource::Files("Screenshot", "Pick a screenshot, or paste one into the box"),
    AttachSource::Files("Voice note", "Pick a recording to send with the task"),
    AttachSource::Files("File", "Files, folders or images"),
];

impl AttachSource {
    fn label(self) -> &'static str {
        match self {
            Self::Link(label, _) | Self::Files(label, _) => label,
        }
    }

    fn description(self) -> String {
        match self {
            Self::Link(..) => "Paste its link after the label".to_string(),
            Self::Files(_, detail) => detail.to_string(),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Link(..) => IconName::ExternalLink,
            Self::Files(..) => IconName::Folder,
        }
    }
}

fn picker(
    id: &'static str,
    trigger: Button,
    width: f32,
    choices: Vec<Choice>,
    selected: Option<usize>,
    pick: OnPick,
) -> Popover {
    let choices = Rc::new(choices);
    Popover::new(id)
        .p(px(6.0))
        .anchor(Anchor::BottomLeft)
        .trigger(trigger)
        .content(bellona_components::motion::menu_content(
            "menu-in",
            true,
            move |_, _, cx| {
                let t = cx.theme().clone();
                let popover = cx.entity().clone();
                v_flex()
                    .min_w(px(width))
                    .max_h(px(340.0))
                    .overflow_y_scrollbar()
                    .gap(px(2.0))
                    .children(choices.iter().enumerate().map(|(ix, c)| {
                        let checked = selected == Some(ix);
                        let popover = popover.clone();
                        let pick = pick.clone();
                        ListItem::new((id, ix))
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .selected(checked)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                pick(ix, window, cx);
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .when_some(c.icon, |row, icon| {
                                                row.child(
                                                    Icon::new(icon).size(px(13.0)).text_color(
                                                        if checked {
                                                            t.foreground
                                                        } else {
                                                            t.muted_foreground
                                                        },
                                                    ),
                                                )
                                            })
                                            .child(
                                                v_flex()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.foreground)
                                                            .child(c.label.clone()),
                                                    )
                                                    .when_some(c.description.clone(), |col, d| {
                                                        col.child(
                                                            div()
                                                                .text_size(px(12.))
                                                                .text_color(t.muted_foreground)
                                                                .child(d),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .when(checked, |row| {
                                        row.child(
                                            Icon::new(IconName::Check)
                                                .size_3()
                                                .text_color(t.foreground),
                                        )
                                    }),
                            )
                    }))
                    .into_any_element()
            },
        ))
}

/// One row of the agent picker: a name, an optional second line, checked or not.
fn picker_row(
    id: impl Into<ElementId>,
    title: String,
    detail: Option<String>,
    icon: Option<(IconName, bool)>,
    checked: bool,
    trailing: Option<AnyElement>,
    t: &gpui_kit::component::Theme,
) -> ListItem {
    ListItem::new(id)
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .selected(checked)
        .cursor_pointer()
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .flex_1()
                        .when_some(icon, |row, (icon, on)| {
                            row.child(Icon::new(icon).size(px(13.0)).text_color(if on {
                                t.primary
                            } else {
                                t.muted_foreground
                            }))
                        })
                        .child(
                            v_flex()
                                .gap(px(1.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.foreground)
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(detail.filter(|d| !d.is_empty()), |col, d| {
                                    col.child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t.muted_foreground)
                                            .truncate()
                                            .child(d),
                                    )
                                }),
                        ),
                )
                .when(checked, |row| {
                    row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                })
                .children(trailing),
        )
}

/// The dock's agent · model picker, the same as the chat's: "Coordinator's agent" and
/// each agent on the left (the picked one dotted), the models of the one in view on the
/// right (the picked one checked). Clicking a model picks it.
fn agent_picker(
    trigger: Button,
    agents: Vec<AgentChoice>,
    weak: WeakEntity<CommandCenter>,
) -> Popover {
    let agents = Rc::new(agents);
    Popover::new("dock-agent")
        .p(px(6.0))
        .anchor(Anchor::BottomLeft)
        .trigger(trigger)
        .content(bellona_components::motion::menu_content(
            "dock-agent-in",
            true,
            move |_, _, cx| {
                let t = cx.theme().clone();
                let popover = cx.entity().clone();
                let Some(this) = weak.upgrade() else {
                    return div().into_any_element();
                };
                let (picks, preview) = {
                    let c = this.read(cx);
                    (c.picks.clone(), c.agent_preview.clone())
                };
                // In view: the one the user looked at, else the picked agent, else the
                // coordinator's.
                let shown = preview
                    .or_else(|| picks.agent.clone())
                    .filter(|id| id.is_empty() || agents.iter().any(|a| &a.id == id))
                    .unwrap_or_default();
                let pick = {
                    let weak = weak.clone();
                    let popover = popover.clone();
                    Rc::new(
                        move |agent: Option<String>,
                              model: Option<String>,
                              window: &mut Window,
                              cx: &mut App| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = weak.update(cx, |this, cx| {
                                this.agent_preview = None;
                                this.set_picks(cx, |p| {
                                    p.agent = agent;
                                    p.model = model;
                                })
                            });
                        },
                    )
                };
                let look = {
                    let weak = weak.clone();
                    let popover = popover.clone();
                    Rc::new(move |id: String, cx: &mut App| {
                        let _ = weak.update(cx, |this, _| this.agent_preview = Some(id));
                        popover.update(cx, |_, cx| cx.notify());
                    })
                };

                let heading = |text: String| {
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted_foreground)
                        .child(text)
                };
                let chevron = || {
                    Some(
                        Icon::new(IconName::ChevronRight)
                            .size_3()
                            .text_color(t.muted_foreground)
                            .into_any_element(),
                    )
                };
                let dot = |on: bool| {
                    on.then(|| {
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(t.primary)
                            .into_any_element()
                    })
                };

                // Left: the coordinator's agent, then each agent.
                let mut left = v_flex()
                    .w(px(184.0))
                    .max_h(px(340.0))
                    .overflow_y_scrollbar()
                    .border_r_1()
                    .border_color(t.border)
                    .pr(px(6.0))
                    .gap(px(2.0))
                    .child(heading("Provider".into()));
                {
                    let look = look.clone();
                    let on = picks.agent.is_none();
                    left = left.child(
                        picker_row(
                            "dock-agent-default",
                            "Default".into(),
                            None,
                            Some((IconName::Bot, on)),
                            false,
                            Some(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(dot(on))
                                    .children(chevron())
                                    .into_any_element(),
                            ),
                            &t,
                        )
                        .selected(shown.is_empty())
                        .on_click(move |_, _, cx| look(String::new(), cx)),
                    );
                }
                for (ix, a) in agents.iter().enumerate() {
                    let look = look.clone();
                    let on = picks.agent.as_deref() == Some(a.id.as_str());
                    let id = a.id.clone();
                    left = left.child(
                        picker_row(
                            ("dock-agent-provider", ix),
                            a.name.clone(),
                            None,
                            Some((IconName::Bot, on)),
                            false,
                            Some(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(dot(on))
                                    .children(chevron())
                                    .into_any_element(),
                            ),
                            &t,
                        )
                        .selected(shown == a.id)
                        .on_click(move |_, _, cx| look(id.clone(), cx)),
                    );
                }

                // Right: what the one in view offers.
                let mut right = v_flex()
                    .min_w(px(236.0))
                    .max_h(px(340.0))
                    .overflow_y_scrollbar()
                    .gap(px(2.0));
                match agents.iter().find(|a| a.id == shown) {
                    None => {
                        let pick = pick.clone();
                        right = right.child(heading("Default".into())).child(
                            picker_row(
                                "dock-agent-default-use",
                                format!("Use the {}'s agent", crate::words::words().mate),
                                Some(format!(
                                    "As the {} and routing say",
                                    crate::words::words().mate
                                )),
                                None,
                                picks.agent.is_none(),
                                None,
                                &t,
                            )
                            .on_click(move |_, window, cx| pick(None, None, window, cx)),
                        );
                    }
                    Some(a) if a.models.is_empty() => {
                        let pick = pick.clone();
                        let id = a.id.clone();
                        right = right.child(heading(format!("{} · Models", a.name))).child(
                            picker_row(
                                "dock-agent-no-model",
                                format!("Use {}", a.name),
                                Some("No model selection needed".into()),
                                None,
                                picks.agent.as_deref() == Some(a.id.as_str()),
                                None,
                                &t,
                            )
                            .on_click(move |_, window, cx| {
                                pick(Some(id.clone()), None, window, cx)
                            }),
                        );
                    }
                    Some(a) => {
                        right = right.child(heading(format!("{} · Models", a.name)));
                        for (ix, m) in a.models.iter().enumerate() {
                            let pick = pick.clone();
                            let id = a.id.clone();
                            let model = (m.value != "default").then(|| m.value.clone());
                            let checked = picks.agent.as_deref() == Some(a.id.as_str())
                                && picks.model == model;
                            right = right.child(
                                picker_row(
                                    ("dock-agent-model", ix),
                                    m.name.clone(),
                                    Some(m.description.clone()),
                                    None,
                                    checked,
                                    None,
                                    &t,
                                )
                                .on_click(move |_, window, cx| {
                                    pick(Some(id.clone()), model.clone(), window, cx)
                                }),
                            );
                        }
                    }
                }
                h_flex()
                    .items_start()
                    .gap(px(6.0))
                    .child(left)
                    .child(right)
                    .into_any_element()
            },
        ))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

impl CommandCenter {
    /// The input's one Attach menu (a + button): link sources (GitHub issue / PR, Linear,
    /// Jira, Slack thread, Sentry error, Email) start the message with a label to paste
    /// the link after; Screenshot, Voice note and File pick files to send with the task.
    /// No provider logos, so every item reads the same.
    pub(super) fn attach_menu(&self, id: &'static str, cx: &mut Context<Self>) -> Popover {
        let weak = cx.entity().downgrade();
        let choices = ATTACH_SOURCES
            .iter()
            .map(|s| {
                Choice::new(s.label())
                    .description(s.description())
                    .icon(s.icon())
            })
            .collect();
        let pick: OnPick = Rc::new(move |ix, window, cx| {
            let source = ATTACH_SOURCES[ix];
            let _ = weak.update(cx, |this, cx| this.attach_source(source, window, cx));
        });
        picker(
            id,
            Button::new(SharedString::from(format!("{id}-trigger")))
                .icon_sm()
                .dim()
                .ghost()
                .icon(IconName::Plus)
                .tooltip("Attach a link, screenshot, voice note or file (or paste and drop them)")
                .cursor_pointer(),
            240.0,
            choices,
            None,
            pick,
        )
    }

    /// An Attach menu item: a link label at the start of the message, or the file picker.
    fn attach_source(&mut self, source: AttachSource, window: &mut Window, cx: &mut Context<Self>) {
        match source {
            AttachSource::Link(_, label) => {
                let text = self.dock.read(cx).value().to_string();
                let text = if text.trim().is_empty() {
                    label.to_string()
                } else if text.starts_with(label) {
                    text
                } else {
                    format!("{label}{text}")
                };
                self.dock.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
                cx.notify();
            }
            AttachSource::Files(..) => {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: true,
                    multiple: true,
                    prompt: Some("Attach".into()),
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = picked.await {
                        let _ = this.update(cx, |this, cx| {
                            for p in paths {
                                if !this.dock_files.contains(&p) {
                                    this.dock_files.push(p);
                                }
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
    }

    /// Changes the next task's picks.
    fn set_picks(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut TaskPicks)) {
        f(&mut self.picks);
        cx.notify();
    }

    /// Mode · agent · model · effort, for the input's toolbar.
    pub(super) fn composer_pickers(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let weak = cx.entity().downgrade();
        let picks = self.picks.clone();

        // Permission mode, colored like the chat's.
        let mode_color = match picks.mode {
            Some(Autonomy::ScopedAutoApprove) => theme.info,
            Some(Autonomy::ReadOnlyPlan) => theme.success,
            Some(Autonomy::FullAccess) => theme.danger,
            _ => theme.muted_foreground,
        };
        let mode = {
            let weak = weak.clone();
            picker(
                "dock-mode",
                Button::new("dock-mode-button")
                    .sm()
                    .quiet()
                    .ghost()
                    .label(mode_label(picks.mode))
                    .text_color(mode_color)
                    .dropdown_caret(true)
                    .tooltip(format!(
                        "How far the next task's {} may go without asking",
                        crate::words::words().bot
                    )),
                280.0,
                MODES
                    .iter()
                    .map(|(_, label, d)| Choice::new(named(label)).description(named(d)))
                    .collect(),
                MODES.iter().position(|(m, _, _)| *m == picks.mode),
                Rc::new(move |ix, _, cx| {
                    let _ =
                        weak.update(cx, |this, cx| this.set_picks(cx, |p| p.mode = MODES[ix].0));
                }),
            )
        };

        // Agent · model, laid out like the chat's picker: providers on the left, the one
        // in view's models on the right.
        let agents = agent_choices(cx);
        let agent_name = picks.agent.as_ref().map(|id| {
            agents
                .iter()
                .find(|a| &a.id == id)
                .map_or(id.clone(), |a| a.name.clone())
        });
        let model_name = picks
            .agent
            .as_ref()
            .zip(picks.model.as_ref())
            .and_then(|(a, m)| {
                agents
                    .iter()
                    .find(|x| &x.id == a)
                    .and_then(|x| x.models.iter().find(|y| &y.value == m))
                    .map(|y| y.name.clone())
            });
        let label = match (agent_name, model_name) {
            (Some(a), Some(m)) => format!("{a} · {m}"),
            (Some(a), None) => format!("{a} · Default"),
            _ => format!("{}'s agent", crate::words::words().mate),
        };
        let efforts: Vec<String> = picks
            .agent
            .as_ref()
            .and_then(|a| agents.iter().find(|x| &x.id == a))
            .and_then(|a| {
                let want = picks.model.clone().unwrap_or_else(|| "default".into());
                a.models.iter().find(|m| m.value == want)
            })
            .map(|m| m.efforts.clone())
            .unwrap_or_else(|| vec!["low".into(), "medium".into(), "high".into()]);
        let agent = agent_picker(
            Button::new("dock-agent-button")
                .sm()
                .quiet()
                .ghost()
                .icon(IconName::Bot)
                .label(label)
                .dropdown_caret(true)
                .tooltip(format!(
                    "The agent and model the next task's {} runs",
                    crate::words::words().bot
                )),
            agents,
            weak.clone(),
        );

        // Effort: Auto, then the model's levels.
        let levels: Vec<Option<String>> = std::iter::once(None)
            .chain(efforts.iter().cloned().map(Some))
            .collect();
        let effort = {
            let weak = weak.clone();
            let levels_pick = levels.clone();
            picker(
                "dock-effort",
                Button::new("dock-effort-button")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(IconName::Gauge)
                    .label(
                        picks
                            .effort
                            .as_deref()
                            .map_or("Auto".to_string(), capitalize),
                    )
                    .dropdown_caret(true)
                    .tooltip("Effort: how hard the model thinks"),
                200.0,
                levels
                    .iter()
                    .map(|l| {
                        Choice::new(
                            l.as_deref()
                                .map_or("Auto (model default)".to_string(), capitalize),
                        )
                    })
                    .collect(),
                levels.iter().position(|l| *l == picks.effort),
                Rc::new(move |ix, _, cx| {
                    let level = levels_pick[ix].clone();
                    let _ = weak.update(cx, |this, cx| this.set_picks(cx, |p| p.effort = level));
                }),
            )
        };

        h_flex()
            .gap(px(2.0))
            .items_center()
            .child(mode)
            .child(agent)
            .child(effort)
    }

    /// Where the next task runs, with the dock's other picks: here, or an environment from
    /// settings.
    pub(super) fn environment_picker(&self, s: &Snapshot, cx: &mut Context<Self>) -> Popover {
        let weak = cx.entity().downgrade();
        let current = self.picks.environment.clone();
        let mut rows: Vec<(Option<String>, Choice)> = vec![(
            None,
            Choice::new("This PC (Local)")
                .description("Or a machine the task names (\"on devbox\")")
                .icon(IconName::Monitor),
        )];
        for e in &s.environments {
            if e.kind == RunEnvironmentKind::Local {
                continue;
            }
            let (icon, kind) = match e.kind {
                RunEnvironmentKind::Ssh => (IconName::Server, "SSH"),
                _ => (IconName::Cloud, "Cloud (not yet)"),
            };
            rows.push((
                Some(e.id.clone()),
                Choice::new(e.name.clone()).description(kind).icon(icon),
            ));
        }
        let selected = rows.iter().position(|(id, _)| *id == current);
        let (label, icon) = current
            .as_ref()
            .and_then(|id| s.environments.iter().find(|e| &e.id == id))
            .map(|e| {
                let icon = if e.kind == RunEnvironmentKind::Ssh {
                    IconName::Server
                } else {
                    IconName::Cloud
                };
                (
                    format!(
                        "{} ({})",
                        e.name,
                        if e.kind == RunEnvironmentKind::Ssh {
                            "SSH"
                        } else {
                            "Cloud"
                        }
                    ),
                    icon,
                )
            })
            .unwrap_or_else(|| ("This PC (Local)".to_string(), IconName::Monitor));
        let ids: Vec<Option<String>> = rows.iter().map(|(id, _)| id.clone()).collect();
        picker(
            "dock-environment",
            Button::new("dock-environment-button")
                .sm()
                .quiet()
                .ghost()
                .icon(icon)
                .label(label)
                .dropdown_caret(true)
                .tooltip(format!(
                    "Where the next task's {} runs",
                    crate::words::words().bot
                )),
            240.0,
            rows.into_iter().map(|(_, c)| c).collect(),
            selected,
            Rc::new(move |ix, _, cx| {
                let id = ids[ix].clone();
                let _ = weak.update(cx, |this, cx| this.set_picks(cx, |p| p.environment = id));
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Autonomy, capitalize, mode_label};

    #[test]
    fn modes_read_like_the_chat_box() {
        assert_eq!(mode_label(Some(Autonomy::AskOnWrite)), "Ask permissions");
        assert_eq!(mode_label(Some(Autonomy::FullAccess)), "Bypass permissions");
        assert_eq!(mode_label(None), "Mate's setting");
        assert_eq!(capitalize("medium"), "Medium");
    }
}
