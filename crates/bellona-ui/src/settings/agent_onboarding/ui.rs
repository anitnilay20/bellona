use std::rc::Rc;

use bellona_core::settings::{
    AgentConnection, AgentConnectionType, ApiDialect, DetectedCli, RpcTransport,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use super::{AgentOnboarding, TestBannerState};
use crate::components::{IconButton, SquircleCard, radius};

impl Render for AgentOnboarding {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().clone();
        let has_agents = !self.onboarded_agents.is_empty();
        let on_continue = self.on_continue.clone();

        v_flex()
            .size_full()
            .gap(px(20.0))
            .child(OnboardingHeader {
                project_unlocked: has_agents,
                on_continue: on_continue.clone(),
            })
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(px(16.0))
                    .child(self.render_left_column(&entity, cx))
                    .child(OnboardedAgentsCard {
                        agents: self.onboarded_agents.clone(),
                        editing: self.editing,
                        entity,
                        on_continue,
                    }),
            )
    }
}

impl AgentOnboarding {
    fn render_left_column(
        &self,
        entity: &Entity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let entity_rescan = entity.clone();
        let entity_pick = entity.clone();
        let entity_tab = entity.clone();
        let entity_test = entity.clone();
        let entity_save = entity.clone();
        let entity_cancel = entity.clone();
        let editing = self.editing.and_then(|id| {
            self.onboarded_agents
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.name.clone())
        });

