//! Add an agent manually: what it is (CLI, HTTP API, protocol) × where it runs (this Mac,
//! an SSH host, a cloud environment). Save needs a passing test; a combination that can't
//! be tested yet is saved as unverified.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::{Pressable, hint_label};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::capabilities::{capabilities, note, test_explainer, testable};
use onboarding_core::verify;
use onboarding_core::{
    AgentKind, AgentSpec, CliCfg, Dialect, FailReason, HttpCfg, ProtoCfg, RunsOn, SecretRef,
    SlashCommand, Transport, Verification, WarnReason, identity, providers,
};

use crate::components::{CapabilityBadges, KvEditor, Monogram, VerifyRow, VerifyTone};
use crate::host::EnvChoice;
use crate::style::{R_CARD, R_CONTROL, bad, note as note_text};

#[derive(Clone, Debug)]
pub enum ManualEvent {
    Test(AgentSpec),
    Save(AgentSpec),
    Cancel,
    OpenTerminal(String),
    OpenEnvironments,
}

/// Where it runs, as the segmented control shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Local,
    Ssh,
    Cloud,
}

pub struct ManualForm {
    kind: AgentKind,
    place: Place,
    env: Option<String>,
    envs: Vec<EnvChoice>,
    dialect: Dialect,
    secret_keychain: bool,
    name: Entity<InputState>,
    binary: Entity<InputState>,
    args: Entity<InputState>,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    secret: Entity<InputState>,
    command: Entity<InputState>,
    remote_dir: Entity<InputState>,
    template: Entity<InputState>,
    skills: Entity<InputState>,
    slash: Entity<InputState>,
    env_editor: Entity<KvEditor>,
    adv_open: bool,
    result: Verification,
    testing: bool,
    error: Option<String>,
    editing: Option<AgentSpec>,
    taken: Vec<u8>,
    /// What the form looked like when last tested: an edit after it needs a new test.
    tested: Option<AgentSpec>,
}

impl EventEmitter<ManualEvent> for ManualForm {}

fn input(
    window: &mut Window,
    cx: &mut Context<ManualForm>,
    placeholder: &str,
    value: String,
) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

