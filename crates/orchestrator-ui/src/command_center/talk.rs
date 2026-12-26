//! The conversation with the orchestrator, above its message box: questions get answers
//! here instead of starting work, and it says on its own when a task is sent or a worker
//! finishes. Collapsed, it shows the latest line; expanded, the whole thread.

use crate::words::words;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use bellona_components::motion;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::model::{ProposedTask, Snapshot, SourceKind, TalkFrom, TalkLine};
use orchestrator_core::runtime::DispatchRequest;
use orchestrator_core::talk;

use super::CommandCenter;
use crate::Screen;
use crate::components::{color, tip};

/// The most lines the thread keeps on screen.
const SHOWN: usize = 40;

impl CommandCenter {
    /// The conversation and the message box under it, for every input placement.
    pub(super) fn talk_and_input(
        &self,
        id: &'static str,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .gap_1p5()
            .when_some(self.talk_panel(id, s, theme, cx), |el, p| el.child(p))
            .child(self.input_row(id, s, theme, cx))
    }

    /// The dock's reply line: a status dot, "Orchestrator", its last reply in one line
    /// (three after a click) with no file paths, Open task, and the conversation's count.
    pub(super) fn reply_line(
        &self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let lines: Vec<&TalkLine> = s.talk.iter().filter(|l| talk::in_chat(l, None)).collect();
        let last = *lines.last()?;
        if self.talk_seen.replace(lines.len()) != lines.len() {
            self.talk_scroll.scroll_to_bottom();
        }
        // The newest thing it said, or the question still waiting for an answer.
        let line = lines
            .iter()
            .rev()
            .find(|l| l.from == TalkFrom::Orchestrator)
            .copied()
            .unwrap_or(last);
        let (state, tone) = super::chrome::orchestrator_state(s);
        let text = if line.pending && line.text.is_empty() {
            "Looking into it…".to_string()
        } else {
            orchestrator_core::text::plain(&hide_paths(&line.text))
        };
        let expanded = self.reply_expanded;
        let tasks = line.tasks.clone();
        Some(
            h_flex()
                .id("dock-reply")
                .px_3()
                .py(px(7.))
                .gap_2()
                .items_center()
                .cursor_pointer()
                .hover(|st| st.bg(theme.muted.opacity(0.4)))
                .press()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reply_expanded = !this.reply_expanded;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("dock-state")
                        .flex_none()
                        .size(px(7.))
                        .rounded_full()
                        .bg(color(tone, theme))
                        .tooltip(tip(format!("{} · {state}", words().captain))),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(words().captain),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .when(line.pending, |el| el.text_color(theme.muted_foreground))
                        .map(|el| {
                            if expanded {
                                el.line_clamp(3).text_ellipsis()
                            } else {
                                el.truncate()
                            }
                        })
                        .child(text),
                )
                .when(!tasks.is_empty(), |el| {
                    let n = tasks.len();
                    el.child(
                        Button::new("dock-start")
                            .sm()
                            .strong()
                            .primary()
                            .label(if n == 1 {
                                "Start it".to_string()
                            } else {
                                format!("Start these {n}")
                            })
                            .tooltip(format!(
                                "The {} hands each task to {}",
                                words().captain,
                                words().a_mate()
                            ))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_tasks(tasks.clone(), cx)
                            })),
                    )
                })
                .when_some(line.quest.clone(), |el, q| {
                    el.child(
                        Button::new("dock-quest")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Open task")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_quest(q.clone(), cx)),
                            ),
                    )
                })
                .child(
                    Button::new("dock-talk")
                        .sm()
                        .quiet()
                        .ghost()
                        .selected(self.talk_open)
                        .icon(IconName::MessageSquare)
                        .label(lines.len().to_string())
                        .tooltip(if self.talk_open {
                            "Hide the conversation"
                        } else {
                            "Your questions, its answers, and what it reported"
                        })
                        .cursor_pointer()
                        // On the map, the conversation opens in the Captain's drawer.
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.shown(cx) == super::Shown::Map {
                                this.show_drawer(
                                    super::Who::Captain,
                                    Some(super::drawer::DrawerTab::Chat),
                                    window,
                                    cx,
                                );
                            } else {
                                this.toggle_talk(cx)
                            }
                        })),
                ),
        )
    }

    /// The whole conversation, above the dock's reply line while it's open.
    pub(super) fn dock_conversation(
        &self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.talk_open {
            return None;
        }
        let lines: Vec<&TalkLine> = s.talk.iter().filter(|l| talk::in_chat(l, None)).collect();
        if lines.is_empty() {
            return None;
        }
        let start = lines.len().saturating_sub(SHOWN);
        Some(
            div().child(
                div()
                    .id("dock-talk-list")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .track_scroll(&self.talk_scroll)
                    .px_3()
                    .py_2()
                    .child(
                        v_flex().gap_2().children(
                            lines[start..]
                                .iter()
                                .map(|l| self.talk_line("dock", l, true, theme, cx)),
                        ),
                    ),
            ),
        )
    }

    /// Opens or closes the thread.
    pub(super) fn toggle_talk(&mut self, cx: &mut Context<Self>) {
        self.talk_open = !self.talk_open;
        if self.talk_open {
            self.talk_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Sends what's typed in a coordinator's chat: a question is answered there; anything
    /// else is a task for that coordinator, skipping the orchestrator's routing.
    pub(super) fn send_coordinator_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Coordinator(id) = self.screen() else {
            return;
        };
        let text = self.coord_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.message_coordinator(&id, text, cx) {
            self.coord_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Every message in a Mate's chat goes to that Mate, which decides what it means.
    pub(super) fn message_coordinator(
        &mut self,
        id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let request = DispatchRequest {
            text,
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        let id = id.to_string();
        let ok = self.run(cx, |rt| rt.ask_coordinator(&id, request));
        if ok {
            self.coord_scroll.scroll_to_bottom();
        }
        ok
    }

    /// The chat with coordinator `id` (the Coordinator view's right side): its answers, what
    /// its workers finished, and a box to ask it something or give it a task.
    pub(super) fn coordinator_chat(
        &self,
        id: &str,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let lines: Vec<&TalkLine> = s
            .talk
            .iter()
            .filter(|l| talk::in_chat(l, Some(id)))
            .collect();
        if self.coord_seen.replace(lines.len()) != lines.len() {
            self.coord_scroll.scroll_to_bottom();
        }
        let thinking = lines.last().is_some_and(|l| l.pending);
        let header = v_flex().px_3().py_2().gap_0p5().child(
            h_flex()
                .gap_2()
                .child(
                    // What the chat is for is the title's tooltip.
                    div()
                        .id("coord-chat-title")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(tip(format!(
                            "Ask about its work, or give it a task: it starts {}",
                            words().a_bot()
                        )))
                        .child(format!("Chat with {id}")),
                )
                .when(thinking, |el| {
                    el.child(div().id("coord-thinking").tooltip(tip("Thinking")).child(
                        motion::thinking_dots("coord-thinking-dots", theme.muted_foreground, cx),
                    ))
                }),
        );
        let body = if lines.is_empty() {
            let suggest = |n: usize, label: &str, cx: &mut Context<Self>| {
                let target = id.to_string();
                let label = label.to_string();
                Button::new(SharedString::from(format!("coord-suggest-{n}")))
                    .sm()
                    .label(label.clone())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.message_coordinator(&target, label.clone(), cx);
                    }))
            };
            v_flex()
                .flex_1()
                .p_3()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Nothing said yet. Try:"),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .items_start()
                        .child(suggest(0, "What are you working on?", cx))
                        .child(suggest(
                            1,
                            &format!("What did your last {} find?", words().bot),
                            cx,
                        ))
                        .child(suggest(2, "Which folders do you look after?", cx)),
                )
                .into_any_element()
        } else {
            div()
                .id(SharedString::from(format!("coord-chat-{id}")))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.coord_scroll)
                .child(
                    v_flex().gap_2().p_3().children(
                        lines
                            .iter()
                            .map(|l| self.talk_line("coord", l, true, theme, cx)),
                    ),
                )
                .into_any_element()
        };
        v_flex().size_full().child(header).child(body).child(
            div()
                .p_2()
                .child(Input::new(&self.coord_input).field_sm().small()),
        )
    }

    /// Asks the orchestrator what `coordinator` is doing and what its workers found.
    pub(super) fn ask_about(&mut self, coordinator: &str, cx: &mut Context<Self>) {
        let request = DispatchRequest {
            text: format!(
                "What is {coordinator} working on, and what did its {} find?",
                words().bots()
            ),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        if self.run(cx, |rt| rt.ask(request)) {
            self.talk_open = true;
            self.talk_scroll.scroll_to_bottom();
        }
    }

    /// Asks the Captain to start what was asked as work after all.
    pub(super) fn send_as_task(&mut self, text: String, cx: &mut Context<Self>) {
        let request = DispatchRequest {
            text: format!("Start this as a task: {text}"),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        if self.run(cx, |rt| rt.ask(request)) {
            self.talk_scroll.scroll_to_bottom();
        }
    }

    /// Hands out what discovery found: each task to the coordinator named for it, or to
    /// the orchestrator to place, as many as may run now. The rest stay offered.
    pub(super) fn start_tasks(&mut self, tasks: Vec<ProposedTask>, cx: &mut Context<Self>) {
        let (started, left) = self.hand_out(&tasks, cx);
        let toast = match (started, left) {
            (0, _) => return,
            (n, 0) => format!("Started {n} task{}", if n == 1 { "" } else { "s" }),
            (n, l) => format!("Started {n}; {l} left to start when there's room"),
        };
        self.show_toast(toast, cx);
    }

    /// Hands each task out in turn until one is refused: how many went, how many didn't.
    pub(super) fn hand_out(
        &mut self,
        tasks: &[ProposedTask],
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let mut started = 0;
        for t in tasks {
            let request = DispatchRequest {
                text: t.text.clone(),
                attachments: Vec::new(),
                source_kind: SourceKind::Text,
                picks: Default::default(),
            };
            // No Mate named for it: the Captain picks one, or makes one.
            let ok = self.run(cx, |rt| match &t.coordinator {
                Some(c) => rt.dispatch_to(c, request),
                None => rt.ask(DispatchRequest {
                    text: format!("Start this task: {}", request.text),
                    ..request
                }),
            });
            if !ok {
                break;
            }
            started += 1;
        }
        (started, tasks.len() - started)
    }

    fn talk_panel(
        &self,
        id: &'static str,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let lines: Vec<&TalkLine> = s.talk.iter().filter(|l| talk::in_chat(l, None)).collect();
        let last = *lines.last()?;
        // Follow new lines while the thread is open.
        if self.talk_seen.replace(lines.len()) != lines.len() {
            self.talk_scroll.scroll_to_bottom();
        }
        let header = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(words().captain),
            )
            .when(last.pending, |el| {
                el.child(div().id("talk-thinking").tooltip(tip("Thinking")).child(
                    motion::thinking_dots("talk-thinking-dots", theme.muted_foreground, cx),
                ))
            })
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("{id}-talk-toggle")))
                    .sm()
                    .quiet()
                    .ghost()
                    .label(if self.talk_open {
                        "Hide conversation".to_string()
                    } else {
                        format!("Conversation ({})", lines.len())
                    })
                    .tooltip("Your questions, its answers, and what it reported")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_talk(cx))),
            );
        let body = if self.talk_open {
            let start = lines.len().saturating_sub(SHOWN);
            div()
                .id(SharedString::from(format!("{id}-talk-list")))
                .max_h(px(300.))
                .overflow_y_scroll()
                .track_scroll(&self.talk_scroll)
                .child(
                    v_flex().gap_2().py_1().children(
                        lines[start..]
                            .iter()
                            .map(|l| self.talk_line(id, l, true, theme, cx)),
                    ),
                )
                .into_any_element()
        } else {
            // The newest thing it said, or the question still waiting for an answer.
            let line = lines
                .iter()
                .rev()
                .find(|l| l.from == TalkFrom::Orchestrator)
                .copied()
                .unwrap_or(last);
            self.talk_line(id, line, false, theme, cx)
                .into_any_element()
        };
        Some(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .rounded_xl()
                .bg(theme.muted.opacity(0.35))
                .child(header)
                .child(body),
        )
    }

    pub(super) fn talk_line(
        &self,
        id: &'static str,
        l: &TalkLine,
        full: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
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
            return h_flex().justify_end().child(
                // It shrinks to fit a narrow chat (a Mate's), and its text wraps.
                div()
                    .min_w_0()
                    .max_w(px(520.))
                    .px_2p5()
                    .py_1()
                    .rounded_lg()
                    .bg(theme.secondary)
                    .text_sm()
                    .child(l.text.clone()),
            );
        }
        let text = if l.pending && l.text.is_empty() {
            "Looking into it…".to_string()
        } else {
            l.text.clone()
        };
        // In the full view the proposed tasks are rows of their own (with the routing
        // rule as a tooltip), so their "• task → who" lines leave the text.
        let rows = full && !l.tasks.is_empty();
        let text = if rows {
            text.lines()
                .filter(|line| !line.starts_with("• "))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            text
        };
        let paragraphs: Vec<String> = if full {
            text.split("\n\n").map(str::to_string).collect()
        } else {
            vec![text.split("\n\n").next().unwrap_or_default().to_string()]
        };
        let key = format!("{id}-{}", l.id);
        let mut actions = h_flex().gap_1().flex_wrap();
        let mut any = false;
        if let Some(q) = l.quest.clone() {
            any = true;
            actions = actions.child(
                Button::new(SharedString::from(format!("{key}-quest")))
                    .sm()
                    .quiet()
                    .ghost()
                    .label("Open task")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.open_quest(q.clone(), cx))),
            );
        }
        if let Some((c, w)) = l.worker.clone() {
            any = true;
            actions = actions.child(
                Button::new(SharedString::from(format!("{key}-chat")))
                    .sm()
                    .quiet()
                    .ghost()
                    .label(format!("Open {w}'s chat"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_worker(c.clone(), w.clone(), cx)
                    })),
            );
        }
        if !l.tasks.is_empty() {
            any = true;
            let tasks = l.tasks.clone();
            let n = tasks.len();
            actions = actions.child(
                Button::new(SharedString::from(format!("{key}-start")))
                    .sm()
                    .strong()
                    .primary()
                    .label(if n == 1 {
                        "Start it".to_string()
                    } else {
                        format!("Start these {n} tasks")
                    })
                    .tooltip(format!(
                        "The {} hands each task to {}",
                        words().captain,
                        words().a_mate()
                    ))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.start_tasks(tasks.clone(), cx)),
                    ),
            );
        }
        // A Mate starts its Bots itself when asked, so its answers don't offer this.
        if let Some(asked) = l
            .asked
            .clone()
            .filter(|_| !l.pending && l.coordinator.is_none())
        {
            any = true;
            actions = actions.child(
                Button::new(SharedString::from(format!("{key}-task")))
                    .sm()
                    .quiet()
                    .ghost()
                    .label("Send as a task instead")
                    .tooltip(format!("Hand the question to {} as work", words().a_mate()))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.send_as_task(asked.clone(), cx)),
                    ),
            );
        }
        let body = if full {
            v_flex().child(
                gpui_kit::component::text::TextView::markdown(
                    SharedString::from(format!("{key}-md")),
                    paragraphs.join("\n\n"),
                )
                .selectable(true)
                .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx)),
            )
        } else {
            // One block, two lines at most, ending in "…" when there's more: the
            // conversation has the rest.
            let preview = paragraphs
                .first()
                .map(|p| {
                    orchestrator_core::text::plain(p)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            v_flex().child(
                div()
                    .w_full()
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(preview),
            )
        };
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                body.min_w_0()
                    .text_sm()
                    .when(l.pending, |el| el.text_color(theme.muted_foreground)),
            )
            .when(rows, |el| el.child(proposal_rows(&key, &l.tasks, theme)))
            .when(any, |el| el.child(actions))
    }
}

