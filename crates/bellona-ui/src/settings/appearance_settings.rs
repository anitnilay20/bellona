use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{SquircleCard, radius};
use crate::fonts;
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
                        bellona_components::hint_label(
                            "hint-appearance-theme",
                            "Appearance & Theme",
                            "Select a built-in theme preset for instant live switching across all islands, chat, IDE, terminal, and browser.",
                            cx,
                        )
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD),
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
            .child(render_fonts(&theme, cx))
    }
}

/// Which font a row sets.
#[derive(Clone, Copy, PartialEq)]
enum FontRole {
    Interface,
    Code,
}

/// The Fonts section: the bundled fonts (Inter and JetBrains Mono, or Fira) or the system's, for the
/// interface and for code. A font typed into settings.json shows as a third choice.
fn render_fonts(theme: &gpui_kit::component::Theme, cx: &App) -> impl IntoElement {
    let settings = &cx.global::<SettingsStore>().settings;
    let ui = settings.ui_font.clone();
    let code = settings.code_font.clone();
    v_flex()
        .gap(px(12.0))
        .pt(px(8.0))
        .child(
            v_flex()
                .gap(px(4.0))
                .child(
                    bellona_components::hint_label(
                        "hint-fonts",
                        "Fonts",
                        "Bellona ships with Inter for the interface and JetBrains Mono for code, paths and logs, plus Fira Sans and Fira Code.",
                        cx,
                    )
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD),
                ),
        )
        .child(font_row(
            FontRole::Interface,
            ui,
            "The worker finished the login form and opened a pull request.",
            theme,
            cx,
        ))
        .child(font_row(
            FontRole::Code,
            code,
            "src/api/routes.rs:42  fn main() -> Result<()> { Ok(()) } != => <=",
            theme,
            cx,
        ))
}

fn font_row(
    role: FontRole,
    saved: Option<String>,
    sample: &'static str,
    theme: &gpui_kit::component::Theme,
    cx: &App,
) -> impl IntoElement {
    let (label, mut choices, shown) = match role {
        FontRole::Interface => (
            "Interface",
            vec![
                (None, fonts::UI_FONT.to_string()),
                (
                    Some(fonts::ALT_UI_FONT.to_string()),
                    fonts::ALT_UI_FONT.to_string(),
                ),
                (
                    Some(fonts::SYSTEM_UI_FONT.to_string()),
                    "System".to_string(),
                ),
            ],
            theme.font_family.clone(),
        ),
        FontRole::Code => (
            "Code",
            vec![
                (None, fonts::CODE_FONT.to_string()),
                (
                    Some(fonts::ALT_CODE_FONT.to_string()),
                    fonts::ALT_CODE_FONT.to_string(),
                ),
                (
                    Some(fonts::SYSTEM_CODE_FONT.to_string()),
                    format!("System ({})", fonts::SYSTEM_CODE_FONT),
                ),
            ],
            theme.mono_font_family.clone(),
        ),
    };
    if let Some(name) = saved.as_ref()
        && !choices
            .iter()
            .any(|(value, _)| value.as_ref() == Some(name))
    {
        let missing = !fonts::installed(cx, name);
        let text = if missing {
            format!("{name} (not installed)")
        } else {
            name.clone()
        };
        choices.push((Some(name.clone()), text));
    }
    let family = |value: &Option<String>| -> SharedString {
        match (role, value) {
            (FontRole::Interface, None) => fonts::UI_FONT.into(),
            (FontRole::Code, None) => fonts::CODE_FONT.into(),
            (_, Some(name)) if fonts::installed(cx, name) || name == fonts::SYSTEM_UI_FONT => {
                name.clone().into()
            }
            _ => shown.clone(),
        }
    };

    v_flex()
        .gap(px(8.0))
        .p(px(14.0))
        .rounded(radius::CARD)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .children(choices.into_iter().enumerate().map(|(ix, (value, text))| {
                            let active = value == saved;
                            let face = family(&value);
                            let id = match role {
                                FontRole::Interface => ("ui-font", ix),
                                FontRole::Code => ("code-font", ix),
                            };
                            div()
                                .id(id)
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(radius::PILL)
                                .border_1()
                                .border_color(if active { theme.primary } else { theme.border })
                                .when(active, |chip| chip.bg(theme.secondary))
                                .text_xs()
                                .font_family(face)
                                .cursor_pointer()
                                .hover(|chip| chip.bg(theme.secondary))
                                .press()
                                .on_click(move |_, _, cx| {
                                    let value = value.clone();
                                    cx.update_global::<SettingsStore, _>(|store, _| {
                                        store.update(|s| match role {
                                            FontRole::Interface => s.ui_font = value,
                                            FontRole::Code => s.code_font = value,
                                        });
                                    });
                                    fonts::apply(cx);
                                })
                                .child(text)
                        })),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .font_family(shown)
                .child(sample),
        )
}

fn render_theme_card(
    ix: usize,
    preset: ThemePreset,
    is_active: bool,
    theme: &gpui_kit::component::Theme,
) -> impl IntoElement {
    let name = preset.name;
    let swatches = preset.swatches();
    let card_border = if is_active {
        theme.primary
    } else {
        theme.border
    };

    div()
        .id(("theme-preset", ix))
        .rounded(radius::CARD)
        .border_1()
        .border_color(card_border)
        .bg(theme.muted)
        .p(px(14.0))
        .cursor_pointer()
        .hover(|s| s.bg(theme.secondary))
        .press()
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
                                .child(h_flex().gap(px(6.0)).children(swatches.into_iter().map(
                                    |col| {
                                        div()
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded_full()
                                            .bg(col)
                                            .border_1()
                                            .border_color(theme.border)
                                    },
                                )))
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