impl ManualForm {
    pub fn new(
        editing: Option<AgentSpec>,
        envs: Vec<EnvChoice>,
        taken: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let e = editing.clone();
        let kind = e.as_ref().map(|s| s.kind).unwrap_or(AgentKind::Cli);
        let (place, env) = match e.as_ref().map(|s| &s.runs_on) {
            Some(RunsOn::SshHost(id)) => (Place::Ssh, Some(id.clone())),
            Some(RunsOn::CloudEnv(id)) => (Place::Cloud, Some(id.clone())),
            _ => (Place::Local, None),
        };
        let cli = e.as_ref().and_then(|s| s.cli.clone()).unwrap_or_default();
        let http = e.as_ref().and_then(|s| s.http.clone());
        let proto = e
            .as_ref()
            .and_then(|s| s.protocol.clone())
            .unwrap_or_default();
        let name = e
            .as_ref()
            .map(|s| s.display_name.clone())
            .unwrap_or_default();
        let slash = e
            .as_ref()
            .map(|s| {
                s.slash_commands
                    .iter()
                    .map(|c| {
                        if c.template.is_empty() {
                            c.name.clone()
                        } else {
                            format!("{}: {}", c.name, c.template)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let skills = e
            .as_ref()
            .map(|s| {
                s.skill_dirs
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let env_rows = cli.env.clone();
        Self {
            kind,
            place,
            env: env.or_else(|| envs.first().map(|e| e.id.clone())),
            envs,
            dialect: http.as_ref().map(|h| h.dialect).unwrap_or_default(),
            secret_keychain: matches!(
                http.as_ref().map(|h| &h.secret),
                Some(SecretRef::Keychain(_))
            ),
            name: input(window, cx, "My agent", name),
            binary: input(window, cx, "agent, or a full path", cli.binary.clone()),
            args: input(window, cx, "-p --json", cli.args.join(" ")),
            base_url: input(
                window,
                cx,
                "https://gateway.example.com/v1",
                http.as_ref()
                    .map(|h| h.base_url.clone())
                    .unwrap_or_default(),
            ),
            model: input(
                window,
                cx,
                "model id",
                http.as_ref().map(|h| h.model.clone()).unwrap_or_default(),
            ),
            secret: input(
                window,
                cx,
                "AGENT_API_KEY",
                http.as_ref()
                    .map(|h| h.secret.name().to_string())
                    .unwrap_or_default(),
            ),
            command: input(window, cx, "my-agent --stdio", proto.command.clone()),
            remote_dir: input(
                window,
                cx,
                "~/work",
                cli.remote_dir.clone().unwrap_or_default(),
            ),
            template: input(
                window,
                cx,
                "{binary} {args} {prompt}",
                cli.command_template.clone().unwrap_or_default(),
            ),
            skills: input(window, cx, ".claude/skills, ~/skills", skills),
            slash: input(window, cx, "review: Review the diff; plan", slash),
            env_editor: cx.new(|cx| KvEditor::new("manual-env", &env_rows, window, cx)),
            adv_open: false,
            result: e
                .as_ref()
                .map(|s| s.verification.clone())
                .unwrap_or_default(),
            testing: false,
            error: None,
            editing,
            taken,
            tested: None,
        }
    }

    fn runs_on(&self) -> RunsOn {
        match (self.place, self.env.clone()) {
            (Place::Ssh, Some(id)) => RunsOn::SshHost(id),
            (Place::Cloud, Some(id)) => RunsOn::CloudEnv(id),
            _ => RunsOn::LocalMac,
        }
    }

    /// The spec the form describes, or what's missing.
    fn build(&self, cx: &App) -> Result<AgentSpec, String> {
        let val = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let name = val(&self.name);
        let name = if name.is_empty() {
            "My agent".to_string()
        } else {
            name
        };
        let id = self
            .editing
            .as_ref()
            .map(|s| s.id.clone())
            .unwrap_or_else(|| slug(&name));
        let mut spec = AgentSpec::new(id.clone(), name.clone(), self.kind);
        spec.runs_on = self.runs_on();
        if matches!(self.place, Place::Ssh | Place::Cloud) && self.env.is_none() {
            return Err("Pick a host from Settings › Environments first.".into());
        }
        match self.kind {
            AgentKind::Cli => {
                let binary = val(&self.binary);
                if binary.is_empty() {
                    return Err("Enter the binary (a name on PATH or a full path).".into());
                }
                let template = val(&self.template);
                let remote_dir = val(&self.remote_dir);
                spec.provider = providers::for_binary(&binary).map(|p| p.id.clone());
                spec.cli = Some(CliCfg {
                    binary,
                    args: val(&self.args)
                        .split_whitespace()
                        .map(String::from)
                        .collect(),
                    command_template: (!template.is_empty()).then_some(template),
                    env: self.env_editor.read(cx).values(cx),
                    remote_dir: (self.place == Place::Ssh && !remote_dir.is_empty())
                        .then_some(remote_dir),
                });
            }
            AgentKind::HttpApi => {
                let base_url = val(&self.base_url);
                if base_url.is_empty() {
                    return Err("Enter the base URL.".into());
                }
                let secret_name = val(&self.secret);
                if secret_name.is_empty() {
                    return Err("Name the env var or Keychain item that holds the key.".into());
                }
                spec.http = Some(HttpCfg {
                    dialect: self.dialect,
                    base_url,
                    model: val(&self.model),
                    secret: if self.secret_keychain {
                        SecretRef::Keychain(secret_name)
                    } else {
                        SecretRef::EnvVar(secret_name)
                    },
                    headers: Vec::new(),
                });
                spec.cli = None;
            }
            AgentKind::Protocol => {
                let command = val(&self.command);
                if command.is_empty() {
                    return Err("Enter the command that starts the server.".into());
                }
                spec.protocol = Some(ProtoCfg {
                    transport: Transport::Stdio,
                    command,
                });
                spec.cli = None;
            }
        }
        spec.slash_commands = val(&self.slash)
            .split(';')
            .filter_map(|c| {
                let c = c.trim();
                let (n, t) = c.split_once(':').unwrap_or((c, ""));
                let n = n.trim().trim_start_matches('/');
                (!n.is_empty()).then(|| SlashCommand {
                    name: n.to_string(),
                    template: t.trim().to_string(),
                })
            })
            .collect();
        spec.skill_dirs = val(&self.skills)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
        spec.color_slot = self
            .editing
            .as_ref()
            .and_then(|s| s.color_slot)
            .or_else(|| {
                Some(identity::color_slot(
                    spec.provider.as_deref(),
                    &id,
                    &self.taken,
                ))
            });
        Ok(spec)
    }

    fn can_test(&self) -> bool {
        testable(self.kind, &self.runs_on())
    }

    /// The test still matches what the form says.
    fn passed(&self, cx: &App) -> bool {
        self.result.is_ok()
            && self
                .build(cx)
                .ok()
                .is_some_and(|s| self.tested.as_ref().is_some_and(|t| same_config(t, &s)))
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        match self.build(cx) {
            Ok(spec) => {
                self.error = None;
                self.testing = true;
                self.result = Verification::Probing;
                self.tested = Some(spec.clone());
                cx.emit(ManualEvent::Test(spec));
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    pub fn set_result(&mut self, v: Verification, cx: &mut Context<Self>) {
        self.testing = false;
        self.result = v;
        cx.notify();
    }

    pub fn set_error(&mut self, e: String, cx: &mut Context<Self>) {
        self.error = Some(e);
        cx.notify();
    }

    /// Enter: saves when the test passed.
    pub fn save_if_ok(&mut self, cx: &mut Context<Self>) {
        if self.passed(cx) {
            self.save(false, cx);
        }
    }

    fn save(&mut self, unverified: bool, cx: &mut Context<Self>) {
        match self.build(cx) {
            Ok(mut spec) => {
                spec.verification = if unverified {
                    Verification::Unverified
                } else {
                    self.result.clone()
                };
                cx.emit(ManualEvent::Save(spec));
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn segmented<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: &[(T, &'static str)],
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
            .children(options.iter().enumerate().map(|(i, (value, label))| {
                let on = *value == current;
                let value = *value;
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
                    .cursor_pointer()
                    .when(on, |el| {
                        el.bg(theme.popover).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!on, |el| {
                        el.text_color(theme.muted_foreground)
                            .hover(|s| s.text_color(theme.foreground))
                    })
                    .press()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        f(this, value, cx);
                        this.result = Verification::Unverified;
                        this.tested = None;
                        cx.notify();
                    }))
                    .child(*label)
            }))
    }

    /// A labelled field. The hint explains the label, so it's the label's tooltip.
    fn field(
        label: &'static str,
        hint: Option<&'static str>,
        body: impl IntoElement,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let name = div().text_color(theme.foreground).child(label);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().gap_1().text_xs().map(|el| match hint {
                Some(h) => el.child(hint_label(
                    SharedString::from(format!("manual-hint-{label}")),
                    name,
                    h.trim_start_matches("· "),
                    cx,
                )),
                None => el.child(name),
            }))
            .child(body)
    }

    /// A labelled field whose note states a trust fact, so it stays visible.
    fn field_noted(
        label: &'static str,
        note: &'static str,
        body: impl IntoElement,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_xs()
                    .child(div().text_color(theme.foreground).child(label))
                    .child(div().text_color(theme.muted_foreground).child(note)),
            )
            .child(body)
    }

    fn env_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if self.envs.is_empty() {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("No hosts yet.")
                .child(
                    Button::new("manual-env-add")
                        .sm()
                        .label("Add one in Settings › Environments")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ManualEvent::OpenEnvironments)),
                        ),
                )
                .into_any_element();
        }
        div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .children(self.envs.iter().enumerate().map(|(i, e)| {
                let on = self.env.as_deref() == Some(e.id.as_str());
                let id = e.id.clone();
                let label = match &e.ssh {
                    Some(t) => format!("{} · {}@{}:{}", e.label, t.user, t.host, t.port),
                    None => e.label.clone(),
                };
                div()
                    .id(SharedString::from(format!("manual-env-{i}")))
                    .h(px(28.))
                    .px_2p5()
                    .flex()
                    .items_center()
                    .rounded(px(R_CONTROL))
                    .border_1()
                    .border_color(if on { theme.ring } else { theme.border })
                    .text_sm()
                    .font_family(theme.mono_font_family.clone())
                    .cursor_pointer()
                    .pressable()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.env = Some(id.clone());
                        this.result = Verification::Unverified;
                        cx.notify();
                    }))
                    .child(label)
            }))
            .into_any_element()
    }

    fn result_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let spec = self.build(cx).ok()?;
        let text = verify::describe(&self.result, &spec);
        let row = match &self.result {
            Verification::Probing => {
                VerifyRow::new("manual-verify", VerifyTone::Probing, "Testing…")
            }
            Verification::Ok { .. } => VerifyRow::new("manual-verify", VerifyTone::Ok, text),
            Verification::Warn {
                reason: WarnReason::NotSignedIn { login_cmd, .. },
            } => {
                let cmd = login_cmd.clone();
                let view = cx.entity().downgrade();
                let view2 = view.clone();
                VerifyRow::new("manual-verify", VerifyTone::Warn, text)
                    .fix("Open Terminal", move |_, cx| {
                        let _ = view
                            .update(cx, |_, cx| cx.emit(ManualEvent::OpenTerminal(cmd.clone())));
                    })
                    .retest(move |_, cx| {
                        let _ = view2.update(cx, |this, cx| this.test(cx));
                    })
            }
            Verification::Failed { reason } => {
                let view = cx.entity().downgrade();
                let row = VerifyRow::new("manual-verify", VerifyTone::Fail, text);
                let row = if matches!(reason, FailReason::NotFound { .. }) {
                    let view = view.clone();
                    row.fix("Pick the binary…", move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.pick_binary(window, cx));
                    })
                } else {
                    row
                };
                row.retest(move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.test(cx));
                })
            }
            Verification::Unverified => return None,
        };
        Some(row.into_any_element())
    }

    fn pick_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this binary".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.binary.update(cx, |s, cx| {
                    s.set_value(path.to_string_lossy().to_string(), window, cx)
                });
                this.test(cx);
            });
        })
        .detach();
    }
}

