//! The Needs-you Inbox (§6B): the groups on the left, full cards on the right, every action
//! on the keyboard. A handled card collapses to a one-line receipt with Undo until you leave.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Textarea,
    list::ListItem,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive,
    model::{Need, Snapshot, UnixSecs},
    screens::{self, InboxFilter},
};

use super::{CommandCenter, all_clear};
use crate::actions::*;
use crate::components::{Gates, NeedCard, NeedCardMode, pill};

/// The shortcut legend at the foot of the Inbox.
const LEGEND: &str = "j / k move · 1–3 pick · enter send · r reply · s snooze 1 h · d delegate · a always · e explain · ⌘Z undo · esc back";

impl CommandCenter {
    pub(super) fn inbox_view(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .size_full()
            .child(self.inbox_sidebar(s, now, theme, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.inbox_list(s, now, gates, theme, cx))
                    .child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(LEGEND),
                    ),
            )
    }

    /// The groups with their counts: All, each kind, then Snoozed, Delegated, Answered today.
    fn inbox_sidebar(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let groups = InboxFilter::sidebar();
        v_flex()
            .id("inbox-groups")
            .w(px(220.))
            .h_full()
            .flex_none()
            .p_2()
            .gap(px(2.))
            .overflow_y_scroll()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .children(groups.into_iter().map(|filter| {
                let n = screens::inbox_needs(s, now, filter).len();
                let first_handled = filter == InboxFilter::Snoozed;
                let selected = filter == self.inbox_filter;
                div()
                    .when(first_handled, |el| {
                        el.mt_2().pt_2().border_t_1().border_color(theme.border)
                    })
                    .child(
                        ListItem::new(SharedString::from(format!("inbox-{}", filter.key())))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .rounded(px(6.))
                            .selected(selected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.inbox_filter = filter;
                                this.selected = 0;
                                this.picked = None;
                                this.always = false;
                                window.focus(&this.needs_focus, cx);
                                cx.notify();
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .text_sm()
                                    .when(n == 0 && !selected, |el| {
                                        el.text_color(theme.muted_foreground)
                                    })
                                    .child(div().flex_1().truncate().child(filter.label()))
                                    .when(n > 0, |el| {
                                        el.child(
                                            div()
                                                .px_1p5()
                                                .rounded(px(6.))
                                                .text_xs()
                                                .bg(theme.muted)
                                                .child(n.to_string()),
                                        )
                                    }),
                            ),
                    )
            }))
    }

    fn inbox_list(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let filter = self.inbox_filter;
        let list = v_flex()
            .id("inbox-list")
            .track_scroll(&self.inbox_scroll)
            .track_focus(&self.needs_focus)
            .when(!self.replying, |el| el.key_context(NEEDS_CONTEXT))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .px_4()
            .py_3();
        let column = v_flex().w_full().max_w(px(760.)).gap_2().child(
            h_flex()
                .gap_2()
                .items_center()
                .pb_1()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(filter.label()),
                )
                .child(div().flex_1())
                .when_some(self.error.clone(), |el, err| {
                    el.child(div().text_xs().text_color(theme.danger).child(err))
                }),
        );

        if !filter.is_open() {
            let needs = screens::inbox_needs(s, now, filter);
            let column = column
                .when(needs.is_empty(), |el| {
                    el.child(
                        div()
                            .pt_6()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Nothing here."),
                    )
                })
                .children(
                    needs
                        .into_iter()
                        .map(|need| self.receipt_row(need, theme, cx)),
                );
            return list.child(column);
        }

        // Open items, plus the ones handled this visit as receipts, in triage order.
        let open = screens::inbox_needs(s, now, filter);
        let mut rows: Vec<(&Need, Option<usize>)> = open
            .iter()
            .enumerate()
            .map(|(ix, n)| (*n, Some(ix)))
            .collect();
        rows.extend(
            self.receipts
                .iter()
                .filter_map(|id| s.needs.iter().find(|n| &n.id == id))
                .filter(|n| !open.iter().any(|o| o.id == n.id))
                .filter(|n| match filter {
                    InboxFilter::Kind(kind) => n.kind == kind,
                    _ => true,
                })
                .map(|n| (n, None)),
        );
        rows.sort_by_key(|(n, _)| (n.kind, n.created_at));
        let selected = self.selected.min(open.len().saturating_sub(1));
        // Keep the selected item in view when it changes (a card clicked elsewhere, j/k).
        if let Some(row) = rows.iter().position(|(_, ix)| *ix == Some(selected))
            && self.inbox_scrolled.replace(Some(selected)) != Some(selected)
        {
            self.inbox_scroll.scroll_to_item(row + 1);
        }
        let column = column.when(open.is_empty(), |el| el.child(all_clear(theme)));
        // Rows are the list's own children, so one can be scrolled to.
        list.child(column)
            .children(rows.into_iter().map(|(need, ix)| {
                let row = match ix {
                    Some(ix) => v_flex()
                        .gap_1()
                        .child(self.inbox_card(s, need, ix, ix == selected, now, gates, theme, cx))
                        .child(self.explain_row(s, need, theme, cx))
                        .into_any_element(),
                    None => self.receipt_row(need, theme, cx).into_any_element(),
                };
                div().w_full().max_w(px(760.)).pt_2().child(row)
            }))
    }

    /// "Explain" under a card, and the explanation when it's open.
    fn explain_row(&self, s: &Snapshot, need: &Need, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let open = self.explaining.as_deref() == Some(need.id.as_str());
        let id = need.id.clone();
        let toggle = Button::new(SharedString::from(format!("explain-{}", need.id)))
            .xsmall()
            .ghost()
            .label(if open {
                "Hide explanation"
            } else {
                "Explain this (e)"
            })
            .tooltip("What it's asking, why it came to you, and what each choice does")
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_explain(&id, cx)));
        let row = h_flex().px_1().child(toggle);
        if !open {
            return v_flex().child(row);
        }
        let e = orchestrator_core::explain::explain(s, need);
        let heading = |t: &str| {
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(t.to_string())
        };
        let body = |t: String| div().text_sm().child(t);
        let panel = v_flex()
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.45))
            .child(heading("What it's asking"))
            .child(body(e.asking))
            .child(heading("Why it came to you"))
            .child(body(e.why))
            .child(heading("Your choices"))
            .child(
                v_flex()
                    .gap_1()
                    .children(e.choices.into_iter().map(|(o, effect)| {
                        h_flex()
                            .gap_2()
                            .items_start()
                            .text_sm()
                            .child(
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .rounded(px(6.))
                                    .bg(theme.muted)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(o),
                            )
                            .child(div().flex_1().min_w_0().child(effect))
                    })),
            )
            .child(heading("If you don't answer"))
            .child(body(e.waiting))
            .when(!e.context.is_empty(), |el| {
                el.child(heading("What's known"))
                    .child(v_flex().gap_0p5().children(e.context.into_iter().map(|c| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("• {c}"))
                    })))
            })
            .when_some(e.change, |el, c| {
                el.child(div().text_xs().text_color(theme.muted_foreground).child(c))
            });
        v_flex().gap_1().child(row).child(panel)
    }

    /// A full card, wired to the same actions as the keys.
    #[allow(clippy::too_many_arguments)]
    fn inbox_card(
        &self,
        s: &Snapshot,
        need: &Need,
        ix: usize,
        focused: bool,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> NeedCard {
        let this = cx.entity().downgrade();
        // Selects this card (and focuses the list), then runs `f`.
        let on = |f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    window.focus(&this.needs_focus, cx);
                    this.select(ix, cx);
                    f(this, window, cx);
                });
            }) as crate::components::Handler
        };
        let on_pick = {
            let this = this.clone();
            Rc::new(move |option: usize, window: &mut Window, cx: &mut App| {
                // A click on an answer sends it.
                let _ = this.update(cx, |this, cx| {
                    window.focus(&this.needs_focus, cx);
                    this.select(ix, cx);
                    this.pick(option, cx);
                    this.answer_picked(cx);
                });
            })
        };
        let card = NeedCard::new(s, need, now, NeedCardMode::Full, gates)
            .focused(focused)
            .picked(focused.then_some(self.picked).flatten())
            .always(focused && self.always)
            .evidence(screens::evidence(s, need))
            .on_click({
                // A click inside the reply field bubbles up here: it keeps the field's focus.
                let this = this.clone();
                Rc::new(move |window: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        if !this.reply.focus_handle(cx).is_focused(window) {
                            window.focus(&this.needs_focus, cx);
                        }
                        this.select(ix, cx);
                    });
                }) as crate::components::Handler
            })
            .on_pick(on_pick)
            .on_send(on(|this, w, cx| this.send_answer(&SendAnswer, w, cx)))
            .on_snooze(on(|this, w, cx| this.snooze(&Snooze, w, cx)))
            .on_delegate(on(|this, w, cx| {
                this.delegate(&DelegateToOrchestrator, w, cx)
            }))
            .on_always(on(|this, w, cx| this.toggle_always(&ToggleAlways, w, cx)))
            .on_reply(on(|this, w, cx| this.reply_action(&Reply, w, cx)));
        if focused {
            let typed = !self.reply.read(cx).value().trim().is_empty();
            card.reply(
                h_flex()
                    .min_h(px(34.))
                    .px_1()
                    .py_0p5()
                    .gap_1()
                    .items_end()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if self.replying {
                        theme.foreground
                    } else {
                        theme.border
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            Textarea::new(&self.reply)
                                .appearance(false)
                                .aria_label("Reply in your own words"),
                        ),
                    )
                    // Once there's something to send.
                    .when(typed, |el| {
                        el.child(
                            Button::new("reply-send")
                                .small()
                                .primary()
                                .label("Send")
                                .tooltip("Send your reply (Enter)")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.send_reply(window, cx)),
                                ),
                        )
                    }),
            )
        } else {
            card
        }
    }

    /// A handled item: kind, question, what happened, and Undo (or Reopen).
    fn receipt_row(&self, need: &Need, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = need.id.clone();
        let is_last = self.last_handled.as_ref() == Some(&need.id);
        h_flex()
            .id(SharedString::from(format!("receipt-{}", need.id)))
            .w_full()
            .gap_2()
            .px_3()
            .py_2()
            .items_center()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.35))
            .text_sm()
            .child(div().flex_none().text_color(theme.success).child("✓"))
            .child(pill(need.kind.label(), derive::kind_tone(need.kind), theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(orchestrator_core::text::question_title(&need.question)),
            )
            .child(div().flex_none().text_xs().child(screens::receipt(need)))
            .child(
                Button::new(SharedString::from(format!("receipt-{}-undo", need.id)))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Undo2)
                    .label(if is_last { "Undo" } else { "Reopen" })
                    .tooltip("Put it back in the list")
                    .on_click(cx.listener(move |this, _, _, cx| this.reopen(id.clone(), cx))),
            )
    }
}
