//! Helper sentences as tooltips on the label they explain (Bellona 2, global rule 5):
//! the label keeps its place, a small info mark says there's more, and the sentence
//! shows on hover. Sentences that state a safety or trust fact stay visible instead.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable};
use gpui_kit::*;

/// `label` with `hint` as its tooltip and a muted info mark after it. Style the
/// returned row (text size, weight, colour) as the label would be styled.
pub fn hint_label(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    hint: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let hint: SharedString = hint.into();
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .min_w_0()
        .child(label)
        .child(
            Icon::new(IconName::Info)
                .xsmall()
                .text_color(cx.theme().muted_foreground.opacity(0.7)),
        )
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
}
