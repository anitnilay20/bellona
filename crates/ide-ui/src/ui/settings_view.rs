//! Settings (⌘,), opened as a tab: the language servers — whether each is installed and
//! running, turning them on and off, the program and arguments to use, installing a
//! missing one (in the docked terminal, where the user sees the command run), and
//! restarting. Below them, the MCP server for AI agents.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::lsp_store::{LspEvent, LspStore, ServerStatus};
use crate::agent::{self, AgentStatus, Permission};
use crate::ide_core::env::ServerCheck;
use crate::ide_core::language::{self, SERVERS, ServerSpec};

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEvent {
    /// Run this (an install command) where the user can see it.
    RunCommand(String),
    /// Open this file in the editor.
    OpenFile(std::path::PathBuf),
}

struct ServerFields {
    spec: &'static ServerSpec,
    program: Entity<InputState>,
    args: Entity<InputState>,
}

/// A part of the settings, for an app that lists them in its own sidebar and shows one at
/// a time (see [`SettingsView::set_section`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    LanguageServers,
    Agents,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 2] = [Self::LanguageServers, Self::Agents];

    pub fn title(self) -> &'static str {
        match self {
            Self::LanguageServers => "Language servers",
            Self::Agents => "AI agents",
        }
    }
}

pub struct SettingsView {
    focus_handle: FocusHandle,
    fields: Vec<ServerFields>,
    /// Shows only this part when set; all of them otherwise.
    section: Option<SettingsSection>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = LspStore::global(cx);
        let config = store.read(cx).config().clone();
        let mut subscriptions = vec![cx.subscribe(&store, |_, _, event: &LspEvent, cx| {
            if matches!(event, LspEvent::Changed) {
                cx.notify();
            }
        })];
        let fields = SERVERS
            .iter()
            .map(|spec| {
                let settings = config.server(spec.id);
                let program = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(spec.command)
                        .default_value(settings.path.clone().unwrap_or_default())
                });
                let default_args = if spec.args.is_empty() {
                    "(none)".to_string()
                } else {
                    spec.args.join(" ")
                };
                let args = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(default_args)
                        .default_value(
                            settings
                                .args
                                .clone()
                                .map(|a| a.join(" "))
                                .unwrap_or_default(),
                        )
                });
                // Applied on Enter, and when the field loses focus.
                for input in [&program, &args] {
                    subscriptions.push(cx.subscribe(
                        input,
                        move |this: &mut Self, _, event: &InputEvent, cx| {
                            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                                this.apply(spec.id, cx);
                            }
                        },
                    ));
                }
                ServerFields {
                    spec,
                    program,
                    args,
                }
            })
            .collect();
        Self {
            focus_handle: cx.focus_handle(),
            fields,
            section: None,
            _subscriptions: subscriptions,
        }
    }

    /// The part on display, `None` when all of them are.
    pub fn section(&self) -> Option<SettingsSection> {
        self.section
    }

    /// Show only `section`, or every part with `None`.
    pub fn set_section(&mut self, section: Option<SettingsSection>, cx: &mut Context<Self>) {
        if self.section != section {
            self.section = section;
            cx.notify();
        }
    }

    /// Saves a server's program and arguments fields.
    fn apply(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(fields) = self.fields.iter().find(|f| f.spec.id == id) else {
            return;
        };
        let program = fields.program.read(cx).value().trim().to_string();
        let args = fields.args.read(cx).value().trim().to_string();
        let store = LspStore::global(cx);
        store.update(cx, |store, cx| {
            store.update_server(
                id,
                |s| {
                    s.path = (!program.is_empty()).then_some(program);
                    s.args = (!args.is_empty())
                        .then(|| args.split_whitespace().map(str::to_string).collect());
                },
                cx,
            )
        });
    }

    fn render_server(&self, fields: &ServerFields, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = fields.spec;
        let store = LspStore::global(cx).read(cx);
        let theme = cx.theme();
        let settings = store.config().server(spec.id);
        let check = store.check(spec.id).cloned();
        let instances = store.instances(spec.id);
        let installs = store.installs(spec.id).to_vec();
        let languages = language::languages_of(spec.id)
            .iter()
            .map(|l| l.name)
            .collect::<Vec<_>>()
            .join(", ");

        // One line on what's going on, with a colored dot.
        let (dot, status): (Hsla, String) = if !settings.enabled {
            (theme.muted_foreground, "Off".into())
        } else if let Some(failed) = instances.iter().find_map(|i| match &i.status {
            ServerStatus::Failed(m) => Some(m.clone()),
            _ => None,
        }) {
            (theme.danger, failed)
        } else if let Some(progress) = instances.iter().find_map(|i| i.progress.clone()) {
            (theme.info, progress)
        } else if instances.iter().any(|i| i.status == ServerStatus::Starting) {
            (theme.info, "Starting…".into())
        } else if !instances.is_empty() {
            let roots: Vec<String> = instances
                .iter()
                .map(|i| {
                    i.root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .collect();
            (theme.success, format!("Running for {}", roots.join(", ")))
        } else {
            match &check {
                None => (theme.muted_foreground, "Checking…".into()),
                Some(ServerCheck::Ready { version, .. }) => (
                    theme.success,
                    format!(
                        "Installed{}",
                        version
                            .as_ref()
                            .map(|v| format!(" · {v}"))
                            .unwrap_or_default()
                    ),
                ),
                Some(ServerCheck::Missing { program }) => (
                    theme.warning,
                    format!("Not installed ({program} wasn't found)"),
                ),
                Some(ServerCheck::Broken { message, .. }) => {
                    (theme.danger, format!("Doesn't run: {message}"))
                }
                Some(ServerCheck::Disabled) => (theme.muted_foreground, "Off".into()),
            }
        };
        let path = check
            .as_ref()
            .and_then(|c| c.path())
            .map(|p| p.display().to_string());
        let needs_install = settings.enabled
            && matches!(
                check,
                Some(ServerCheck::Missing { .. } | ServerCheck::Broken { .. })
            );
        let id = spec.id;
        let n = SERVERS.iter().position(|s| s.id == id).unwrap_or(0);

        v_flex()
            .gap_3()
            .p_4()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(spec.id),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(languages),
                            ),
                    )
                    .child(
                        Switch::new(("server-enabled", n))
                            .checked(settings.enabled)
                            .tooltip("Use this server")
                            .cursor_pointer()
                            .on_click(move |on: &bool, _, cx| {
                                let on = *on;
                                LspStore::global(cx).update(cx, |store, cx| {
                                    store.update_server(id, |s| s.enabled = on, cx)
                                });
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().flex_shrink_0().size(px(8.)).rounded_full().bg(dot))
                    .child(div().flex_1().min_w_0().child(status)),
            )
            .children(path.filter(|_| settings.enabled).map(|p| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .truncate()
                    .child(p)
            }))
            .when(needs_install, |el| {
                el.child(
                    v_flex()
                        .gap_2()
                        .when(installs.is_empty(), |el| {
                            el.child(div().text_sm().text_color(theme.muted_foreground).child(
                                format!("Install it from {} and check again.", spec.homepage),
                            ))
                        })
                        .children(installs.iter().enumerate().map(|(k, install)| {
                            let command = install.command.to_string();
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(6.))
                                        .bg(theme.muted)
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .truncate()
                                        .child(command.clone()),
                                )
                                .child(
                                    Button::new(("install", n * 100 + k))
                                        .sm()
                                        .map(|b| if k == 0 { b.primary() } else { b.outline() })
                                        .icon(IconName::SquareTerminal)
                                        .label("Install")
                                        .tooltip("Runs this command in the terminal below")
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(SettingsEvent::RunCommand(command.clone()))
                                        })),
                                )
                        })),
                )
            })
            .when(settings.enabled, |el| {
                el.child(
                    h_flex()
                        .gap_2()
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Program"),
                                )
                                .child(Input::new(&fields.program).field_sm().small()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Arguments"),
                                )
                                .child(Input::new(&fields.args).field_sm().small()),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new(("restart", n))
                                .sm()
                                .icon(IconName::Redo)
                                .label("Restart")
                                .disabled(instances.is_empty())
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    LspStore::global(cx)
                                        .update(cx, |store, cx| store.restart(id, cx));
                                }),
                        )
                        .child(
                            Button::new(("homepage", n))
                                .sm()
                                .quiet()
                                .ghost()
                                .icon(IconName::ExternalLink)
                                .label("Homepage")
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    bellona_components::links::open(spec.homepage, cx)
                                }),
                        ),
                )
            })
    }
}

