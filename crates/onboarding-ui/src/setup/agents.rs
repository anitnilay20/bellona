//! Connect your agents: the CLIs found on this Mac, added with one click and tested with
//! the same PATH agents run with. Bellona never signs in; it says what to run.

use bellona_components::DesignButton as _;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::capabilities::capabilities;
use onboarding_core::identity;
use onboarding_core::verify::{self, VerifyEvent};
use onboarding_core::{
    AgentKind, AgentSpec, CliCfg, DetectedCli, FailReason, RunsOn, Verification, WarnReason,
    providers,
};

use super::{Msg, Screen, SetupView, act, scroll_body};
use crate::components::{AgentCard, Monogram, VerifyRow, VerifyTone};
use crate::host::SetupEvent;
use crate::style::{info, note};

impl SetupView {
    /// Scans for CLIs in the background.
    pub(crate) fn detect(&mut self, cx: &mut Context<Self>) {
        self.detecting = true;
        let detector = self.host.detector();
        self.start_job(
            move |emit, _| {
                emit(Msg::Detected(detector()));
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn on_detected(&mut self, list: Vec<DetectedCli>, cx: &mut Context<Self>) {
        self.detecting = false;
        self.detected = list;
        cx.notify();
    }

    /// The agent added for a detected CLI, if any.
    fn agent_for(&self, provider: &str) -> Option<&AgentSpec> {
        self.agents
            .iter()
            .find(|a| a.provider.as_deref() == Some(provider))
    }

    /// The spec a detected CLI becomes.
    fn spec_for(&self, d: &DetectedCli) -> AgentSpec {
        let info = providers::get(&d.provider);
        let name = info
            .map(|p| p.name.clone())
            .unwrap_or_else(|| d.provider.clone());
        let mut id = d.provider.clone();
        let mut n = 2;
        while self.agents.iter().any(|a| a.id == id) {
            id = format!("{}-{n}", d.provider);
            n += 1;
        }
        let mut spec = AgentSpec::new(id.clone(), name, AgentKind::Cli);
        spec.provider = Some(d.provider.clone());
        spec.cli = Some(CliCfg {
            binary: d.binary.to_string_lossy().to_string(),
            args: info.map(|p| p.default_args.clone()).unwrap_or_default(),
            ..Default::default()
        });
        let taken: Vec<u8> = self.agents.iter().filter_map(|a| a.color_slot).collect();
        spec.color_slot = Some(identity::color_slot(Some(&d.provider), &id, &taken));
        spec
    }

    /// Adds a detected CLI: tests it, and keeps it when the test passes or only sign-in
    /// is missing.
    pub(crate) fn add_detected(&mut self, provider: &str, cx: &mut Context<Self>) {
        let Some(d) = self
            .detected
            .iter()
            .find(|d| d.provider == provider)
            .cloned()
        else {
            return;
        };
        let spec = self
            .agent_for(provider)
            .cloned()
            .unwrap_or_else(|| self.spec_for(&d));
        self.test_agent(spec, cx);
    }

    /// Tests `spec` in the background; on a pass (or needs-sign-in) it's saved.
    pub(crate) fn test_agent(&mut self, spec: AgentSpec, cx: &mut Context<Self>) {
        let key = spec.provider.clone().unwrap_or_else(|| spec.id.clone());
        self.probing.insert(key.clone(), "Starting…".into());
        self.failed.remove(&key);
        let host = self.host.verify_host(cx);
        let tester = self.host.tester();
        let spec_bg = spec.clone();
        let agent = key.clone();
        self.pending_specs.insert(key, spec);
        self.start_job(
            move |emit, _| {
                let result = tester(&spec_bg, host.as_ref(), &mut |e| {
                    let VerifyEvent::Running(text) = e;
                    emit(Msg::Verify {
                        agent: agent.clone(),
                        running: Some(text),
                        result: None,
                    });
                });
                emit(Msg::Verify {
                    agent,
                    running: None,
                    result: Some(result),
                });
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn on_verify(
        &mut self,
        agent: String,
        running: Option<String>,
        result: Option<Verification>,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = running {
            self.probing.insert(agent, text);
            cx.notify();
            return;
        }
        self.probing.remove(&agent);
        let Some(result) = result else {
            return;
        };
        let Some(mut spec) = self.pending_specs.remove(&agent) else {
            return;
        };
        // The manual form keeps its own result until Save.
        if self.manual_testing.as_deref() == Some(agent.as_str()) {
            self.manual_testing = None;
            if let Some(form) = self.manual.clone() {
                form.update(cx, |f, cx| f.set_result(result, cx));
            }
            return;
        }
        if result.is_added() {
            spec.verification = result;
            spec.verified_at = Some(self.host.now());
            if let Err(e) = self.host.save_agent(&spec, cx) {
                self.failed.insert(
                    agent,
                    Verification::Failed {
                        reason: FailReason::Other { detail: e },
                    },
                );
            } else {
                self.agents = self.host.agents(cx);
                cx.emit(SetupEvent::AgentsChanged);
            }
        } else {
            // An agent already saved keeps its row, with the new result.
            if self.agents.iter().any(|a| a.id == spec.id) {
                spec.verification = result.clone();
                let _ = self.host.save_agent(&spec, cx);
                self.agents = self.host.agents(cx);
            }
            self.failed.insert(agent, result);
        }
        cx.notify();
    }

    fn pick_binary(&mut self, provider: String, window: &mut Window, cx: &mut Context<Self>) {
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
            let _ = this.update(cx, |this, cx| this.use_binary(&provider, path, cx));
        })
        .detach();
    }

    fn use_binary(&mut self, provider: &str, path: PathBuf, cx: &mut Context<Self>) {
        let spec = match self.agent_for(provider).cloned() {
            Some(mut s) => {
                if let Some(c) = s.cli.as_mut() {
                    c.binary = path.to_string_lossy().to_string();
                }
                s
            }
            None => {
                let d = DetectedCli {
                    provider: provider.to_string(),
                    binary: path,
                    version: None,
                    sign_in: Default::default(),
                    found: true,
                    install_url: String::new(),
                };
                self.spec_for(&d)
            }
        };
        self.test_agent(spec, cx);
    }

    fn verify_row(
        &self,
        key: &str,
        spec: &AgentSpec,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = format!("verify-{key}");
        if let Some(text) = self.probing.get(key) {
            // While the probe runs, a shimmering placeholder under its line.
            let theme = gpui_kit::component::ActiveTheme::theme(&**cx);
            let (base, band) = (theme.secondary, theme.foreground.opacity(0.08));
            return Some(
                gpui_kit::component::v_flex()
                    .gap(px(6.0))
                    .child(VerifyRow::new(
                        id.clone(),
                        VerifyTone::Probing,
                        text.clone(),
                    ))
                    .child(bellona_components::motion::shimmer(
                        SharedString::from(format!("{id}-shimmer")),
                        relative(0.6),
                        px(8.0),
                        base,
                        band,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        let v = self
            .failed
            .get(key)
            .cloned()
            .or_else(|| self.agent_for(key).map(|a| a.verification.clone()))?;
        let text = verify::describe(&v, spec);
        let k = key.to_string();
        let retest = cx.listener({
            let k = k.clone();
            move |this, _: &ClickEvent, _, cx| this.add_detected(&k, cx)
        });
        let row = match &v {
            Verification::Ok { .. } => VerifyRow::new(id, VerifyTone::Ok, text),
            Verification::Warn {
                reason: WarnReason::NotSignedIn { login_cmd, .. },
            } => {
                let cmd = login_cmd.clone();
                VerifyRow::new(id, VerifyTone::Warn, text)
                    .fix("Open Terminal", {
                        let view = cx.entity().downgrade();
                        move |_, cx| {
                            let _ = view.update(cx, |_, cx| {
                                cx.emit(SetupEvent::OpenTerminal {
                                    cwd: None,
                                    command: Some(cmd.clone()),
                                })
                            });
                        }
                    })
                    .retest({
                        let view = cx.entity().downgrade();
                        let k = k.clone();
                        move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.add_detected(&k, cx));
                        }
                    })
            }
            Verification::Failed {
                reason: FailReason::NotFound { .. },
            } => VerifyRow::new(id, VerifyTone::Fail, text)
                .fix("Pick the binary…", {
                    let view = cx.entity().downgrade();
                    let k = k.clone();
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.pick_binary(k.clone(), window, cx));
                    }
                })
                .retest({
                    let view = cx.entity().downgrade();
                    let k = k.clone();
                    move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.add_detected(&k, cx));
                    }
                }),
            Verification::Failed { .. } => VerifyRow::new(id, VerifyTone::Fail, text).retest({
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.add_detected(&k, cx));
                }
            }),
            Verification::Unverified | Verification::Probing => return None,
        };
        let _ = retest;
        Some(row.into_any_element())
    }