/// One row per proposed task: the task, then who it goes to. The routing rule that
/// picked the coordinator is the row's tooltip; the conditions are one muted sentence.
pub(super) fn proposal_rows(key: &str, tasks: &[ProposedTask], theme: &Theme) -> Div {
    let mut list = v_flex().w_full().gap_0p5().py_0p5();
    for (ix, t) in tasks.iter().enumerate() {
        let who = t
            .coordinator
            .clone()
            .unwrap_or_else(|| format!("the {} picks", words().captain));
        let rule = match (&t.coordinator, &t.reason) {
            (Some(c), Some(r)) => format!("Routing rule: {c}, because {r}"),
            (Some(c), None) => format!("Routing rule: {c} was picked when the task arrived"),
            (None, _) => {
                let w = words();
                format!(
                    "The {} picks {}, or makes one, when it starts",
                    w.captain,
                    w.a_mate()
                )
            }
        };
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("{key}-row-{ix}")))
                .gap_2()
                .items_center()
                .min_w_0()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .hover(|st| st.bg(theme.muted.opacity(0.4)))
                .tooltip(tip(rule))
                .child(
                    div()
                        .flex_none()
                        .size(px(5.))
                        .rounded_full()
                        .bg(theme.muted_foreground),
                )
                .child(div().flex_1().min_w_0().truncate().child(t.text.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("→ {who}")),
                ),
        );
    }
    list.child(
        div()
            .pt_0p5()
            .px_1p5()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("Nothing starts until you press Start."),
    )
}

/// The text with each file path cut to its last part: the dock's line never shows a path
/// (the conversation has the whole text).
fn hide_paths(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            let path = word.trim_end_matches(['.', ',', ';', ':', ')']);
            let tail = &word[path.len()..];
            let rooted = path.starts_with('/') || path.starts_with("~/");
            if rooted && path[1..].contains('/') {
                let name = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(path);
                format!("{name}{tail}")
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::hide_paths;

    #[test]
    fn cuts_paths_to_their_last_part() {
        assert_eq!(
            hide_paths("Its worker runs in the clone at /tmp/s8/acme-shop.\n\nMore"),
            "Its worker runs in the clone at acme-shop. More"
        );
        assert_eq!(hide_paths("see ~/code/app/ now"), "see app now");
        assert_eq!(hide_paths("a/b and / alone"), "a/b and / alone");
    }
}
