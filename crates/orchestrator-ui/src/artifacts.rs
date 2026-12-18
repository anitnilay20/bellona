use bellona_components::{IconButton, SquircleCard, radius};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    ArtifactItem, ArtifactKind, extract_mermaid_blocks, parse_mermaid_graph,
};

use crate::{OrchestratorEvent, OrchestratorView};

pub(crate) fn render_artifacts_drawer(
    view: &OrchestratorView,
    window: &mut Window,
    cx: &mut Context<OrchestratorView>,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let artifacts = &view.artifacts;
    let selected_ix = view
        .selected_artifact
        .min(artifacts.len().saturating_sub(1));
    let active_item = artifacts.get(selected_ix).cloned();

    v_flex()
        .w(px(420.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.sidebar)
        .border_l_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .h(px(42.0))
                .px(px(12.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Artifacts & Generative UI"),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(radius::BADGE)
                                .bg(theme.muted)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(artifacts.len().to_string()),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(
                            IconButton::new(
                                "orch-artifacts-refresh",
                                IconName::RotateCcw,
                                "Refresh artifacts",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_artifacts(cx);
                            })),
                        )
                        .child(
                            IconButton::new(
                                "orch-artifacts-close",
                                IconName::Close,
                                "Close artifacts viewer",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_artifacts = false;
                                cx.notify();
                            })),
                        ),
                ),
        )
        .when(!artifacts.is_empty(), |col| {
            col.child(
                h_flex()
                    .px(px(10.0))
                    .py(px(8.0))
                    .gap(px(6.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .overflow_x_scrollbar()
                    .children(artifacts.iter().enumerate().map(|(ix, item)| {
                        let active = ix == selected_ix;
                        div()
                            .id(("artifact-tab", ix))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(radius::PILL)
                            .cursor_pointer()
                            .bg(if active { theme.primary } else { theme.muted })
                            .text_xs()
                            .text_color(if active {
                                theme.primary_foreground
                            } else {
                                theme.foreground
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_artifact = ix;
                                cx.notify();
                            }))
                            .child(format!("{} · {}", item.title, item.kind.label()))
                    })),
            )
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(14.0))
                .overflow_y_scrollbar()
                .child(match active_item {
                    None => v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("No artifacts found"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_center()
                                .text_color(theme.muted_foreground)
                                .child("Workers write markdown reports, Mermaid diagrams (.mmd), and HTML widgets to .bellona/artifacts/."),
                        )
                        .into_any_element(),
                    Some(item) => render_artifact_body(&item, &theme, window, cx).into_any_element(),
                }),
        )
}

fn render_artifact_body(
    item: &ArtifactItem,
    theme: &gpui_kit::component::Theme,
    _window: &mut Window,
    cx: &mut Context<OrchestratorView>,
) -> impl IntoElement {
    let abs_path = item.abs_path.clone();
    let header = h_flex()
        .items_center()
        .justify_between()
        .pb(px(10.0))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(item.rel_path.clone()),
        )
        .when(matches!(item.kind, ArtifactKind::Html | ArtifactKind::Mermaid), |row| {
            let p = abs_path.clone();
            row.child(
                Button::new("artifact-open-browser")
                    .small()
                    .outline()
                    .icon(IconName::Globe)
                    .label("Preview in Browser")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OrchestratorEvent::OpenArtifactInBrowser(p.clone()));
                    })),
            )
        });

    match item.kind {
        ArtifactKind::Markdown => {
            let mermaid_blocks = extract_mermaid_blocks(&item.content);
            v_flex()
                .w_full()
                .gap(px(12.0))
                .child(header)
                .child(TextView::markdown("artifact-markdown", item.content.clone()))
                .children(mermaid_blocks.into_iter().enumerate().map(|(ix, src)| {
                    render_mermaid_card(("md-mermaid", ix), &src, theme)
                }))
                .into_any_element()
        }
        ArtifactKind::Mermaid => v_flex()
            .w_full()
            .gap(px(12.0))
            .child(header)
            .child(render_mermaid_card("standalone-mermaid", &item.content, theme))
            .child(
                SquircleCard::new()
                    .padding(px(10.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(item.content.clone()),
                    ),
            )
            .into_any_element(),
        ArtifactKind::Html => v_flex()
            .w_full()
            .gap(px(12.0))
            .child(header)
            .child(
                SquircleCard::new()
                    .padding(px(12.0))
                    .child(
                        v_flex()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Sandboxed HTML Artifact"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Click \"Preview in Browser\" above to render this interactive HTML widget in Bellona's embedded browser."),
                            ),
                    ),
            )
            .child(
                SquircleCard::new()
                    .padding(px(10.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(item.content.chars().take(1800).collect::<String>()),
                    ),
            )
            .into_any_element(),
    }
}

fn render_mermaid_card<T: Into<ElementId>>(
    id: T,
    source: &str,
    theme: &gpui_kit::component::Theme,
) -> impl IntoElement + use<T> {
    let graph = parse_mermaid_graph(source);
    let title = if graph.diagram_type.is_empty() {
        "Mermaid Diagram".to_string()
    } else {
        format!("Mermaid · {}", graph.diagram_type)
    };

    div().id(id).child(
        SquircleCard::new()
            .padding(px(12.0))
            .child(
                v_flex()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.primary)
                            .child(title),
                    )
                    .when(!graph.edges.is_empty(), |col| {
                        col.children(graph.edges.into_iter().map(|edge| {
                            h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .flex_wrap()
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(radius::PILL)
                                        .bg(theme.secondary)
                                        .text_xs()
                                        .child(edge.from),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(match edge.label {
                                            Some(lbl) => format!("— {lbl} →"),
                                            None => "→".to_string(),
                                        }),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(radius::PILL)
                                        .bg(theme.secondary)
                                        .text_xs()
                                        .child(edge.to),
                                )
                        }))
                    })
                    .when(graph.nodes.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(source.to_string()),
                        )
                    }),
            ),
    )
}