        v_flex()
            .id("agent-onboarding-form")
            .flex_1()
            .min_w(px(420.0))
            .h_full()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(16.0))
            .child(DetectedClisCard {
                clis: self.detected_clis.clone(),
                onboarded_binaries: self
                    .onboarded_agents
                    .iter()
                    .filter_map(|a| match &a.agent_type {
                        AgentConnectionType::LocalCli { binary, .. } => Some(binary.clone()),
                        _ => None,
                    })
                    .collect(),
                on_rescan: Rc::new(move |_, cx| {
                    entity_rescan.update(cx, |this, cx| this.rescan_clis(cx));
                }),
                on_select: Rc::new(move |idx, window, cx| {
                    entity_pick.update(cx, |this, cx| this.select_detected_cli(idx, window, cx));
                }),
            })
            .child(
                SquircleCard::new().padding(px(18.0)).child(
                    v_flex()
                        .w_full()
                        .gap(px(14.0))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(cx.theme().foreground)
                                        .child(match &editing {
                                            Some(name) => format!("Editing \"{name}\""),
                                            None => "Agent Connection".to_string(),
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(self.active_type.label()),
                                ),
                        )
                        .child(ConnectionTypeTabs {
                            active: self.active_type.clone(),
                            on_select: Rc::new(move |conn_type, _, cx| {
                                entity_tab.update(cx, |this, cx| {
                                    this.set_connection_type(conn_type, cx);
                                });
                            }),
                        })
                        .child(labeled_input(
                            "Display Name",
                            &self.name_input,
                            cx.theme().muted_foreground,
                        ))
                        .child(self.render_variant_fields(entity, cx))
                        .child(self.render_command_fields(cx))
                        .when_some(self.test_status.clone(), |col, status| {
                            col.child(TestResultBanner { status })
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .pt(px(10.0))
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .child(
                                    Button::new("agent-test-conn")
                                        .outline()
                                        .with_size(Size::Medium)
                                        .rounded(ButtonRounded::Size(radius::CONTROL))
                                        .cursor_pointer()
                                        .label("Test Connection")
                                        .on_click(move |_, _, cx| {
                                            entity_test.update(cx, |this, cx| {
                                                this.test_connection(cx);
                                            });
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(8.0))
                                        .when(editing.is_some(), |row| {
                                            row.child(
                                                Button::new("agent-cancel-edit")
                                                    .ghost()
                                                    .with_size(Size::Medium)
                                                    .rounded(ButtonRounded::Size(radius::CONTROL))
                                                    .cursor_pointer()
                                                    .label("Cancel")
                                                    .on_click(move |_, _, cx| {
                                                        entity_cancel.update(cx, |this, cx| {
                                                            this.cancel_edit(cx);
                                                        });
                                                    }),
                                            )
                                        })
                                        .child(
                                            Button::new("agent-save-conn")
                                                .primary()
                                                .with_size(Size::Medium)
                                                .rounded(ButtonRounded::Size(radius::CONTROL))
                                                .cursor_pointer()
                                                .label(if editing.is_some() {
                                                    "Save Changes"
                                                } else {
                                                    "Save Agent"
                                                })
                                                .on_click(move |_, window, cx| {
                                                    entity_save.update(cx, |this, cx| {
                                                        this.save_agent(window, cx);
                                                    });
                                                }),
                                        ),
                                ),
                        ),
                ),
            )
    }

    /// The chat's slash commands for the agent, on top of its own: any connection type.
    fn render_command_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let label_color = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(label_color)
                            .child("Chat Slash Commands"),
                    )
                    .child(Textarea::new(&self.commands_input)),
            )
            .child(labeled_input(
                "Skill Folders",
                &self.skill_dirs_input,
                label_color,
            ))
            .into_any_element()
    }

    fn render_variant_fields(&self, entity: &Entity<Self>, cx: &mut Context<Self>) -> AnyElement {
        let label_color = cx.theme().muted_foreground;
        match &self.active_type {
            AgentConnectionType::LocalCli { .. } => v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(div().flex_1().child(labeled_input(
                            "Binary",
                            &self.binary_input,
                            label_color,
                        )))
                        .child(div().flex_1().child(labeled_input(
                            "Default Args",
                            &self.args_input,
                            label_color,
                        ))),
                )
                .child(labeled_input(
                    "Environment Overrides",
                    &self.env_input,
                    label_color,
                ))
                .child(labeled_input(
                    "CLI Command Template (optional)",
                    &self.command_template_input,
                    label_color,
                ))
                .into_any_element(),

            AgentConnectionType::HttpApi { .. } => {
                let entity_dialect = entity.clone();
                let labels: Vec<&'static str> = ApiDialect::ALL.iter().map(|d| d.label()).collect();
                let selected_idx = ApiDialect::ALL
                    .iter()
                    .position(|d| *d == self.dialect)
                    .unwrap_or(0);
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(chip_group(
                        "dialect",
                        "API Dialect",
                        &labels,
                        selected_idx,
                        label_color,
                        Rc::new(move |idx, _, cx| {
                            entity_dialect.update(cx, |this, cx| {
                                this.dialect = ApiDialect::ALL[idx];
                                this.test_status = None;
                                cx.notify();
                            });
                        }),
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(10.0))
                            .child(div().flex_1().child(labeled_input(
                                "Base URL",
                                &self.base_url_input,
                                label_color,
                            )))
                            .child(div().flex_1().child(labeled_input(
                                "Model",
                                &self.model_input,
                                label_color,
                            ))),
                    )
                    .child(labeled_input(
                        "Secret Key Ref (env:VAR or keychain:name)",
                        &self.secret_ref_input,
                        label_color,
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(10.0))
                            .child(div().flex_1().child(labeled_input(
                                "Custom Headers (k=v, ...)",
                                &self.custom_headers_input,
                                label_color,
                            )))
                            .child(div().flex_1().child(labeled_input(
                                "Model Aliases (alias=model, ...)",
                                &self.model_aliases_input,
                                label_color,
                            ))),
                    )
                    .into_any_element()
            }

            AgentConnectionType::SshRemote { .. } => v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(div().flex_1().child(labeled_input(
                            "Host",
                            &self.host_input,
                            label_color,
                        )))
                        .child(div().flex_1().child(labeled_input(
                            "User",
                            &self.user_input,
                            label_color,
                        )))
                        .child(div().w(px(96.0)).child(labeled_input(
                            "Port",
                            &self.port_input,
                            label_color,
                        ))),
                )
                .child(labeled_input(
                    "Remote Binary",
                    &self.remote_binary_input,
                    label_color,
                ))
                .into_any_element(),

            AgentConnectionType::CloudAgent { .. } => v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(div().flex_1().child(labeled_input(
                            "Provider",
                            &self.provider_input,
                            label_color,
                        )))
                        .child(div().flex_1().child(labeled_input(
                            "Organization",
                            &self.org_input,
                            label_color,
                        )))
                        .child(div().flex_1().child(labeled_input(
                            "Access Mode",
                            &self.access_mode_input,
                            label_color,
                        ))),
                )
                .into_any_element(),

            AgentConnectionType::Protocol { .. } => {
                let entity_transport = entity.clone();
                let labels: Vec<&'static str> =
                    RpcTransport::ALL.iter().map(|t| t.label()).collect();
                let selected_idx = RpcTransport::ALL
                    .iter()
                    .position(|t| *t == self.transport)
                    .unwrap_or(0);
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(chip_group(
                        "transport",
                        "RPC Transport",
                        &labels,
                        selected_idx,
                        label_color,
                        Rc::new(move |idx, _, cx| {
                            entity_transport.update(cx, |this, cx| {
                                this.transport = RpcTransport::ALL[idx];
                                this.test_status = None;
                                cx.notify();
                            });
                        }),
                    ))
                    .child(labeled_input(
                        "Endpoint / Command",
                        &self.endpoint_input,
                        label_color,
                    ))
                    .into_any_element()
            }
        }
    }
}

