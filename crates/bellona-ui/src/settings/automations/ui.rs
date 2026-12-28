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

use crate::components::{IconButton, SquircleCard, radius};

use super::{AUTOMATION_PROVIDERS, AutomationsSettingsPage, active_project_root};

impl Render for AutomationsSettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let unread_alerts = self.file.unread_failure_alerts();
        let prov_label = AUTOMATION_PROVIDERS
            .iter()
            .find(|(k, _)| *k == self.selected_provider)
            .map(|(_, l)| *l)
            .unwrap_or("Claude Code");
        let cur_prov = self.selected_provider.clone();
        let weak_prov = cx.entity().downgrade();

        v_flex()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(24.0))
            .gap(px(16.0))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(
                                bellona_components::hint_label(
                                    "hint-background-automations-cron-schedules",
                                    "Background Automations & Cron Schedules",
                                    "Recurring 5-field cron and one-shot tasks executed in isolated Git worktrees (.bellona/automations.json).",
                                    cx,
                                )
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .when(unread_alerts > 0, |row| {
                        row.child(
                            Button::new("clear-auto-alerts").sm()
                                .danger()
                                .label(format!("{unread_alerts} Failure Alert(s) · Dismiss"))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.file.clear_unread_alerts();
                                    if let Some(root) = active_project_root(cx) {
                                        let _ = this.file.save(&root);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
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
                                .child("New Scheduled Automation"),
                        )
                        .child(
                            h_flex()
                                .gap(px(10.0))
                                .child(
                                    v_flex()
                                        .flex_1()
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
                                        .w(px(160.0))
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Domain"),
                                        )
                                        .child(Input::new(&self.domain_input).field()),
                                )
                                .child(
                                    v_flex()
                                        .w(px(180.0))
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(if self.one_shot {
                                                    "Delay (seconds)"
                                                } else {
                                                    "Cron (min hr dom mon dow)"
                                                }),
                                        )
                                        .child(Input::new(&self.cron_input).field()),
                                ),
                        )
                        .child(
                            v_flex()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Agent Prompt or Shell Command"),
                                )
                                .child(Input::new(&self.prompt_input).field()),
                        )
                        .child(
                            h_flex()
                                .gap(px(12.0))
                                .items_center()
                                .child(
                                    Popover::new("auto-provider-popover")
                                        .p(px(6.0))
                                        .anchor(Anchor::BottomLeft)
                                        .trigger(
                                            Button::new("auto-prov-btn").sm()
                                                .icon(IconName::Bot)
                                                .label(prov_label)
                                                .dropdown_caret(true)
                                                .cursor_pointer(),
                                        )
                                        .content(bellona_components::motion::menu_content("auto-provider-popover-in", true, move |_, _win, cx| {
                                            let t = cx.theme();
                                            let pop = cx.entity().clone();
                                            v_flex()
                                                .min_w(px(210.0))
                                                .max_h(px(260.0))
                                                .overflow_y_scrollbar()
                                                .gap(px(2.0))
                                                .children(
                                                    AUTOMATION_PROVIDERS.iter().enumerate().map(
                                                        |(ix, (key, lbl))| {
                                                            let checked = cur_prov == *key;
                                                            let k = (*key).to_string();
                                                            let st = pop.clone();
                                                            let w = weak_prov.clone();
                                                            ListItem::new(("auto-prov-opt", ix))
                                                                .w_full()
                                                                .px(px(10.0))
                                                                .py(px(8.0))
                                                                .rounded(radius::CONTROL)
                                                                .selected(checked)
                                                                .cursor_pointer()
                                                                .on_click(move |_, window, cx| {
                                                                    st.update(cx, |s, cx| {
                                                                        s.dismiss(window, cx)
                                                                    });
                                                                    let _ = w.update(
                                                                        cx,
                                                                        |this, cx| {
                                                                            this.selected_provider =
                                                                                k.clone();
                                                                            this.is_shell =
                                                                                k == "shell";
                                                                            cx.notify();
                                                                        },
                                                                    );
                                                                })
                                                                .child(
                                                                    h_flex()
                                                                        .w_full()
                                                                        .justify_between()
                                                                        .items_center()
                                                                        .child(
                                                                            div()
                                                                                .text_size(px(13.))
                                                                                .text_color(
                                                                                    t.foreground,
                                                                                )
                                                                                .child(*lbl),
                                                                        )
                                                                        .when(checked, |r| {
                                                                            r.child(
                                                                                Icon::new(
                                                                                    IconName::Check,
                                                                                )
                                                                                .size(px(12.0))
                                                                                .text_color(
                                                                                    t.foreground,
                                                                                ),
                                                                            )
                                                                        }),
                                                                )
                                                        },
                                                    ),
                                                )
                                                .into_any_element()
                                        })),
                                )
                                .child(
                                    Switch::new("auto-oneshot-sw")
                                        .checked(self.one_shot)
                                        .label("One-shot timer")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.one_shot = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Switch::new("auto-shell-sw")
                                        .checked(self.is_shell)
                                        .label("Run as shell command")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.is_shell = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("auto-create-btn").sm().strong()
                                        .primary()
                                        .icon(IconName::Plus)
                                        .label("Save Schedule")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_schedule(window, cx);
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
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!(
                                    "Configured Schedules ({})",
                                    self.file.schedules.len()
                                )),
                        )
                        .when(self.file.schedules.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No scheduled automations configured for this project yet."),
                            )
                        })
                        .children(
                            self.file
                                .schedules
                                .clone()
                                .into_iter()
                                .enumerate()
                                .map(|(ix, sched)| {
                                    let sid = sched.id;
                                    let is_running = self.running_id == Some(sid);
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
                                                                .child(sched.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(theme.muted)
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .child(sched.schedule.display_label()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .truncate()
                                                        .child(format!(
                                                            "[{} · {}] {}",
                                                            sched.domain,
                                                            sched.provider,
                                                            sched.prompt_or_command
                                                        )),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .gap(px(8.0))
                                                .items_center()
                                                .child(
                                                    Switch::new(("auto-en", ix))
                                                        .checked(sched.enabled)
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, checked: &bool, _, cx| {
                                                                if let Some(s) = this
                                                                    .file
                                                                    .schedules
                                                                    .iter_mut()
                                                                    .find(|x| x.id == sid)
                                                                {
                                                                    s.enabled = *checked;
                                                                }
                                                                if let Some(root) =
                                                                    active_project_root(cx)
                                                                {
                                                                    let _ = this.file.save(&root);
                                                                }
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("auto-run-now", ix)).sm()
                                                        .label(if is_running {
                                                            "Running…"
                                                        } else {
                                                            "Run Now"
                                                        })
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.run_now(sid, cx);
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    IconButton::new(
                                                        ("auto-del", ix),
                                                        IconName::Trash,
                                                        "Delete schedule",
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.file
                                                                .schedules
                                                                .retain(|x| x.id != sid);
                                                            if let Some(root) =
                                                                active_project_root(cx)
                                                            {
                                                                let _ = this.file.save(&root);
                                                            }
                                                            cx.notify();
                                                        },
                                                    )),
                                                ),
                                        )
                                }),
                        ),
                ),
            )
            .child(
                SquircleCard::new().padding(px(16.0)).child(
                    v_flex()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Run History & Logs ({})", self.file.runs.len())),
                        )
                        .when(self.file.runs.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No scheduled runs recorded yet."),
                            )
                        })
                        .children(self.file.runs.clone().into_iter().take(15).enumerate().map(
                            |(ix, run)| {
                                let rid = run.run_id;
                                let is_open = self.expanded_run == Some(rid);
                                let failed = run.status == "failed";
                                v_flex()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(theme.secondary)
                                    .gap(px(6.0))
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .gap(px(8.0))
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if failed {
                                                                theme.danger_foreground
                                                            } else {
                                                                theme.success_foreground
                                                            })
                                                            .child(format!(
                                                                "{} · {}",
                                                                run.automation_name, run.status
                                                            )),
                                                    )
                                                    .when(run.unread_alert, |r| {
                                                        r.child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(theme.danger)
                                                                .text_xs()
                                                                .text_color(theme.danger_foreground)
                                                                .child("Alert"),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                Button::new(("auto-log-toggle", ix)).sm().quiet()
                                                    .ghost()
                                                    .label(if is_open {
                                                        "Hide Logs"
                                                    } else {
                                                        "View Logs"
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.expanded_run = if is_open {
                                                                None
                                                            } else {
                                                                Some(rid)
                                                            };
                                                            cx.notify();
                                                        },
                                                    )),
                                            ),
                                    )
                                    .when(is_open, |card| {
                                        card.child(
                                            div()
                                                .p(px(8.0))
                                                .rounded(radius::CONTROL)
                                                .bg(theme.background)
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(if run.log_output.is_empty() {
                                                    "(no output)".to_string()
                                                } else {
                                                    run.log_output
                                                }),
                                        )
                                    })
                            },
                        )),
                ),
            )
    }
}
