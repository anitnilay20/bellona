//! What the agent asks: permission requests and the question form.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl ChatView {
    /// The first waiting permission request, question or plan.
    pub(super) fn render_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pending = self.transcript.pending().first().cloned()?;
        let count = self.transcript.pending().len();
        let agent = self.agent_name();
        let theme = cx.theme().clone();
        let request = &pending.request;
        let input = &request.input;
        let card = v_flex()
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning)
            .bg(theme.popover)
            .text_sm();
        let counter = (count > 1).then(|| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("1 of {count}"))
        });

        if request.tool_name == "AskUserQuestion" {
            return Some(self.render_questions(&pending, counter, window, cx));
        }

        if request.tool_name == "ExitPlanMode" {
            let plan = input
                .get("plan")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            return Some(
                card.child(
                    h_flex()
                        .gap_2()
                        .child(div().size_4().text_color(theme.warning).child(Lucide::Map))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Ready to code? Here's Claude's plan"),
                        )
                        .child(div().flex_1())
                        .children(counter),
                )
                .child(
                    div()
                        .id("plan")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .child(markdown("plan-card", &plan, false)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    "For changes, type feedback below, then Keep planning (Esc).",
                                ),
                        )
                        .child(
                            Button::new("plan-no")
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Keep planning")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_request(false, false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("plan-ask")
                                .sm()
                                .label("Approve, ask before edits")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.approve_plan("default", window, cx)
                                })),
                        )
                        .child(
                            Button::new("plan-yes")
                                .sm()
                                .strong()
                                .primary()
                                .label("Approve, accept edits")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.approve_plan("acceptEdits", window, cx)
                                })),
                        ),
                )
                .into_any_element(),
            );
        }

        let summary = tools::summarize(&request.tool_name, input, &self.cwd, false);
        let title = match summary.kind {
            tools::ToolKind::Bash => format!("Allow {agent} to run this command?"),
            tools::ToolKind::Edit => format!("Allow {agent} to edit {}?", summary.subject),
            tools::ToolKind::Write => format!("Allow {agent} to write {}?", summary.subject),
            tools::ToolKind::Web => format!("Allow {agent} to fetch {}?", summary.subject),
            tools::ToolKind::Mcp => format!(
                "Allow {agent} to use {} ({})?",
                summary.verb,
                summary.detail.clone().unwrap_or_default()
            ),
            _ => format!(
                "Allow {agent} to use {}?",
                request
                    .display_name
                    .clone()
                    .unwrap_or_else(|| request.tool_name.clone())
            ),
        };
        let mut card = card.child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .size_4()
                        .text_color(theme.warning)
                        .child(Lucide::ShieldAlert),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_1())
                .children(counter),
        );
        if let Some(d) = &request.description
            && summary.kind != tools::ToolKind::Edit
        {
            card = card.child(div().text_color(theme.muted_foreground).child(d.clone()));
        }
        match summary.kind {
            tools::ToolKind::Bash => {
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                card = card.child(
                    div()
                        .id("request-command")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_1p5()
                        .rounded_md()
                        .bg(theme.muted.opacity(0.5))
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(command),
                );
            }
            tools::ToolKind::Edit | tools::ToolKind::Write => {
                if let Some(diff) = tools::file_diff(&request.tool_name, input, None, &self.cwd) {
                    card = card.child(
                        div()
                            .id("request-diff")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .child(self.render_diff(&diff, "request", cx)),
                    );
                }
            }
            _ => {
                if input.as_object().is_some_and(|o| !o.is_empty())
                    && !matches!(summary.kind, tools::ToolKind::Web)
                {
                    card = card.child(
                        div()
                            .id("request-input")
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .bg(theme.muted.opacity(0.5))
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .child(serde_json::to_string_pretty(input).unwrap_or_default()),
                    );
                }
            }
        }
        if let Some(reason) = &request.reason {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(reason.clone()),
            );
        }
        let always = always_label(&request.suggestions);
        Some(
            card.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("To deny with instructions, type them below first."),
                    )
                    .child(
                        Button::new("deny")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Deny  Esc")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.answer_request(false, false, window, cx)
                            })),
                    )
                    .when_some(always, |el, label| {
                        el.child(
                            Button::new("always")
                                .sm()
                                .label(super::super::entries::one_line(&label, 36))
                                .tooltip(format!("{label} ({})", cmd("⇧↵")))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_request(true, true, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("allow")
                            .sm()
                            .strong()
                            .primary()
                            .label(format!("Allow  {}", cmd("↵")))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.answer_request(true, false, window, cx)
                            })),
                    ),
            )
            .into_any_element(),
        )
    }

    /// An AskUserQuestion card: one question at a time, each with its options and a box
    /// for an answer of your own; Back / Next move between questions, Submit sends.
    pub(super) fn render_questions(
        &mut self,
        pending: &crate::chat_core::transcript::PendingPermission,
        counter: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = pending.request_id.clone();
        let questions = ChatView::questions(&pending.request.input);
        let count = questions.len().max(1);
        let boxes = self.other_boxes(&id, &questions, window, cx);
        let step = self
            .question_step
            .get(&id)
            .copied()
            .unwrap_or(0)
            .min(count - 1);
        let picks = self.answers.get(&id).cloned().unwrap_or_default();
        let answers = self.collect_answers(&id, &pending.request.input, cx);
        let answered = |qi: usize| {
            questions
                .get(qi)
                .and_then(|q| q.get("question")?.as_str())
                .is_some_and(|q| answers.contains_key(q))
        };

        let mut card = v_flex()
            .id("question-card")
            .p_3()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning)
            .bg(theme.popover)
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .size_4()
                            .text_color(theme.warning)
                            .child(Lucide::MessageCircleQuestionMark),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(if count > 1 {
                        format!("Claude has {count} questions")
                    } else {
                        "Claude has a question".to_string()
                    }))
                    .child(div().flex_1())
                    .when(count > 1, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} of {count}", step + 1)),
                        )
                    })
                    .children(counter),
            );

        // Steps: one chip per question, named by its header; click to jump.
        if count > 1 {
            let mut steps = h_flex().gap_1().flex_wrap();
            for (qi, q) in questions.iter().enumerate() {
                let header = q
                    .get("header")
                    .and_then(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Question {}", qi + 1));
                let current = qi == step;
                let done = answered(qi);
                steps = steps.child(
                    h_flex()
                        .id(("question-step", qi))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(header.clone())
                        .aria_selected(current)
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .text_xs()
                        .cursor_pointer()
                        .border_1()
                        .when(current, |el| {
                            el.border_color(theme.primary)
                                .text_color(theme.foreground)
                                .bg(theme.primary.opacity(0.08))
                        })
                        .when(!current, |el| {
                            el.border_color(theme.border)
                                .text_color(theme.muted_foreground)
                                .hover(|s| s.text_color(theme.foreground))
                        })
                        .child(
                            div()
                                .size_3()
                                .flex_none()
                                .when(done, |el| el.text_color(theme.success))
                                .child(if done {
                                    Lucide::CircleCheck
                                } else {
                                    Lucide::Circle
                                }),
                        )
                        .child(header)
                        .press()
                        .on_click(cx.listener(move |this, _, _, cx| this.question_go(qi, cx))),
                );
            }
            card = card.child(steps);
        }

        if let Some(q) = questions.get(step) {
            let multi = q
                .get("multiSelect")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut options = v_flex().gap_1();
            for (oi, o) in q
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let label = o
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let description = o
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let selected = picks.get(step).is_some_and(|p| p.contains(&oi));
                let icon = match (multi, selected) {
                    (true, true) => Lucide::SquareCheck,
                    (true, false) => Lucide::Square,
                    (false, true) => Lucide::CircleDot,
                    (false, false) => Lucide::Circle,
                };
                let rid = id.clone();
                options = options.child(
                    h_flex()
                        .id(SharedString::from(format!("q{step}-o{oi}")))
                        .test_support()
                        .role(if multi {
                            Role::CheckBox
                        } else {
                            Role::RadioButton
                        })
                        .aria_label(label.clone())
                        .aria_toggled(if selected {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .gap_2p5()
                        .items_start()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.border_color(theme.primary)
                                .bg(theme.primary.opacity(0.06))
                        })
                        .when(!selected, |el| {
                            el.border_color(theme.border)
                                .hover(|s| s.bg(theme.muted.opacity(0.5)))
                        })
                        .child(
                            div()
                                .mt(px(2.))
                                .size_4()
                                .flex_none()
                                .text_color(if selected {
                                    theme.primary
                                } else {
                                    theme.muted_foreground
                                })
                                .child(icon),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap_0p5()
                                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                                .when(!description.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(description),
                                    )
                                }),
                        )
                        .press()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_option(&rid, step, oi, multi, window, cx)
                        })),
                );
            }
            card = card
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div().text_base().font_weight(FontWeight::MEDIUM).child(
                                q.get("question")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            ),
                        )
                        .when(multi, |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Pick any that apply"),
                            )
                        }),
                )
                .child(options)
                .children(boxes.get(step).map(|other| {
                    Input::new(other)
                        .field()
                        .prefix(
                            div()
                                .size_3p5()
                                .text_color(theme.muted_foreground)
                                .child(Lucide::PenLine),
                        )
                        .into_any_element()
                }));
        }

        let last = step + 1 >= count;
        let any = !answers.is_empty();
        card.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if last {
                            "Enter in the box submits."
                        } else {
                            "Enter in the box goes to the next question."
                        }),
                )
                .child(
                    Button::new("q-skip")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Skip")
                        .tooltip("Answer none of these")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.answer_request(false, false, window, cx)
                        })),
                )
                .when(step > 0, |el| {
                    el.child(
                        Button::new("q-back")
                            .sm()
                            .icon(Lucide::ChevronLeft)
                            .label("Back")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.question_go(step - 1, cx)),
                            ),
                    )
                })
                .when(!last, |el| {
                    el.child(
                        Button::new("q-next")
                            .sm()
                            .strong()
                            .primary()
                            .label("Next")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.question_next(window, cx)),
                            ),
                    )
                })
                .when(last, |el| {
                    el.child(
                        Button::new("q-submit")
                            .sm()
                            .strong()
                            .primary()
                            .label("Submit")
                            .disabled(!any)
                            .tooltip(if any {
                                "Send your answers"
                            } else {
                                "Answer at least one question"
                            })
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.submit_answers(window, cx)),
                            ),
                    )
                }),
        )
        .into_any_element()
    }
}

/// A label for "always allow", from what Claude Code suggests.
pub(super) fn always_label(suggestions: &[Value]) -> Option<String> {
    let first = suggestions.first()?;
    match first.get("type").and_then(Value::as_str) {
        Some("setMode") if first.get("mode").and_then(Value::as_str) == Some("acceptEdits") => {
            Some("Allow all edits this session".into())
        }
        Some("addRules") => {
            let rule = first.pointer("/rules/0")?;
            let tool = rule.get("toolName").and_then(Value::as_str).unwrap_or("");
            match rule.get("ruleContent").and_then(Value::as_str) {
                Some(content) => Some(format!("Always allow {tool}({content})")),
                None => Some(format!("Always allow {tool}")),
            }
        }
        Some("addDirectories") => Some("Allow this folder".into()),
        _ => Some("Always allow".into()),
    }
}