type ActionCallback = Rc<dyn Fn(&mut Window, &mut App)>;
type IndexCallback = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type UuidCallback = Rc<dyn Fn(Uuid, &mut Window, &mut App)>;
type ConnTypeCallback = Rc<dyn Fn(AgentConnectionType, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct OnboardingHeader {
    project_unlocked: bool,
    on_continue: Option<ActionCallback>,
}

impl RenderOnce for OnboardingHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let _on_continue = self.on_continue;
        let unlocked = self.project_unlocked;
        let (eyebrow, title, subtitle) = if unlocked {
            (
                "Settings · Agent Onboarding",
                "Manage AI agents",
                "Connect, verify, or remove CLI agents available to Bellona.",
            )
        } else {
            (
                "First-Time Setup · Step 1 of 2",
                "Connect your first AI agent",
                "Bellona needs at least one agent before onboarding a project.",
            )
        };

        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .pb(px(14.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted_foreground)
                            .child(eyebrow),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.foreground)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted_foreground)
                            .child(subtitle),
                    ),
            )
    }
}

#[derive(IntoElement)]
struct DetectedClisCard {
    clis: Vec<DetectedCli>,
    onboarded_binaries: Vec<String>,
    on_rescan: ActionCallback,
    on_select: IndexCallback,
}

impl RenderOnce for DetectedClisCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let on_rescan = self.on_rescan;
        let onboarded_binaries = self.onboarded_binaries;

        SquircleCard::new().padding(px(16.0)).child(
            v_flex()
                .w_full()
                .gap(px(12.0))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.foreground)
                                        .child("Detected on this machine"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.muted_foreground)
                                        .child("Click a detected CLI to prefill the form."),
                                ),
                        )
                        .child(
                            Button::new("rescan-clis-btn")
                                .outline()
                                .with_size(Size::Small)
                                .rounded(ButtonRounded::Size(radius::PILL))
                                .cursor_pointer()
                                .label("Re-scan")
                                .on_click(move |_, window, cx| on_rescan(window, cx)),
                        ),
                )
                .child(div().w_full().grid().grid_cols(2).gap(px(8.0)).children(
                    self.clis.into_iter().enumerate().map(|(idx, cli)| {
                        let on_select = self.on_select.clone();
                        let found = cli.path.is_some();
                        let added = onboarded_binaries
                            .iter()
                            .any(|b| b == cli.binary || b == super::preset_binary(&cli));
                        h_flex()
                            .id(("detected-cli", idx))
                            .w_full()
                            .justify_between()
                            .items_center()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(radius::CONTROL)
                            .bg(t.background)
                            .border_1()
                            .border_color(if added {
                                t.success_foreground
                            } else {
                                t.border
                            })
                            .when(!added, |el| {
                                el.cursor_pointer().hover(|s| s.border_color(t.primary))
                            })
                            .when(!found && !added, |el| el.opacity(0.6))
                            .when(!added, |el| {
                                el.on_click(move |_, window, cx| on_select(idx, window, cx))
                            })
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.foreground)
                                                    .child(cli.name),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(if found {
                                                        t.success_foreground
                                                    } else {
                                                        t.muted_foreground
                                                    })
                                                    .child(if found {
                                                        "found"
                                                    } else {
                                                        "not found"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.muted_foreground)
                                            .child(format!("{} {}", cli.binary, cli.default_args)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(radius::BADGE)
                                    .border_1()
                                    .border_color(if added {
                                        t.success_foreground
                                    } else {
                                        t.border
                                    })
                                    .text_color(if added {
                                        t.success_foreground
                                    } else {
                                        t.foreground
                                    })
                                    .child(if added {
                                        "Added"
                                    } else if found {
                                        "Use"
                                    } else {
                                        "Manual"
                                    }),
                            )
                    }),
                )),
        )
    }
}

#[derive(IntoElement)]
struct ConnectionTypeTabs {
    active: AgentConnectionType,
    on_select: ConnTypeCallback,
}

impl RenderOnce for ConnectionTypeTabs {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        h_flex().w_full().gap(px(6.0)).flex_wrap().children(
            AgentConnectionType::default_variants()
                .into_iter()
                .enumerate()
                .map(|(idx, variant)| {
                    let on_select = self.on_select.clone();
                    let is_active = variant.same_variant(&self.active);
                    let label = variant.label();
                    let btn = Button::new(("conn-kind", idx))
                        .with_size(Size::Small)
                        .rounded(ButtonRounded::Size(radius::PILL))
                        .cursor_pointer()
                        .label(label)
                        .on_click(move |_, window, cx| on_select(variant.clone(), window, cx));
                    if is_active {
                        btn.primary()
                    } else {
                        btn.outline()
                    }
                }),
        )
    }
}

#[derive(IntoElement)]
struct TestResultBanner {
    status: TestBannerState,
}

