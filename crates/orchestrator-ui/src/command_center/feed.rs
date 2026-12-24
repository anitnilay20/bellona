//! The Mission feed (§5.3): one card per quest with activity, newest first. Opened from the
//! since-you-looked chip or the digest, it sits over the map or board with a way back.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use std::rc::Rc;

use gpui_kit::component::{
    Selectable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::Snapshot,
    text::{self, FeedFilter},
};

use super::CommandCenter;
use crate::components::{CoordinatorAvatar, color, pill};

impl CommandCenter {
    /// `back`: the label of the way back ("Back to map"), when the feed is an overlay.
    pub(super) fn feed_view(
        &self,
        s: &Snapshot,
        filter: FeedFilter,
        back: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let cards = text::feed(s, filter);
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .gap_1()
                    .items_center()
                    .children(FeedFilter::ALL.into_iter().map(|f| {
                        Button::new(SharedString::from(format!("feed-{}", f.label())))
                            .sm()
                            .quiet()
                            .ghost()
                            .selected(f == filter)
                            .label(f.label())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.feed_overlay.is_some() {
                                    this.feed_overlay = Some(f);
                                } else {
                                    this.feed_filter = f;
                                }
                                cx.notify();
                            }))
                    }))
                    .child(div().flex_1())
                    .when_some(back, |el, label| {
                        el.child(
                            Button::new("feed-back")
                                .sm()
                                .label(label)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.feed_overlay = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("feed")
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .gap_2()
                    .overflow_y_scroll()
                    .when(cards.is_empty(), |el| {
                        el.child(
                            div()
                                .pt_6()
                                .text_center()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("Nothing here yet."),
                        )
                    })
                    .children(cards.into_iter().map(|(q, events)| {
                        let id = q.id.clone();
                        let this = cx.entity().downgrade();
                        let state = derive::quest_side_pill(q)
                            .unwrap_or((q.stage.label(), Token::MutedForeground));
                        let open = Rc::new(move |_: &mut Window, cx: &mut App| {
                            let id = id.clone();
                            let _ = this.update(cx, |this, cx| this.open_quest(id, cx));
                        });
                        v_flex()
                            .p(px(10.))
                            .gap_1p5()
                            .rounded(px(13.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.sidebar)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("feed-title-{}", q.id)))
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .hover(|s| s.underline())
                                            .press()
                                            .on_click(move |_, w, cx| open(w, cx))
                                            .child(q.title.clone()),
                                    )
                                    .child(pill(state.0, state.1, theme))
                                    .child(
                                        h_flex().gap_1().children(
                                            q.coordinators.iter().map(|c| {
                                                CoordinatorAvatar::new(c.clone(), px(16.))
                                            }),
                                        ),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div().text_xs().text_color(theme.muted_foreground).child(
                                            format!("{} · {}", text::quest_projects(q), q.source),
                                        ),
                                    ),
                            )
                            .children(events.into_iter().map(|e| {
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .text_xs()
                                    .child(
                                        div()
                                            .w(px(40.))
                                            .flex_none()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .child(text::clock(e.at)),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(color(text::event_tone(e), theme)),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(e.verb.clone()),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().truncate().child(e.text.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(theme.muted_foreground)
                                            .child(text::actor_text(s, &e.by)),
                                    )
                            }))
                    })),
            )
    }
}