/// An id from a display name (`Team gateway` → `team-gateway`).
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "agent".into() } else { out }
}

/// Two specs connect the same way (ignoring results and cosmetics).
fn same_config(a: &AgentSpec, b: &AgentSpec) -> bool {
    a.kind == b.kind
        && a.runs_on == b.runs_on
        && a.cli == b.cli
        && a.http == b.http
        && a.protocol == b.protocol
}

impl Render for ManualForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let runs_on = self.runs_on();
        let caps = capabilities(
            self.kind,
            &runs_on,
            self.build(cx)
                .ok()
                .and_then(|s| s.provider)
                .as_deref()
                .and_then(providers::get),
        );
        let can_test = self.can_test();
        let passed = self.passed(cx);
        let failed = matches!(
            self.result,
            Verification::Failed { .. } | Verification::Warn { .. }
        );
        let preview = self.build(cx).ok();
        let (mono, color) = preview
            .as_ref()
            .map(crate::components::agent_identity)
            .unwrap_or_else(|| ("MA".into(), identity::color(0)));
        let kind = self.kind;
        let place = self.place;
        let main = div()
            .id("manual-body")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px(px(32.))
            .py_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(hint_label(
                        "manual-title",
                        div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Add an agent manually"),
                        "For a binary Bellona didn't find, an HTTP API, a protocol server, or an agent that runs on another machine. Two choices shape the form: what the agent is, and where it runs.",
                        cx,
                    )),
            )
            .child(Self::field(
                "What it is",
                None,
                self.segmented(
                    "manual-kind",
                    &[
                        (AgentKind::Cli, "Command-line agent"),
                        (AgentKind::HttpApi, "HTTP API"),
                        (AgentKind::Protocol, "Protocol (MCP / ACP)"),
                    ],
                    kind,
                    |this, v, _| this.kind = v,
                    cx,
                ),
                cx,
            ))
            .child(Self::field(
                "Where it runs",
                Some("· hosts come from Settings › Environments"),
                self.segmented(
                    "manual-place",
                    &[(Place::Local, "This Mac"), (Place::Ssh, "SSH host"), (Place::Cloud, "Cloud environment")],
                    place,
                    |this, v, _| this.place = v,
                    cx,
                ),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().child(Self::field("Display name", None, Input::new(&self.name).field_sm().small(), cx)))
                    .child(Self::field(
                        "Identity",
                        Some("Monogram from the name; the colour comes from the identity palette and is never a status colour."),
                        div().flex().items_center().gap_2().child(Monogram::new(mono, color)),
                        cx,
                    )),
            )
            .when(place != Place::Local, |el| {
                el.child(Self::field(
                    if place == Place::Ssh { "SSH host" } else { "Cloud environment" },
                    Some("· Settings › Environments"),
                    self.env_picker(cx),
                    cx,
                ))
            })
            .when(kind == AgentKind::Cli, |el| {
                el.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().flex_1().child(Self::field(
                            if place == Place::Ssh { "Remote binary" } else { "Binary" },
                            None,
                            div()
                                .flex()
                                .gap_1p5()
                                .font_family(theme.mono_font_family.clone())
                                .child(div().flex_1().child(Input::new(&self.binary).field_sm().small()))
                                .when(place == Place::Local, |el| {
                                    el.child(
                                        Button::new("manual-pick").sm()
                                            .label("Pick…")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| this.pick_binary(window, cx))),
                                    )
                                }),
                            cx,
                        )))
                        .child(div().flex_1().child(Self::field(
                            "Default args",
                            None,
                            div().font_family(theme.mono_font_family.clone()).child(Input::new(&self.args).field_sm().small()),
                            cx,
                        ))),
                )
                .when(place == Place::Ssh, |el| {
                    el.child(Self::field("Remote work dir", None, Input::new(&self.remote_dir).field_sm().small(), cx))
                })
                .child(Self::field(
                    "Environment overrides",
                    None,
                    div()
                        .p_3()
                        .rounded(px(R_CARD))
                        .bg(theme.muted)
                        .border_1()
                        .border_color(theme.border)
                        .child(self.env_editor.clone()),
                    cx,
                ))
            })
            .when(kind == AgentKind::HttpApi, |el| {
                let keychain = self.secret_keychain;
                el.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(Self::field(
                            "Dialect",
                            None,
                            self.segmented(
                                "manual-dialect",
                                &[(Dialect::OpenAiCompatible, "OpenAI-compatible"), (Dialect::Anthropic, "Anthropic")],
                                self.dialect,
                                |this, v, _| this.dialect = v,
                                cx,
                            ),
                            cx,
                        ))
                        .child(div().flex_1().child(Self::field("Model", None, Input::new(&self.model).field_sm().small(), cx))),
                )
                .child(Self::field("Base URL", None, Input::new(&self.base_url).field_sm().small(), cx))
                .child(Self::field_noted(
                    "Secret",
                    "· read at run time, never stored or shown by Bellona",
                    div()
                        .flex()
                        .gap_1p5()
                        .child(div().w(px(260.)).child(self.segmented(
                            "manual-secret",
                            &[(false, "Environment variable"), (true, "macOS Keychain item")],
                            keychain,
                            |this, v, _| this.secret_keychain = v,
                            cx,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap_1()
                                .font_family(theme.mono_font_family.clone())
                                .child(div().text_sm().text_color(theme.muted_foreground).child(if keychain { "keychain:" } else { "env:" }))
                                .child(div().flex_1().child(Input::new(&self.secret).field_sm().small())),
                        ),
                    cx,
                ))
            })
            .when(kind == AgentKind::Protocol, |el| {
                el.child(Self::field(
                    "Command",
                    Some("· stdio; HTTP transports can be saved but won't verify yet"),
                    div().font_family(theme.mono_font_family.clone()).child(Input::new(&self.command).field_sm().small()),
                    cx,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("manual-adv")
                            .flex()
                            .gap_1()
                            .text_sm()
                            .cursor_pointer()
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adv_open = !this.adv_open;
                                cx.notify();
                            }))
                            .child(hint_label(
                                "manual-adv-hint",
                                div().child(if self.adv_open { "▾ Advanced" } else { "▸ Advanced" }),
                                "command template, slash commands, skill folders",
                                cx,
                            )),
                    )
                    .when(self.adv_open, |el| {
                        el.when(kind == AgentKind::Cli, |el| {
                            el.child(Self::field(
                                "Command template",
                                Some("· {binary} {args} {prompt}"),
                                div().font_family(theme.mono_font_family.clone()).child(Input::new(&self.template).field_sm().small()),
                                cx,
                            ))
                        })
                        .child(Self::field("Skill folders", Some("· comma separated"), Input::new(&self.skills).field_sm().small(), cx))
                        .child(Self::field(
                            "Chat slash commands",
                            Some("· name: template; separated by ;"),
                            Input::new(&self.slash).field_sm().small(),
                            cx,
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("manual-test").sm()
                            .loading(self.testing)
                            .disabled(!can_test || self.testing)
                            .label(if self.testing { "Testing…" } else { "Test connection" })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                    )
                    .child(note_text(
                        if !can_test {
                            "Can't be tested yet for this combination"
                        } else if matches!(self.result, Verification::Unverified) {
                            "Required before saving"
                        } else {
                            ""
                        },
                        &theme,
                    )),
            )
            .children(self.result_row(cx))
            .when_some(self.error.clone(), |el, e| el.child(div().text_sm().text_color(bad(&theme)).child(e)));
        let side = div()
            .w(px(300.))
            .flex_none()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("What this agent will be able to do"))
                    .child(CapabilityBadges::new("manual-caps", caps))
                    .child(note_text(note(kind, &runs_on), &theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("What the test does"))
                    .child(note_text(test_explainer(kind, &runs_on), &theme)),
            )
            .child(note_text(
                "Save needs a passing test. A type that can't be tested yet can still be saved as unverified; it then shows a warning badge everywhere and can't be a project default.",
                &theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Sign-in"))
                    .child(note_text(
                        "Bellona never signs you in to a provider. If a CLI needs it, Bellona tells you the command to run in Terminal and re-tests afterwards.",
                        &theme,
                    )),
            );
        let footnote = if passed {
            "Test passed. This agent will appear in Settings › Agents and can be a project default."
        } else if can_test {
            "Test the connection first; Save turns on when it passes."
        } else {
            "This combination can be saved as unverified only."
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(main).child(side))
            .child(
                div()
                    .flex_none()
                    .h(px(56.))
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(footnote),
                    )
                    .child(
                        Button::new("manual-cancel")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Cancel")
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ManualEvent::Cancel))),
                    )
                    .when(!can_test || failed, |el| {
                        el.child(
                            Button::new("manual-save-unverified")
                                .sm()
                                .label("Save as unverified")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.save(true, cx))),
                        )
                    })
                    .child(
                        Button::new("manual-save")
                            .sm()
                            .strong()
                            .primary()
                            .disabled(!passed)
                            .label("Save agent")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.save(false, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn slugs() {
        assert_eq!(slug("Team gateway"), "team-gateway");
        assert_eq!(slug("  !!"), "agent");
        assert_eq!(slug("Codex CLI (work)"), "codex-cli-work");
    }
}