impl SettingsView {
    fn render_agent(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let config = LspStore::global(cx).read(cx).config().agent.clone();
        let status = agent::status(cx);
        let setup = agent::claude_code_command(cx);
        let json = agent::json_config(cx);
        let (dot, line): (Hsla, String) = match &status {
            AgentStatus::Off => (theme.muted_foreground, "Off".into()),
            AgentStatus::Running { port } => {
                (theme.success, format!("Running on 127.0.0.1:{port}"))
            }
            AgentStatus::Failed(why) => (theme.danger, why.clone()),
        };
        let permission_help = match config.permission {
            Permission::ReadOnly => {
                "Agents can read and search files, ask the language servers and open files. No edits or saves."
            }
            Permission::Ask => {
                "Each edit shows its diff here and waits for you to allow it. Reading, searching and saving don't ask."
            }
            Permission::Full => {
                "Agents edit and save files without asking. Edits still land in the editor, where ⌘Z undoes them."
            }
        };
        let permission_button = |id: &'static str, label: &'static str, value: Permission| {
            Button::new(id)
                .sm()
                .quiet()
                .ghost()
                .label(label)
                .selected(config.permission == value)
                .cursor_pointer()
                .on_click(move |_, _, cx| agent::set_permission(value, cx))
        };
        let mono_box = |text: String| {
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .bg(theme.muted)
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .truncate()
                .child(text)
        };

        v_flex()
            .gap_3()
            .p_4()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("MCP server"))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(
                                "Lets agents like Claude Code read this project, ask its language servers, and edit files.",
                            )),
                    )
                    .child(
                        Switch::new("agent-enabled")
                            .checked(config.enabled)
                            .tooltip("Run the MCP server")
                            .cursor_pointer()
                            .on_click(|on: &bool, _, cx| agent::set_enabled(*on, cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().flex_shrink_0().size(px(8.)).rounded_full().bg(dot))
                    .child(div().flex_1().min_w_0().child(line)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(permission_button("agent-read-only", "Read only", Permission::ReadOnly))
                            .child(permission_button("agent-ask", "Ask before edits", Permission::Ask))
                            .child(permission_button("agent-full", "Full access", Permission::Full)),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(permission_help)),
            )
            .children(setup.map(|setup| {
                let copy = setup.clone();
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Add it to Claude Code (run this in a terminal):"))
                    .child(
                        h_flex().gap_2().items_center().child(mono_box(setup)).child(
                            Button::new("agent-copy-setup").sm().strong()
                                .primary()
                                .label("Copy")
                                .cursor_pointer()
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                        ),
                    )
            }))
            .when(config.enabled, |el| {
                el.child(
                    h_flex()
                        .gap_2()
                        .children(json.map(|json| {
                            Button::new("agent-copy-json").sm()
                                .label("Copy JSON config")
                                .tooltip("An mcpServers entry, for clients set up with JSON")
                                .cursor_pointer()
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(json.clone())))
                        }))
                        .child(
                            Button::new("agent-reset-token").sm().quiet()
                                .ghost()
                                .label("Reset token")
                                .tooltip("Agents set up with the old token stop working until set up again")
                                .cursor_pointer()
                                .on_click(|_, _, cx| {
                                    let _ = agent::reset_token(cx);
                                }),
                        ),
                )
            })
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_servers = self.section != Some(SettingsSection::Agents);
        let show_agents = self.section != Some(SettingsSection::LanguageServers);
        let agents = show_agents.then(|| self.render_agent(cx).into_any_element());
        let store = LspStore::global(cx).read(cx);
        let checking = store.is_checking();
        let config_path = store.config_path().to_path_buf();
        let config_error = store.config_error().map(str::to_string);
        let theme = cx.theme().clone();
        let cards: Vec<AnyElement> = self
            .fields
            .iter()
            .map(|f| self.render_server(f, cx).into_any_element())
            .collect();
        div().id("settings").size_full().overflow_y_scroll().track_focus(&self.focus_handle).child(
            v_flex()
                .w_full()
                .max_w(px(760.))
                .mx_auto()
                .p_6()
                .gap_4()
                .when(show_servers, |this| this.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().text_xl().font_weight(FontWeight::SEMIBOLD).child("Language servers"))
                        .child(
                            Button::new("check-again").sm()
                                .icon(IconName::Search)
                                .label(if checking { "Checking…" } else { "Check again" })
                                .disabled(checking)
                                .cursor_pointer()
                                .on_click(|_, _, cx| LspStore::global(cx).update(cx, |store, cx| store.recheck(cx))),
                        )
                        .child(
                            Button::new("edit-settings-file").sm().quiet()
                                .ghost()
                                .icon(IconName::File)
                                .label("Edit JSON")
                                .tooltip(format!("{}: initialization options and settings per server", config_path.display()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let path = config_path.clone();
                                    if !path.exists() {
                                        let store = LspStore::global(cx);
                                        let config = store.read(cx).config().clone();
                                        let _ = config.save(&path);
                                    }
                                    cx.emit(SettingsEvent::OpenFile(path));
                                })),
                        ),
                )
                .child(div().w_full().text_sm().text_color(theme.muted_foreground).child(
                    "Completion, hover, go to definition and diagnostics come from the language servers installed \
                     on this computer, found on your shell's PATH. One runs per project, started when a file needs it.",
                ))
                .children(config_error.map(|err| div().text_sm().text_color(theme.danger).child(err)))
                .children(cards))
                .when_some(agents, |this, agents| {
                    this.child(
                        div()
                            .when(show_servers, |d| d.pt_4())
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("AI agents"),
                    )
                    .child(agents)
                }),
        )
    }
}
