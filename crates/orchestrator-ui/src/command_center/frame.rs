//! The Command Center's frame: the root, the title row and the breadcrumb.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// The root: key context, focus and every action.
    pub(super) fn root(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let root = v_flex()
            .key_context(COMMAND_CENTER_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(Self::pause_all))
            .on_action(cx.listener(Self::stop_new_dispatches))
            .on_action(cx.listener(Self::resume))
            .on_action(cx.listener(Self::next_need))
            .on_action(cx.listener(Self::prev_need))
            .on_action(cx.listener(|this, _: &PickOption1, _, cx| this.pick(0, cx)))
            .on_action(cx.listener(|this, _: &PickOption2, _, cx| this.pick(1, cx)))
            .on_action(cx.listener(|this, _: &PickOption3, _, cx| this.pick(2, cx)))
            .on_action(cx.listener(Self::send_answer))
            .on_action(cx.listener(Self::reply_action))
            .on_action(cx.listener(Self::snooze))
            .on_action(cx.listener(Self::delegate))
            .on_action(cx.listener(Self::toggle_always))
            .on_action(cx.listener(|this, _: &ExplainNeed, _, cx| {
                if let Some((id, ..)) = this.selected_need(cx) {
                    this.toggle_explain(&id, cx);
                }
            }))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_inbox))
            .on_action(cx.listener(Self::toggle_map_board))
            .on_action(cx.listener(Self::focus_input));
        #[cfg(feature = "fixtures")]
        let root = root.on_action(cx.listener(Self::simulate));
        root
    }

    /// The title row: the window's title bar when standalone, else a slim bar.
    pub(super) fn title_row(&self, title: AnyElement, controls: Div, theme: &Theme) -> AnyElement {
        if self.standalone {
            TitleBar::new()
                .child(
                    h_flex()
                        .pr_3()
                        .flex_grow(1.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(title))
                        .child(controls),
                )
                .into_any_element()
        } else {
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().child(title))
                .child(controls)
                .into_any_element()
        }
    }

    /// A back arrow, then the page's title (no breadcrumb trail).
    pub(super) fn breadcrumb(
        &self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let crumbs: Vec<String> = self
            .screens
            .last()
            .map(|screen| match screen {
                Screen::Quest(id) => s.quest(id).map_or(id.clone(), |q| q.title.clone()),
                other => other.title(),
            })
            .into_iter()
            .collect();
        let crumbs = if crumbs.is_empty() {
            vec!["Command Center".to_string()]
        } else {
            crumbs
        };
        let last = crumbs.len() - 1;
        h_flex()
            .gap_2()
            .items_center()
            .min_w_0()
            .child(
                Button::new("back")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .tooltip("Back (esc)")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .text_sm()
                    .children(crumbs.into_iter().enumerate().flat_map(|(ix, crumb)| {
                        let separator = (ix > 0).then(|| {
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .child("›")
                        });
                        let crumb = div()
                            .when(ix == last, |el| {
                                el.min_w_0().truncate().font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(ix != last, |el| {
                                el.flex_none().text_color(theme.muted_foreground)
                            })
                            .child(crumb);
                        separator.into_iter().chain([crumb])
                    })),
            )
            .into_any_element()
    }
}