    pub(super) fn agents_footnote(&self) -> String {
        let added = self
            .agents
            .iter()
            .filter(|a| a.verification.is_added())
            .count();
        let verified = self.verified_agents().len();
        if verified > 0 {
            let more = if added > verified {
                format!(" · {} added but not signed in", added - verified)
            } else {
                String::new()
            };
            format!(
                "{verified} verified agent{}{more}. You can add more any time in Settings › Agents",
                if verified == 1 { "" } else { "s" }
            )
        } else {
            "Add at least one verified agent to continue, or skip and add one later in Settings › Agents".into()
        }
    }

    pub(super) fn render_agents(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let found: Vec<DetectedCli> = self.detected.iter().filter(|d| d.found).cloned().collect();
        let missing: Vec<DetectedCli> =
            self.detected.iter().filter(|d| !d.found).cloned().collect();
        let to_add: Vec<String> = found
            .iter()
            .filter(|d| {
                self.agent_for(&d.provider)
                    .is_none_or(|a| !a.verification.is_added())
            })
            .map(|d| d.provider.clone())
            .collect();
        let selected: Vec<String> = to_add
            .iter()
            .filter(|p| self.selected.contains(*p))
            .cloned()
            .collect();
        let cards: Vec<AnyElement> = found
            .iter()
            .map(|d| {
                let info = providers::get(&d.provider);
                let spec = self
                    .agent_for(&d.provider)
                    .cloned()
                    .unwrap_or_else(|| self.spec_for(d));
                let caps = capabilities(AgentKind::Cli, &RunsOn::LocalMac, info);
                let p = d.provider.clone();
                let p2 = d.provider.clone();
                let added = self.agent_for(&d.provider).map(|a| a.verification.clone());
                let card = AgentCard::new(
                    format!("agent-{}", d.provider),
                    Monogram::agent(&spec),
                    spec.display_name.clone(),
                )
                .found(
                    true,
                    d.version.clone(),
                    onboarding_core::path::tilde(&d.binary),
                )
                .sign_in(d.sign_in)
                .added(added.filter(|v| v.is_added()))
                .caps(caps)
                .selected(self.selected.contains(&d.provider))
                .on_select(act(cx, move |this, _, cx| {
                    if !this.selected.remove(&p) {
                        this.selected.insert(p.clone());
                    }
                    cx.notify();
                }))
                .on_add(act(cx, move |this, _, cx| this.add_detected(&p2, cx)));
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(card)
                    .children(self.verify_row(&d.provider, &spec, cx))
                    .into_any_element()
            })
            .collect();
        let none_found = !self.detecting && found.is_empty();
        let body = scroll_body("agents-body")
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                bellona_components::hint_label(
                                    "agents-heading",
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Connect your agents"),
                                    "Bellona scanned your PATH, Homebrew, npm global, Cargo and ~/.local/bin, using the same PATH your agents will run with.",
                                    cx,
                                ),
                            ),
                    )
                    .child(
                        Button::new("agents-rescan").sm().quiet()
                            .ghost()
                            .loading(self.detecting)
                            .label(if self.detecting { "Scanning…" } else { "Re-scan" })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.detect(cx))),
                    )
                    .child(
                        Button::new("agents-manual").sm()
                            .label("Add manually…")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.open_manual(None, window, cx))),
                    ),
            )
            .when(self.offline, |el| {
                el.child(note(
                    "You're offline. Local CLIs can still be detected and added. Sign-in checks and HTTP agents will verify once you're back online.",
                    &theme,
                ).text_color(info(&theme)))
            })
            .when(!found.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Found on this Mac · {}", found.len())),
                        )
                        .when(!selected.is_empty(), |el| {
                            let sel = selected.clone();
                            el.child(
                                Button::new("agents-add-selected").sm()
                                    .label(format!("Add selected ({})", sel.len()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        for p in &sel {
                                            this.add_detected(p, cx);
                                        }
                                        this.selected.clear();
                                    })),
                            )
                        })
                        .when(!to_add.is_empty(), |el| {
                            let all = to_add.clone();
                            el.child(
                                Button::new("agents-add-all").sm().strong()
                                    .primary()
                                    .label(format!("Add all found ({})", all.len()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        for p in &all {
                                            this.add_detected(p, cx);
                                        }
                                    })),
                            )
                        }),
                )
                .child(div().grid().grid_cols(2).gap_3().children(cards))
            })
            .when(none_found, |el| {
                el.child(
                    div()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded(px(13.))
                        .border_1()
                        .border_dashed()
                        .border_color(theme.border)
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("No coding-agent CLIs found on this Mac"))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(
                            "Bellona looked in your PATH, Homebrew, npm global, Cargo and ~/.local/bin. Install one of the CLIs below, point Bellona at a binary somewhere else, or add an agent manually (HTTP API, SSH host, protocol).",
                        ))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    Button::new("agents-none-manual").sm().strong()
                                        .primary()
                                        .label("Add manually…")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| this.open_manual(None, window, cx))),
                                )
                                .child(
                                    Button::new("agents-none-rescan").sm().quiet()
                                        .ghost()
                                        .label("Re-scan")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.detect(cx))),
                                ),
                        ),
                )
            })
            .when(!missing.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .gap_1()
                        .text_sm()
                        .child(bellona_components::hint_label(
                            "agents-missing-hint",
                            div().font_weight(FontWeight::SEMIBOLD).child(format!("Not installed · {}", missing.len())),
                            "install with the provider's own instructions, then Re-scan",
                            cx,
                        )),
                )
                .child(div().grid().grid_cols(3).gap_2().children(missing.iter().map(|d| {
                    let info = providers::get(&d.provider);
                    let name = info.map(|p| p.name.clone()).unwrap_or_else(|| d.provider.clone());
                    let mono = identity::monogram(&name, Some(&d.provider));
                    let slot = identity::color_slot(Some(&d.provider), &d.provider, &[]);
                    let bin = d.binary.to_string_lossy().to_string();
                    let url = d.install_url.clone();
                    AgentCard::new(format!("missing-{}", d.provider), Monogram::new(mono, identity::color(slot)), name)
                        .found(false, None, bin)
                        .on_docs(move |_, cx| bellona_components::links::open(&url, cx))
                })))
            })
            .child(note(
                "Capabilities are what Bellona can do with an agent today: Chat, Run workers, Scan projects, Slash commands, Sandboxed on macOS. A struck-through badge means not yet, never hidden.",
                &theme,
            ));
        let can_continue = !self.verified_agents().is_empty();
        let note_text = self.agents_footnote();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(
                note_text,
                Some((
                    "Skip for now".into(),
                    std::rc::Rc::new(
                        |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.start_project(window, cx)
                        },
                    ),
                )),
                ("Continue to Project".into(), can_continue),
                false,
                cx,
            ))
            .into_any_element()
    }

    pub(crate) fn open_manual(
        &mut self,
        editing: Option<AgentSpec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let envs = self.host.environments(cx);
        let taken: Vec<u8> = self.agents.iter().filter_map(|a| a.color_slot).collect();
        let form = cx.new(|cx| super::ManualForm::new(editing, envs, taken, window, cx));
        let sub = cx.subscribe(
            &form,
            move |this: &mut Self, _, e: &super::manual::ManualEvent, cx| {
                this.on_manual_event(e.clone(), cx);
            },
        );
        let _ = view;
        self._subs.push(sub);
        self.manual = Some(form);
        self.screen = Screen::AgentManual;
        cx.notify();
    }

    fn on_manual_event(&mut self, e: super::manual::ManualEvent, cx: &mut Context<Self>) {
        use super::manual::ManualEvent;
        match e {
            ManualEvent::Test(spec) => {
                let key = spec.provider.clone().unwrap_or_else(|| spec.id.clone());
                self.manual_testing = Some(key);
                self.test_agent(spec, cx);
            }
            ManualEvent::Save(spec) => {
                match self.host.save_agent(&spec, cx) {
                    Ok(()) => {
                        self.agents = self.host.agents(cx);
                        cx.emit(SetupEvent::AgentsChanged);
                        self.manual = None;
                        self.screen = Screen::Agents;
                    }
                    Err(e) => {
                        if let Some(form) = self.manual.clone() {
                            form.update(cx, |f, cx| f.set_error(e, cx));
                        }
                    }
                }
                cx.notify();
            }
            ManualEvent::Cancel => {
                self.manual = None;
                self.screen = Screen::Agents;
                cx.notify();
            }
            ManualEvent::OpenTerminal(cmd) => cx.emit(SetupEvent::OpenTerminal {
                cwd: None,
                command: Some(cmd),
            }),
            ManualEvent::OpenEnvironments => cx.emit(SetupEvent::OpenEnvironments),
        }
    }

    pub(super) fn render_manual(&mut self, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
        match self.manual.clone() {
            Some(form) => div().size_full().child(form).into_any_element(),
            None => div().into_any_element(),
        }
    }
}
