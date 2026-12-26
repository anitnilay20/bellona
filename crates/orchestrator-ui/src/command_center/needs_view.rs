//! Where waiting items show besides the Inbox: the rail, the strip and the floating
//! cards, and the all-clear note.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    pub(super) fn needs_rail(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let needs = derive::open_needs(s, now);
        v_flex()
            .id("needs")
            .key_context(NEEDS_CONTEXT)
            .track_focus(&self.needs_focus)
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .overflow_y_scroll()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Needs you")
                    .child(
                        div()
                            .px_1p5()
                            .rounded(px(6.))
                            .text_xs()
                            .bg(theme.muted)
                            .child(needs.len().to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-inbox").sm().quiet()
                            .ghost()
                            .label("Open inbox")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open_inbox(&OpenInbox, w, cx)),
                            ),
                    ),
            )
            .when(needs.is_empty(), |el| el.child(all_clear(theme)))
            .children(self.need_cards(s, now, gates, cx))
            .when_some(self.error.clone(), |el, err| {
                el.child(div().text_xs().text_color(theme.danger).child(err))
            })
            .when(!needs.is_empty(), |el| {
                el.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if needs.iter().all(|n| n.kind.is_offer()) {
                            // Offers take a pick or a snooze, nothing else.
                            "j/k move · 1–2 pick · enter send · s snooze"
                        } else {
                            "click to open in the inbox · j/k move · 1–3 pick · enter send · s snooze · d delegate · a always"
                        }),
                )
            })
    }

    /// One compact card per open item, wired to select, focus and answer.
    pub(super) fn need_cards(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        cx: &mut Context<Self>,
    ) -> Vec<NeedCard> {
        let needs = derive::open_needs(s, now);
        let selected = self.selected.min(needs.len().saturating_sub(1));
        needs
            .iter()
            .enumerate()
            .map(|(ix, need)| {
                let this = cx.entity().downgrade();
                // A card opens the Inbox on its item, where it can be explained.
                let on_click = {
                    let this = this.clone();
                    let id = need.id.clone();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.open_inbox_at(Some(&id), cx);
                            window.focus(&this.needs_focus, cx);
                        });
                    })
                };
                let on_answer = Rc::new(move |option: usize, _: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.select(ix, cx);
                        this.answer(Some(option), cx);
                    });
                });
                let on_reply = {
                    let this = cx.entity().downgrade();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.select(ix, cx);
                            this.reply_action(&Reply, window, cx);
                        });
                    })
                };
                NeedCard::new(s, need, now, NeedCardMode::Compact, gates)
                    .focused(ix == selected)
                    .picked((ix == selected).then_some(self.picked).flatten())
                    .on_click(on_click)
                    .on_answer(on_answer)
                    .on_reply(on_reply)
            })
            .collect()
    }

    /// Placement "strip": a scrolling row of 280 px cards above the content.
    pub(super) fn needs_strip(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cards = self.need_cards(s, now, gates, cx);
        h_flex()
            .id("needs")
            .key_context(NEEDS_CONTEXT)
            .track_focus(&self.needs_focus)
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_scroll()
            .when(cards.is_empty(), |el| {
                el.child(crate::components::pill(
                    "✓ All clear",
                    derive::Token::Ok,
                    theme,
                ))
            })
            .children(
                cards
                    .into_iter()
                    .map(|card| div().flex_none().w(px(280.)).child(card)),
            )
    }

    /// Placement "floating" (the calm Command Center): the selected item's card over the
    /// canvas, bottom right, a second card peeking behind it while more wait. Nothing at
    /// all while nothing waits.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn needs_floating(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        width: Pixels,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let needs = self.nav_needs(s, now);
        let selected = self.selected.min(needs.len().checked_sub(1)?);
        let need = needs[selected];
        let id = need.id.clone();
        let id_for_fade = id.clone();
        let this = cx.entity().downgrade();
        let act =
            |f: fn(&mut Self, &mut Window, &mut Context<Self>)| -> crate::components::Handler {
                let this = this.clone();
                Rc::new(move |w: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.select(selected, cx);
                        f(this, w, cx);
                    });
                })
            };
        let on_inbox = {
            let this = this.clone();
            let id = id.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.open_inbox_at(Some(&id), cx);
                    window.focus(&this.needs_focus, cx);
                });
            })
        };
        let on_answer = {
            let this = this.clone();
            Rc::new(move |option: usize, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.select(selected, cx);
                    this.answer(Some(option), cx);
                });
            })
        };
        let on_why = {
            let this = this.clone();
            let id = id.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.why_open = if this.why_open.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    };
                    cx.notify();
                });
            })
        };
        let card = NeedCard::new(s, need, now, NeedCardMode::Floating, gates)
            .focused(self.needs_focus.is_focused(window))
            .picked(self.picked)
            .why_open(self.why_open.as_deref() == Some(id.as_str()))
            .keys_open(self.keys_open)
            .more(needs.len() - 1)
            .on_inbox(on_inbox)
            .on_answer(on_answer)
            .on_why(on_why)
            .on_reply(act(|this, w, cx| this.reply_action(&Reply, w, cx)))
            .on_snooze(act(|this, w, cx| this.snooze(&Snooze, w, cx)))
            .on_delegate(act(|this, w, cx| {
                this.delegate(&DelegateToOrchestrator, w, cx)
            }))
            .on_keys(act(|this, _, cx| {
                this.keys_open = !this.keys_open;
                cx.notify();
            }))
            .on_more(act(|this, _, cx| this.open_inbox_page(cx)));
        Some(
            div()
                .id("needs")
                .key_context(NEEDS_CONTEXT)
                .track_focus(&self.needs_focus)
                .absolute()
                .right(px(FLOAT_INSET))
                .bottom(px(FLOAT_INSET))
                .w(width)
                // Its size, so bubbles on the map keep clear of it.
                .child(bellona_components::scale::measure("cc-floating-card"))
                // Scrolls and clicks on the card stay off the map under it.
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| window.focus(&this.needs_focus, cx)),
                )
                // The next card, peeking out behind this one.
                .when(needs.len() > 1, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-10.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(48.))
                            .rounded(px(13.))
                            .bg(theme.sidebar)
                            .border_1()
                            .border_color(theme.border),
                    )
                })
                .child(chrome::fade_in(
                    div().child(card),
                    SharedString::from(format!("need-fade-{id_for_fade}")),
                    gates.motion,
                )),
        )
    }
}

/// The rail's empty state: a green check, "All clear" and one sentence.
pub(super) fn all_clear(theme: &Theme) -> Div {
    v_flex()
        .pt_6()
        .gap_2()
        .items_center()
        .text_center()
        .child(
            div()
                .size(px(44.))
                .rounded_full()
                .bg(theme.success.opacity(0.15))
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.success)
                .text_lg()
                .child("✓"),
        )
        .child(div().font_weight(FontWeight::SEMIBOLD).child("All clear"))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!(
                    "Nothing needs you. The {} will ask when something does.",
                    crate::words::words().mates()
                )),
        )
}
