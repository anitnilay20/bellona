use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{SquircleCard, radius};
use crate::settings::SettingsStore;

use super::McpRegistrySettingsPage;

impl Render for McpRegistrySettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let skill_names: Vec<String> = self
            .skills
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.name.clone())
            .collect();
        let mcp_names: Vec<String> = self
            .servers
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.name.clone())
            .collect();

        v_flex()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(24.0))
            .gap(px(16.0))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        bellona_components::hint_label(
                            "hint-mcp-server-registry-coordinator-role-bin",
                            "MCP Server Registry & Coordinator Role Bindings",
                            "Discover project (.mcp.json, .bellona/mcp.json) and global (~/.bellona/mcp.json) MCP servers, and attach skills or MCP servers per role.",
                            cx,
                        )
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .when_some(self.status_banner.clone(), |col, (ok, msg)| {
                col.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(radius::CONTROL)
                        .bg(if ok { theme.success } else { theme.danger })
                        .text_xs()
                        .text_color(if ok {
                            theme.success_foreground
                        } else {
                            theme.danger_foreground
                        })
                        .child(msg),
                )
            })
            .child(
                SquircleCard::new().padding(px(16.0)).child(
                    v_flex()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Register MCP Server"),
                        )
                        .child(
                            h_flex()
                                .gap(px(10.0))
                                .child(
                                    v_flex()
                                        .w(px(170.0))
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Name"),
                                        )
                                        .child(Input::new(&self.name_input).field()),
                                )
                                .child(
                                    v_flex()
                                        .w(px(170.0))
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Command"),
                                        )
                                        .child(Input::new(&self.cmd_input).field()),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Args"),
                                        )
                                        .child(Input::new(&self.args_input).field()),
                                ),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    Switch::new("mcp-global-target")
                                        .checked(self.global_target)
                                        .label("Save to global registry (~/.bellona/mcp.json)")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.global_target = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("mcp-save-btn").sm().strong()
                                        .primary()
                                        .icon(IconName::Plus)
                                        .label("Add MCP Server")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_server(window, cx);
                                        })),
                                ),
                        ),
                ),
            )
            .child(
                SquircleCard::new().padding(px(16.0)).child(
                    v_flex()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!(
                                            "Discovered MCP Servers ({})",
                                            self.servers.len()
                                        )),
                                )
                                .child(
                                    Button::new("mcp-rescan-btn").sm().quiet()
                                        .ghost()
                                        .label("Rescan")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh(cx);
                                        })),
                                ),
                        )
                        .when(self.servers.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No MCP servers found in .mcp.json, .bellona/mcp.json, or ~/.bellona/mcp.json."),
                            )
                        })
                        .children(
                            self.servers
                                .clone()
                                .into_iter()
                                .enumerate()
                                .map(|(ix, srv)| {
                                    let s_name = srv.name.clone();
                                    h_flex()
                                        .p(px(10.0))
                                        .rounded(radius::CONTROL)
                                        .bg(theme.secondary)
                                        .justify_between()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            v_flex()
                                                .gap(px(2.0))
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    h_flex()
                                                        .gap(px(8.0))
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .child(srv.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(theme.muted)
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .child(srv.source_label),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .truncate()
                                                        .child(format!(
                                                            "{} {}",
                                                            srv.command,
                                                            srv.args.join(" ")
                                                        )),
                                                ),
                                        )
                                        .child(
                                            Switch::new(("mcp-en-sw", ix))
                                                .checked(srv.enabled)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let n = s_name.clone();
                                                    cx.update_global::<SettingsStore, _>(
                                                        |store, _| {
                                                            store.update(|s| {
                                                                s.toggle_mcp_enabled(&n);
                                                            });
                                                        },
                                                    );
                                                    this.refresh(cx);
                                                })),
                                        )
                                }),
                        ),
                ),
            )
            .child(
                SquircleCard::new().padding(px(16.0)).child(
                    v_flex()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Coordinator & Worker Role Capability Attachments"),
                        )
                        .children(
                            [
                                (
                                    "orchestrator",
                                    "Root Orchestrator",
                                    self.bindings.orchestrator_skills.clone(),
                                    self.bindings.orchestrator_mcp.clone(),
                                ),
                                (
                                    "coordinator",
                                    "Domain Coordinators",
                                    self.bindings.coordinator_skills.clone(),
                                    self.bindings.coordinator_mcp.clone(),
                                ),
                                (
                                    "worker",
                                    "Execution Workers",
                                    self.bindings.worker_skills.clone(),
                                    self.bindings.worker_mcp.clone(),
                                ),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(
                                |(role_ix, (role_key, role_title, attached_skills, attached_mcp))| {
                                let sk_all = skill_names.clone();
                                let mcp_all = mcp_names.clone();
                                let sk_att = attached_skills.clone();
                                let mcp_att = attached_mcp.clone();
                                let weak_sk = cx.entity().downgrade();
                                let weak_mcp = cx.entity().downgrade();

                                h_flex()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(theme.secondary)
                                    .justify_between()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(
                                        v_flex()
                                            .gap(px(2.0))
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(role_title),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "{} skill(s) · {} MCP server(s) attached",
                                                        attached_skills.len(),
                                                        attached_mcp.len()
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .child(
                                                Popover::new(("role-skill-pop", role_ix))
                                                    .p(px(6.0))
                                                    .anchor(Anchor::BottomRight)
                                                    .trigger(
                                                        Button::new(("role-skill-btn", role_ix)).sm()
                                                            .icon(IconName::Sparkles)
                                                            .label(format!(
                                                                "Skills ({})",
                                                                attached_skills.len()
                                                            ))
                                                            .dropdown_caret(true)
                                                            .cursor_pointer(),
                                                    )
                                                    .content(bellona_components::motion::menu_content("role-skill-pop-in", true, move |_, _win, cx| {
                                                        let t = cx.theme();
                                                        if sk_all.is_empty() {
                                                            return div()
                                                                .p(px(8.0))
                                                                .text_xs()
                                                                .text_color(t.muted_foreground)
                                                                .child("No enabled skills discovered.")
                                                                .into_any_element();
                                                        }
                                                        v_flex()
                                                            .min_w(px(210.0))
                                                            .max_h(px(260.0))
                                                            .overflow_y_scrollbar()
                                                            .gap(px(2.0))
                                                            .children(
                                                                sk_all.iter().enumerate().map(
                                                                    |(ix, sk_name)| {
                                                                        let checked = sk_att
                                                                            .contains(sk_name);
                                                                        let name_c =
                                                                            sk_name.clone();
                                                                        let w = weak_sk.clone();
                                                                        ListItem::new((
                                                                            "role-sk-item",
                                                                            ix,
                                                                        ))
                                                                        .w_full()
                                                                        .px(px(10.0))
                                                                        .py(px(8.0))
                                                                        .rounded(radius::CONTROL)
                                                                        .selected(checked)
                                                                        .cursor_pointer()
                                                                        .on_click(
                                                                            move |_, _win, cx| {
                                                                                let _ = w.update(
                                                                                    cx,
                                                                                    |this, cx| {
                                                                                        this.toggle_role_item(
                                                                                            role_key,
                                                                                            false,
                                                                                            &name_c,
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                            },
                                                                        )
                                                                        .child(
                                                                            h_flex()
                                                                                .w_full()
                                                                                .justify_between()
                                                                                .items_center()
                                                                                .child(
                                                                                    div()
                                                                                        .text_size(px(13.))
                                                                                        .text_color(t.foreground)
                                                                                        .child(sk_name.clone()),
                                                                                )
                                                                                .when(
                                                                                    checked,
                                                                                    |r| {
                                                                                        r.child(
                                                                                            Icon::new(IconName::Check)
                                                                                                .size(px(12.0))
                                                                                                .text_color(t.foreground),
                                                                                        )
                                                                                    },
                                                                                ),
                                                                        )
                                                                    },
                                                                ),
                                                            )
                                                            .into_any_element()
                                                    })),
                                            )
                                            .child(
                                                Popover::new(("role-mcp-pop", role_ix))
                                                    .p(px(6.0))
                                                    .anchor(Anchor::BottomRight)
                                                    .trigger(
                                                        Button::new(("role-mcp-btn", role_ix)).sm()
                                                            .icon(IconName::Server)
                                                            .label(format!(
                                                                "MCP ({})",
                                                                attached_mcp.len()
                                                            ))
                                                            .dropdown_caret(true)
                                                            .cursor_pointer(),
                                                    )
                                                    .content(bellona_components::motion::menu_content("role-mcp-pop-in", true, move |_, _win, cx| {
                                                        let t = cx.theme();
                                                        if mcp_all.is_empty() {
                                                            return div()
                                                                .p(px(8.0))
                                                                .text_xs()
                                                                .text_color(t.muted_foreground)
                                                                .child("No enabled MCP servers discovered.")
                                                                .into_any_element();
                                                        }
                                                        v_flex()
                                                            .min_w(px(210.0))
                                                            .max_h(px(260.0))
                                                            .overflow_y_scrollbar()
                                                            .gap(px(2.0))
                                                            .children(
                                                                mcp_all.iter().enumerate().map(
                                                                    |(ix, m_name)| {
                                                                        let checked = mcp_att
                                                                            .contains(m_name);
                                                                        let name_c = m_name.clone();
                                                                        let w = weak_mcp.clone();
                                                                        ListItem::new((
                                                                            "role-mcp-item",
                                                                            ix,
                                                                        ))
                                                                        .w_full()
                                                                        .px(px(10.0))
                                                                        .py(px(8.0))
                                                                        .rounded(radius::CONTROL)
                                                                        .selected(checked)
                                                                        .cursor_pointer()
                                                                        .on_click(
                                                                            move |_, _win, cx| {
                                                                                let _ = w.update(
                                                                                    cx,
                                                                                    |this, cx| {
                                                                                        this.toggle_role_item(
                                                                                            role_key,
                                                                                            true,
                                                                                            &name_c,
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                            },
                                                                        )
                                                                        .child(
                                                                            h_flex()
                                                                                .w_full()
                                                                                .justify_between()
                                                                                .items_center()
                                                                                .child(
                                                                                    div()
                                                                                        .text_size(px(13.))
                                                                                        .text_color(t.foreground)
                                                                                        .child(m_name.clone()),
                                                                                )
                                                                                .when(
                                                                                    checked,
                                                                                    |r| {
                                                                                        r.child(
                                                                                            Icon::new(IconName::Check)
                                                                                                .size(px(12.0))
                                                                                                .text_color(t.foreground),
                                                                                        )
                                                                                    },
                                                                                ),
                                                                        )
                                                                    },
                                                                ),
                                                            )
                                                            .into_any_element()
                                                    })),
                                            ),
                                    )
                            }),
                        ),
                ),
            )
    }
}
