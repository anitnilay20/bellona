//! The agent chat panel that opens beside the Live feed: the agent's thread with
//! its messages and tool rows.

use super::*;
use crate::words::words;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl CommandCenter {
    /// The chat panel: the agent, its context, its thread and a message box.
    pub(super) fn live_panel(
        &self,
        s: &Snapshot,
        p: &Post,
        now: UnixSecs,
        alone: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let (glyph_el, name, mono, sub, full, note) = match p.source {
            Source::Worker => {
                let c = p.coordinator.clone().unwrap_or_default();
                let w = p.worker.clone().unwrap_or_default();
                let lines = self.live.lines.get(&(c.clone(), w.clone()));
                let took = lines
                    .and_then(|l| Some(l.last()?.at - l.first()?.at))
                    .unwrap_or(0);
                (
                    CoordinatorAvatar::new(c.clone(), px(26.)).into_any_element(),
                    w,
                    true,
                    format!(
                        "{c} › {} · {} updates · {}",
                        words().bot,
                        lines.map_or(0, Vec::len),
                        text::minutes(took)
                    ),
                    format!("Open {}", words().bot),
                    format!(
                        "You are stepping in below {c}; it sees this too. {} questions go to {c}, not to you.",
                        words().bot
                    ),
                )
            }
            Source::Coordinator => {
                let c = p.coordinator.clone().unwrap_or_default();
                (
                    glyph(IconName::ShieldCheck, identity(&c, theme), theme),
                    format!("{c} {}", words().mate),
                    false,
                    format!("{} › {c} · {}", project_name(s, &p.project), p.place),
                    "Open full".to_string(),
                    format!(
                        "{c} answers here and in its own chat; what it can't decide comes to your Inbox."
                    ),
                )
            }
            Source::Orchestrator => (
                glyph(IconName::Sparkles, theme.foreground, theme),
                words().captain,
                false,
                p.place.clone(),
                format!("Open {} chat", words().captain),
                format!(
                    "The {} answers and routes; {}' {} do the work.",
                    words().captain,
                    words().mates(),
                    words().bots()
                ),
            ),
        };
        let header = h_flex()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(glyph_el)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .when(mono, |el| el.font_family(theme.mono_font_family.clone()))
                                    .child(name),
                            )
                            .when(p.status != PostStatus::Said, |el| {
                                el.child(pill(p.status.label(), tone(p.status), theme))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(sub),
                    ),
            )
            .child({
                let post = p.clone();
                Button::new("live-full")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(IconName::Maximize)
                    .label(full)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.live_open_full(&post, cx)))
            })
            .child(
                Button::new("live-close")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.live.open = None;
                        cx.notify();
                    })),
            );
        let quest = p.quest.as_ref().and_then(|q| s.quest(q));
        let worktree = (p.source == Source::Worker)
            .then(|| {
                p.coordinator
                    .as_ref()
                    .and_then(|c| s.coordinator(c))
                    .and_then(|c| {
                        c.workers
                            .iter()
                            .find(|w| Some(&w.slug) == p.worker.as_ref())
                    })
                    .and_then(|w| w.worktree.clone())
            })
            .flatten();
        let context = h_flex()
            .px_3()
            .py_1p5()
            .gap_1p5()
            .flex_wrap()
            .items_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .when_some(quest, |el, q| {
                el.child(pill(q.title.clone(), Token::MutedForeground, theme))
            })
            .when_some(p.agent.clone(), |el, a| el.child(agent_pill(&a, theme)))
            .when_some(worktree, |el, wt| {
                el.child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .truncate()
                        .max_w(px(220.))
                        .child(posts::depath(&wt)),
                )
            })
            .child(if p.source == Source::Worker {
                format!("runs on {}", p.place)
            } else {
                p.place.split(" · ").next().unwrap_or_default().to_string()
            });
        let thread = self.live_thread(s, p, now, theme);
        let answers = p
            .need
            .clone()
            .filter(|_| !p.options.is_empty())
            .map(|need| {
                h_flex().px_3().pt_2().gap_1p5().flex_wrap().children(
                    p.options.iter().enumerate().map(|(i, o)| {
                        let need = need.clone();
                        let b = Button::new(SharedString::from(format!("live-answer-{i}")))
                            .sm()
                            .label(o.clone())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.live_answer(need.clone(), i, cx)
                            }));
                        if i == p.recommended {
                            b.primary()
                        } else {
                            b.outline()
                        }
                    }),
                )
            });
        // What the orchestrator offers to hand out (what discovery found): started here as
        // from its chat.
        let start =
            p.id.strip_prefix("t:")
                .and_then(|id| s.talk.iter().find(|l| l.id == id))
                .map(|l| l.tasks.clone())
                .filter(|t| !t.is_empty())
                .map(|tasks| {
                    let n = tasks.len();
                    let rows = super::super::talk::proposal_rows("live-proposal", &tasks, theme);
                    v_flex()
                        .px_3()
                        .pt_2()
                        .gap_1p5()
                        .items_start()
                        .child(rows)
                        .child(
                            Button::new("live-start-tasks")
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
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.start_tasks(tasks.clone(), cx)
                                })),
                        )
                });
        let captain = words().captain;
        let agent = p.agent.as_deref().map(text::agent_name).unwrap_or(&captain);
        let composer = v_flex()
            .p_3()
            .gap_1p5()
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.live.reply).field_sm().small()),
                    )
                    .child(pill(agent.to_string(), Token::MutedForeground, theme))
                    .child(
                        Button::new("live-send")
                            .sm()
                            .strong()
                            .primary()
                            .label("Send")
                            .tooltip("Send (Enter)")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.live_send(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note),
            );
        v_flex()
            .when(alone, |el| el.flex_1().min_w_0())
            .when(!alone, |el| el.w(px(PANEL)).flex_none())
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(header)
            .child(context)
            .child(
                div()
                    .id("live-thread")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(thread),
            )
            .children(answers)
            .children(start)
            .child(composer)
    }

    /// The thread in the panel: a worker's instruction, its updates as rows and its reply;
    /// a chat's messages as bubbles.
    pub(super) fn live_thread(&self, s: &Snapshot, p: &Post, now: UnixSecs, theme: &Theme) -> Div {
        let mut col = v_flex().p_3().gap_2();
        if p.source != Source::Worker {
            // Proposed tasks are rows of their own under the thread (routing rule as a
            // tooltip), so their "• task → who" lines leave the bubble.
            let rows =
                p.id.strip_prefix("t:")
                    .and_then(|id| s.talk.iter().find(|l| l.id == id))
                    .is_some_and(|l| !l.tasks.is_empty());
            for m in &p.messages {
                let text = if rows && !m.from_user {
                    m.text
                        .lines()
                        .filter(|line| !line.starts_with("• "))
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    m.text.clone()
                };
                col = col.child(bubble(&m.author, m.at, &text, m.from_user, theme));
            }
            return col.child(separator(
                &format!(
                    "{} {} shown · older ones in the full chat",
                    p.messages.len(),
                    if p.messages.len() == 1 {
                        "message"
                    } else {
                        "messages"
                    }
                ),
                theme,
            ));
        }
        let c = p.coordinator.clone().unwrap_or_default();
        let w = p.worker.clone().unwrap_or_default();
        let lines = self
            .live
            .lines
            .get(&(c.clone(), w.clone()))
            .cloned()
            .unwrap_or_default();
        let task = p
            .quest
            .as_ref()
            .and_then(|q| s.quest(q))
            .map(|q| q.title.clone())
            .unwrap_or_else(|| "Its task".into());
        let start = lines.first().map_or(p.started_at, |l| l.at);
        col = col.child(bubble(
            &format!("from {c} {}", words().mate),
            start,
            &task,
            true,
            theme,
        ));
        let reply = lines
            .iter()
            .rposition(|l| l.kind == WorkerLineKind::Finished)
            .filter(|&i| !lines[i].text.trim().is_empty());
        for (i, l) in lines.iter().enumerate() {
            match l.kind {
                WorkerLineKind::User | WorkerLineKind::Answer => {
                    col = col.child(bubble("You", l.at, &l.text, true, theme));
                }
                _ if Some(i) == reply => {}
                _ => col = col.child(tool_row(l, theme)),
            }
        }
        if let Some(i) = reply {
            col = col.child(bubble(&w, lines[i].at, &lines[i].text, false, theme));
        }
        let took = lines.last().map_or(now, |l| l.at) - start;
        col.child(separator(
            &format!("Worked for {}", text::minutes(took)),
            theme,
        ))
    }
}

