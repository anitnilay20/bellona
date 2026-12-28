use bellona_components::DesignButton as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{SquircleCard, radius};

use super::MigrationSettingsPage;

impl Render for MigrationSettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let total = self.detected.len();
        let sel_count = self.selected_ids.len();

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
                                    "hint-agent-settings-migration-importer",
                                    "Agent Settings Migration Importer",
                                    "One-click migration of rules, skills, and MCP servers from .claude/, .codex/, .cursor/, and .gemini/ into .bellona/.",
                                    cx,
                                )
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .child(
                                Button::new("mig-rescan").sm()
                                    .label("Rescan")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rescan(cx);
                                    })),
                            )
                            .child(
                                Button::new("mig-import-btn").sm().strong()
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(format!("Import Selected ({sel_count})"))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_selected(cx);
                                    })),
                            ),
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
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("Detected Agent Configurations ({total})")),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(6.0))
                                        .child(
                                            Button::new("mig-sel-all").sm().quiet()
                                                .ghost()
                                                .label("Select All")
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_ids = this
                                                        .detected
                                                        .iter()
                                                        .map(|i| i.id.clone())
                                                        .collect();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("mig-clear-all").sm().quiet()
                                                .ghost()
                                                .label("Clear")
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_ids.clear();
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .when(self.detected.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No external .claude, .codex, .cursor, or .gemini configurations detected."),
                            )
                        })
                        .children(
                            self.detected
                                .clone()
                                .into_iter()
                                .enumerate()
                                .map(|(ix, item)| {
                                    let checked = self.selected_ids.contains(&item.id);
                                    let id_c = item.id.clone();
                                    h_flex()
                                        .p(px(10.0))
                                        .rounded(radius::CONTROL)
                                        .bg(theme.secondary)
                                        .justify_between()
                                        .items_center()
                                        .gap(px(12.0))
                                        .child(
                                            v_flex()
                                                .gap(px(3.0))
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    h_flex()
                                                        .gap(px(6.0))
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .child(item.name),
                                                        )
                                                        .child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(theme.muted)
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .child(item.origin.label()),
                                                        )
                                                        .child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(theme.muted)
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .child(item.kind.label()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .truncate()
                                                        .child(format!(
                                                            "{} — {}",
                                                            item.source_path.display(),
                                                            item.preview
                                                        )),
                                                ),
                                        )
                                        .child(
                                            Switch::new(("mig-item-sw", ix))
                                                .checked(checked)
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this, on: &bool, _, cx| {
                                                        if *on {
                                                            this.selected_ids.insert(id_c.clone());
                                                        } else {
                                                            this.selected_ids.remove(&id_c);
                                                        }
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                }),
                        ),
                ),
            )
    }
}
