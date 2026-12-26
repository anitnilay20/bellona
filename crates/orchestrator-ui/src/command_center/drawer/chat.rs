//! The drawer's Chat tab (§5.4). A Bot's is the app's own chat, attached to the Bot,
//! when the host gives one. The Captain's and a Mate's show what they said: your
//! messages on the right, theirs with a time and "Show on the map", day separators, the
//! plan card, and links to quests, Bots and Mates. One composer sits at the bottom; for
//! the Captain it's the dock's own input, so there's never a second one.

use bellona_components::DesignButton as _;
use bellona_components::motion;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Textarea,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::model::{Snapshot, TalkFrom, TalkLine, WorkerLineKind};
use orchestrator_core::{talk, text};

use super::{CommandCenter, Who};
use crate::components::tip;

/// The most lines a chat keeps on screen.
const SHOWN: usize = 60;

impl CommandCenter {
    pub(super) fn drawer_chat(
        &mut self,
        s: &Snapshot,
        who: &Who,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Who::Bot { mate, bot } = who
            && let Some(chat) = self.chat_for(mate, bot)
        {
            return div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(chat)
                .into_any_element();
        }
        let list = match who {
            Who::Captain | Who::Mate(_) => self.talk_list(s, who, theme, cx),
            Who::Bot { .. } => self.bot_history(theme),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(self.drawer_composer(who, theme, window, cx))
            .into_any_element()
    }

    /// What the Captain or a Mate said, oldest first, following new lines.
    fn talk_list(
        &self,
        s: &Snapshot,
        who: &Who,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mate = who.mate();
        let now = Self::store(cx).map_or(0, |st| st.now());
        let lines: Vec<&TalkLine> = s.talk.iter().filter(|l| talk::in_chat(l, mate)).collect();
        if self.drawer_seen.replace(lines.len()) != lines.len() {
            self.drawer_scroll.scroll_to_bottom();
        }
        let since = self.drawer.as_ref().map_or(i64::MAX, |d| d.since);
        let shown_turn = self.drawer.as_ref().and_then(|d| d.shown_turn.clone());
        let start = lines.len().saturating_sub(SHOWN);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut day = None;
        for l in &lines[start..] {
            let d = text::local_day(l.at);
            if day != Some(d) {
                day = Some(d);
                rows.push(day_separator(l.at, now, theme).into_any_element());
            }
            let row = self.chat_line(
                s,
                who,
                l,
                shown_turn.as_deref() == Some(l.id.as_str()),
                theme,
                cx,
            );
            rows.push(if l.at >= since {
                // A new message rises 8 px and fades in (t-arrive).
                motion::arrive(
                    row,
                    SharedString::from(format!("drawer-msg-{}", l.id)),
                    8.0,
                    motion::T_ARRIVE,
                    std::time::Duration::ZERO,
                    motion::e_spring,
                    cx,
                )
            } else {
                row.into_any_element()
            });
        }
        if matches!(who, Who::Captain) {
            for p in s.plans.iter() {
                if p.drafting_now(s) {
                    rows.push(self.drafting_plan_card(s, p, theme, cx).into_any_element());
                } else if p.draft_lost(s) {
                    rows.push(self.lost_plan_card(p, theme, cx).into_any_element());
                }
            }
        }
        if lines.is_empty() && rows.is_empty() {
            rows.push(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Nothing said yet.")
                    .into_any_element(),
            );
        }
        div()
            .id("drawer-chat-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.drawer_scroll)
            .child(v_flex().px_3().py_2().gap_3().children(rows))
            .into_any_element()
    }

    /// One message: yours on the right; theirs with who, when, "Show on the map", the
    /// text (thinking dots until the first words), the plan card and its links.
    fn chat_line(
        &self,
        s: &Snapshot,
        who: &Who,
        l: &TalkLine,
        on_map: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let time = text::clock(l.at);
        if l.from == TalkFrom::User {
            if let Some(note) = talk::internal_note(&l.text) {
                return h_flex()
                    .justify_center()
                    .py_0p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(note),
                    );
            }
            return v_flex()
                .items_end()
                .gap_0p5()
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(360.))
                        .px_3()
                        .py_1p5()
                        .rounded(px(12.))
                        .bg(theme.secondary)
                        .text_sm()
                        .child(l.text.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(time),
                );
        }
        let name = match who {
            Who::Mate(id) => s.coordinator(id).map_or(id.clone(), |c| {
                orchestrator_core::coordinators::display_name(c).to_string()
            }),
            _ => crate::words::words().captain,
        };
        let refers = !l.tasks.is_empty() || super::super::spotlight::subject(s, l).is_some();
        let id = l.id.clone();
        let header = h_flex()
            .gap_2()
            .items_center()
            .text_xs()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().text_color(theme.muted_foreground).child(time))
            .child(div().flex_1())
            .when(refers && matches!(who, Who::Captain | Who::Mate(_)), |el| {
                el.child(
                    Button::new(SharedString::from(format!("drawer-on-map-{}", l.id)))
                        .xsmall()
                        .quiet()
                        .ghost()
                        .selected(on_map)
                        .icon(IconName::Map)
                        .label("Show on the map")
                        .tooltip("Put this turn's highlight back on the map")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(d) = this.drawer.as_mut() {
                                d.shown_turn = if d.shown_turn.as_deref() == Some(id.as_str()) {
                                    None
                                } else {
                                    Some(id.clone())
                                };
                                cx.notify();
                            }
                        })),
                )
            });
        let thinking = l.pending && l.text.trim().is_empty();
        let key = format!("drawer-line-{}", l.id);
        let body = if thinking {
            div()
                .id(SharedString::from(format!("{key}-thinking")))
                .py_1()
                .tooltip(tip("Thinking"))
                .child(motion::thinking_dots(
                    format!("{key}-dots"),
                    theme.muted_foreground,
                    cx,
                ))
                .into_any_element()
        } else {
            // With a plan card, its "• task → who" lines leave the text.
            let text = if l.tasks.is_empty() {
                l.text.clone()
            } else {
                l.text
                    .lines()
                    .filter(|line| !line.starts_with("• "))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            v_flex()
                .gap_1()
                .text_sm()
                .when(l.pending, |el| el.text_color(theme.muted_foreground))
                .child(
                    gpui_kit::component::text::TextView::markdown(
                        SharedString::from(format!("{key}-md")),
                        text,
                    )
                    .selectable(true)
                    .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx)),
                )
                .when(l.pending, |el| {
                    el.child(motion::thinking_dots(
                        format!("{key}-more"),
                        theme.muted_foreground,
                        cx,
                    ))
                })
                .into_any_element()
        };
        v_flex()
            .gap_1()
            .min_w_0()
            .child(header)
            .child(body)
            .when(!l.tasks.is_empty(), |el| {
                el.child(self.plan_card(s, l, theme, cx))
            })
            .children(self.line_links(s, l, theme, cx))
    }

    /// Links in a message: its quest, its Bot, the Mate it's about, or sending a
    /// question as a task.
    fn line_links(
        &self,
        s: &Snapshot,
        l: &TalkLine,
        _theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let key = format!("drawer-link-{}", l.id);
        let mut row = h_flex().gap_1().flex_wrap();
        let mut any = false;
        if let Some(q) = l.quest.clone() {
            any = true;
            row = row.child(link(
                &format!("{key}-quest"),
                "Open quest",
                cx,
                move |this, _, cx| this.open_quest(q.clone(), cx),
            ));
        }
        if let Some((c, w)) = l.worker.clone() {
            any = true;
            let label = format!("{w}'s chat");
            row = row.child(link(
                &format!("{key}-bot"),
                &label,
                cx,
                move |this, window, cx| {
                    this.show_drawer(
                        Who::Bot {
                            mate: c.clone(),
                            bot: w.clone(),
                        },
                        Some(super::DrawerTab::Chat),
                        window,
                        cx,
                    )
                },
            ));
        }
        if l.coordinator.is_none()
            && let Some(c) = super::super::spotlight::subject(s, l)
                .filter(|c| l.worker.as_ref().is_none_or(|(w, _)| w != c))
        {
            any = true;
            let label = format!("Open {c}");
            row = row.child(link(
                &format!("{key}-mate"),
                &label,
                cx,
                move |this, window, cx| this.show_drawer(Who::Mate(c.clone()), None, window, cx),
            ));
        }
        if let Some(asked) = l
            .asked
            .clone()
            .filter(|_| !l.pending && l.coordinator.is_none() && l.tasks.is_empty())
        {
            any = true;
            row = row.child(link(
                &format!("{key}-task"),
                "Send as a task instead",
                cx,
                move |this, _, cx| this.send_as_task(asked.clone(), cx),
            ));
        }
        any.then_some(row)
    }

    /// A Bot's history when the host has no chat for it.
    fn bot_history(&self, theme: &Theme) -> AnyElement {
        let start = self.worker_history.len().saturating_sub(SHOWN);
        div()
            .id("drawer-bot-history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.drawer_scroll)
            .child(v_flex().px_3().py_2().gap_2().children(
                self.worker_history[start..].iter().map(|l| {
                    if l.kind == WorkerLineKind::User {
                        h_flex().justify_end().child(
                            div()
                                .max_w(px(360.))
                                .px_3()
                                .py_1p5()
                                .rounded(px(12.))
                                .bg(theme.secondary)
                                .text_sm()
                                .child(l.text.clone()),
                        )
                    } else {
                        h_flex()
                            .gap_2()
                            .items_start()
                            .text_sm()
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(text::clock(l.at)),
                            )
                            .child(div().flex_1().min_w_0().child(l.text.clone()))
                    }
                }),
            ))
            .into_any_element()
    }

    /// The one input on screen while the Chat tab shows: Attach on the left (the
    /// Captain's), Send on the right, a 1.5 px accent ring while it has focus. Enter
    /// sends; ⇧Enter is a new line; it grows to six lines.
    fn drawer_composer(
        &self,
        who: &Who,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let captain = *who == Who::Captain;
        let input = if captain {
            &self.dock
        } else {
            &self.drawer_input
        };
        let focused = input.focus_handle(cx).is_focused(window);
        let can_send = !input.read(cx).value().trim().is_empty();
        let label = match who {
            Who::Captain => format!("Ask the {}", crate::words::words().captain),
            Who::Mate(_) => format!("Message this {}", crate::words::words().mate),
            Who::Bot { .. } => format!("Message this {}", crate::words::words().bot),
        };
        let send = Button::new("drawer-send")
            .primary()
            .icon(IconName::ArrowUp)
            .with_size(px(28.))
            .disabled(!can_send)
            .tooltip("Send (Enter)")
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if captain {
                    this.send_dispatch(window, cx)
                } else {
                    this.send_drawer_message(window, cx)
                }
            }));
        v_flex().flex_none().p_2().child(
            v_flex()
                .p_2()
                .gap_1()
                .rounded(px(12.))
                .bg(theme.popover)
                .border(px(1.5))
                .border_color(if focused { theme.ring } else { theme.border })
                .child(
                    div()
                        .px_1()
                        .child(Textarea::new(input).appearance(false).aria_label(label)),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .when(captain, |el| {
                            el.child(self.attach_menu("drawer-attach-menu", cx))
                        })
                        .child(div().flex_1())
                        .child(send),
                ),
        )
    }

    /// Sends what's in the drawer's input to its Mate or Bot.
    pub(in crate::command_center) fn send_drawer_message(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(who) = self.drawer.as_ref().map(|d| d.who.clone()) else {
            return;
        };
        let text = self.drawer_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let sent = match &who {
            Who::Captain => false,
            Who::Mate(id) => self.message_coordinator(id, text, cx),
            Who::Bot { mate, bot } => {
                let ok = self.run(cx, |rt| rt.message_worker(mate, bot, &text));
                if ok && let Some(rt) = Self::store(cx).and_then(|s| s.runtime()) {
                    self.worker_history = rt.worker_history(mate, bot, super::super::HISTORY_LINES);
                }
                ok
            }
        };
        if sent {
            self.drawer_input
                .update(cx, |i, cx| i.set_value("", window, cx));
            self.drawer_scroll.scroll_to_bottom();
        }
    }

    /// The drawer input's placeholder for whoever the drawer shows.
    pub(in crate::command_center) fn set_drawer_placeholder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(who) = self.drawer.as_ref().map(|d| d.who.clone()) else {
            return;
        };
        if self.drawer_input_for.as_ref() == Some(&who) {
            return;
        }
        let w = crate::words::words();
        let text = match &who {
            Who::Captain => return,
            Who::Mate(_) => format!("Message this {}…  (⇧Enter for a new line)", w.mate),
            Who::Bot { .. } => format!("Message this {}…  (⇧Enter for a new line)", w.bot),
        };
        self.drawer_input
            .update(cx, |i, cx| i.set_placeholder(text, window, cx));
        self.drawer_input_for = Some(who);
    }
}

/// "Today", "Yesterday" or the date, between days: muted text, no rule (the drawer
/// has no divider lines).
fn day_separator(at: i64, now: i64, theme: &Theme) -> Div {
    h_flex()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(text::day_label(at, now))
}

/// A small quiet link button in a message.
fn link(
    id: &str,
    label: &str,
    cx: &mut Context<CommandCenter>,
    f: impl Fn(&mut CommandCenter, &mut Window, &mut Context<CommandCenter>) + 'static,
) -> Button {
    Button::new(SharedString::from(id.to_string()))
        .xsmall()
        .quiet()
        .ghost()
        .label(label.to_string())
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
}