/// A message: who and when, then what they said; the user's (and instructions to the
/// agent) on the right.
pub(super) fn bubble(author: &str, at: UnixSecs, body: &str, right: bool, theme: &Theme) -> Div {
    v_flex()
        .w_full()
        .gap_0p5()
        .when(right, |el| el.items_end())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{author} · {}", text::clock(at))),
        )
        .child(
            div()
                .max_w(px(420.))
                .px_2p5()
                .py_1p5()
                .rounded(px(10.))
                .text_sm()
                .bg(if right { theme.muted } else { theme.background })
                .border_1()
                .border_color(theme.border)
                .child({
                    // Markdown, so its links can be clicked: they open in Bellona's browser.
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (author, body).hash(&mut h);
                    gpui_kit::component::text::TextView::markdown(
                        SharedString::from(format!("live-bubble-{at}-{:x}", h.finish())),
                        // Each line its own, as written.
                        posts::depath(body).replace('\n', "  \n"),
                    )
                    .selectable(true)
                    .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx))
                }),
        )
}

/// One update in a worker's thread: when, and what it said; failures in red.
pub(super) fn tool_row(l: &WorkerLine, theme: &Theme) -> Div {
    let bad = matches!(
        l.kind,
        WorkerLineKind::Failed | WorkerLineKind::ChecksFailed
    );
    h_flex()
        .gap_2()
        .items_start()
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .text_size(px(10.5))
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(text::clock(l.at)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_clamp(4)
                .text_color(if bad {
                    color(Token::Bad, theme)
                } else {
                    theme.sidebar_foreground
                })
                .child(posts::depath(&text::plain(&l.text))),
        )
}