impl RenderOnce for TestResultBanner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (bg, border, fg) = if self.status.ok {
            (t.success, t.success_foreground, t.success_foreground)
        } else {
            (t.danger, t.danger_foreground, t.danger_foreground)
        };

        v_flex()
            .w_full()
            .gap(px(2.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(radius::CONTROL)
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(self.status.title),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.foreground)
                    .child(self.status.detail),
            )
    }
}

#[derive(IntoElement)]
struct OnboardedAgentsCard {
    agents: Vec<AgentConnection>,
    editing: Option<Uuid>,
    entity: Entity<AgentOnboarding>,
    on_continue: Option<ActionCallback>,
}

impl RenderOnce for OnboardedAgentsCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let count = self.agents.len();
        let has_agents = count > 0;
        let on_continue = self.on_continue;

        div().w(px(320.0)).flex_shrink_0().child(
            SquircleCard::new().padding(px(16.0)).child(
                v_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.foreground)
                                    .child("Onboarded Agents"),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(radius::PILL)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child(count.to_string()),
                            ),
                    )
                    .when(!has_agents, |col| {
                        col.child(
                            v_flex()
                                .w_full()
                                .items_center()
                                .gap(px(4.0))
                                .p(px(16.0))
                                .rounded(radius::CONTROL)
                                .border_1()
                                .border_color(t.border)
                                .bg(t.background)
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.foreground)
                                        .child("No agents onboarded yet"),
                                )
                                .child(div().text_xs().text_color(t.muted_foreground).child(
                                    "Save at least one agent to unlock Project Onboarding.",
                                )),
                        )
                    })
                    .when(has_agents, |col| {
                        col.child(v_flex().w_full().gap(px(8.0)).children(
                            self.agents.into_iter().map(|agent| {
                                let entity = self.entity.clone();
                                let entity_edit = self.entity.clone();
                                AgentSummaryRow {
                                    id: agent.id,
                                    name: agent.name,
                                    kind: agent.agent_type.label(),
                                    editing: self.editing == Some(agent.id),
                                    on_edit: Rc::new(move |id, window, cx| {
                                        entity_edit.update(cx, |this, cx| {
                                            this.edit_agent(id, window, cx);
                                        });
                                    }),
                                    on_remove: Rc::new(move |id, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.remove_agent(id, window, cx);
                                        });
                                    }),
                                }
                            }),
                        ))
                    })
                    .child(
                        Button::new("continue-project-onboarding")
                            .primary()
                            .with_size(Size::Medium)
                            .rounded(ButtonRounded::Size(radius::CONTROL))
                            .disabled(!has_agents)
                            .when(has_agents, |b| b.cursor_pointer())
                            .label("Continue to Project Onboarding ->")
                            .on_click(move |_, window, cx| {
                                if has_agents && let Some(cb) = &on_continue {
                                    cb(window, cx);
                                }
                            }),
                    ),
            ),
        )
    }
}

#[derive(IntoElement)]
struct AgentSummaryRow {
    id: Uuid,
    name: String,
    kind: &'static str,
    /// The form is editing this agent.
    editing: bool,
    on_edit: UuidCallback,
    on_remove: UuidCallback,
}

impl RenderOnce for AgentSummaryRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let id = self.id;
        let on_remove = self.on_remove;
        let on_edit = self.on_edit;

        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(radius::CONTROL)
            .bg(t.background)
            .border_1()
            .border_color(if self.editing { t.ring } else { t.border })
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.foreground)
                            .child(self.name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted_foreground)
                            .child(self.kind),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .child(
                        IconButton::new(
                            ("edit-agent", id.as_u128() as usize),
                            Icon::new(IconName::Pencil),
                            "Edit agent",
                        )
                        .on_click(move |_, window, cx| on_edit(id, window, cx)),
                    )
                    .child(
                        IconButton::new(
                            ("remove-agent", id.as_u128() as usize),
                            Icon::new(IconName::Close),
                            "Remove agent",
                        )
                        .on_click(move |_, window, cx| on_remove(id, window, cx)),
                    ),
            )
    }
}

fn labeled_input(
    label: &'static str,
    state: &Entity<InputState>,
    label_color: Hsla,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap(px(5.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_color)
                .child(label),
        )
        .child(Input::new(state))
}

fn chip_group(
    id_prefix: &'static str,
    label: &'static str,
    options: &[&'static str],
    selected: usize,
    label_color: Hsla,
    on_select: IndexCallback,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_color)
                .child(label),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(6.0))
                .flex_wrap()
                .children(options.iter().enumerate().map(|(idx, opt)| {
                    let on_select = on_select.clone();
                    let btn = Button::new((id_prefix, idx))
                        .with_size(Size::Small)
                        .rounded(ButtonRounded::Size(radius::PILL))
                        .cursor_pointer()
                        .label(*opt)
                        .on_click(move |_, window, cx| on_select(idx, window, cx));
                    if idx == selected {
                        btn.primary()
                    } else {
                        btn.outline()
                    }
                })),
        )
}
