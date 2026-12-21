//! Talking to the orchestrator: the dock (`+` attach · input · status pill · send), the
//! same row as a ⌘K bar, or at the foot of the side panel (§5, input placement).

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
};
use gpui_kit::*;
use orchestrator_core::{
    derive,
    model::{Snapshot, SourceKind},
    runtime::DispatchRequest,
};

use super::CommandCenter;
use crate::components::{pill, tip};
use orchestrator_core::derive::Token;

impl CommandCenter {
    /// Sends the input's text to the orchestrator as a new quest.
    pub(super) fn send_dispatch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.dock.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let request = DispatchRequest {
            text,
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
        };
        let ids = |cx: &Context<Self>| -> Vec<String> {
            Self::store(cx)
                .map(|s| s.read().coordinators.iter().map(|c| c.id.clone()).collect())
                .unwrap_or_default()
        };
        let before = ids(cx);
        if self.run(cx, |rt| rt.dispatch(request)) {
            self.dock
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.cmdk_open = false;
            // A new coordinator: the one asked for, or one for a folder nobody owned.
            let created: Vec<String> = ids(cx)
                .into_iter()
                .filter(|id| !before.contains(id))
                .collect();
            let toast = match created.first() {
                Some(id) => {
                    self.map.selected = Some(id.clone());
                    format!("Created coordinator {id}")
                }
                None => "Sent to the orchestrator".to_string(),
            };
            self.show_toast(toast, cx);
        }
    }

    /// The input row. `id` keeps the dock and the ⌘K bar apart.
    pub(super) fn input_row(
        &self,
        id: &'static str,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let routing = derive::dispatcher_routing(s);
        let status = if routing > 0 {
            format!("routing {routing}")
        } else {
            "free".to_string()
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .id(SharedString::from(format!("{id}-attach")))
                    .tooltip(tip("Attach a link, issue or file"))
                    .child(
                        Button::new(SharedString::from(format!("{id}-attach-button")))
                            .small()
                            .ghost()
                            .icon(IconName::Plus),
                    ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.dock)
                        .appearance(false)
                        .aria_label("Ask the orchestrator"),
                ),
            )
            .child(pill(status, Token::MutedForeground, theme))
            .child(
                Button::new(SharedString::from(format!("{id}-send")))
                    .primary()
                    .icon(IconName::ArrowUp)
                    .w(px(32.))
                    .h(px(32.))
                    .tooltip("Send to the orchestrator (enter)")
                    .on_click(cx.listener(|this, _, window, cx| this.send_dispatch(window, cx))),
            )
    }

    /// The dock under the content area.
    pub(super) fn dock_bar(&self, s: &Snapshot, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div().px_3().pb_3().pt_1().child(
            div()
                .px_2()
                .py_1()
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(self.input_row("dock", s, theme, cx)),
        )
    }

    /// The ⌘K bar: 560 px, top centre of the content area.
    pub(super) fn cmdk_bar(&self, s: &Snapshot, theme: &Theme, cx: &mut Context<Self>) -> Div {
        h_flex()
            .absolute()
            .top(px(12.))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                div()
                    .w(px(560.))
                    .px_2()
                    .py_1()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .shadow_lg()
                    .child(self.input_row("cmdk", s, theme, cx)),
            )
    }
}
