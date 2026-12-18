use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{SquircleCard, radius};
use crate::settings::SettingsStore;
use crate::theme::{BUILTIN_THEMES, DEFAULT_THEME_NAME, ThemePreset, apply_theme_by_name};

pub struct AppearanceSettingsPage;

impl AppearanceSettingsPage {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self)
    }
}

impl Render for AppearanceSettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let active_name = cx
            .global::<SettingsStore>()
            .settings
            .theme_name
            .clone()
            .unwrap_or_else(|| DEFAULT_THEME_NAME.to_string());

        v_flex()
            .size_full()
            .gap(px(16.0))
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Appearance & Theme"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Select a built-in theme preset for instant live switching across all islands, chat, IDE, terminal, and browser."),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .grid()
                    .grid_cols(2)
                    .gap(px(12.0))
                    .children(BUILTIN_THEMES.iter().enumerate().map(|(ix, preset)| {
                        let is_active = preset.name == active_name;
                        render_theme_card(ix, *preset, is_active, &theme)
                    })),
            )
    }
}

fn render_theme_card(
    ix: usize,
    preset: ThemePreset,
    is_active: bool,
    theme: &gpui_kit::component::Theme,
) -> impl IntoElement {
    let name = preset.name;
    let swatches = preset.swatches();
    let card_border = if is_active { theme.primary } else { theme.border };

    div()
        .id(("theme-preset", ix))
        .rounded(radius::CARD)
        .border_1()
        .border_color(card_border)
        .bg(theme.muted)
        .p(px(14.0))
        .cursor_pointer()
        .hover(|s| s.bg(theme.secondary))
        .on_click(move |_, _, cx| {
            apply_theme_by_name(name, cx);
            cx.update_global::<SettingsStore, _>(|store, _| {
                store.update(|s| {
                    s.theme_name = Some(name.to_string());
                });
            });
        })
        .child(
            v_flex()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap(px(8.0))
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(preset.name),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(radius::BADGE)
                                        .bg(theme.secondary)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(preset.mode_label),
                                ),
                        )
                        .when(is_active, |row| {
                            row.child(
                                Icon::new(IconName::Check)
                                    .size(px(14.0))
                                    .text_color(theme.primary),
                            )
                        }),
                )
                // Mini live-preview strip using the preset's own palette
                .child(
                    SquircleCard::new()
                        .corner(radius::CONTROL)
                        .padding(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .gap(px(6.0))
                                        .children(swatches.into_iter().map(|col| {
                                            div()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded_full()
                                                .bg(col)
                                                .border_1()
                                                .border_color(theme.border)
                                        })),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(radius::PILL)
                                        .bg(rgb(preset.bg_hex))
                                        .text_xs()
                                        .text_color(rgb(preset.fg_hex))
                                        .child("Aa"),
                                ),
                        ),
                ),
        )
}
