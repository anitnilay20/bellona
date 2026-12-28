//! Transcript rows: the user's messages, the agent's markdown, thinking, tool cards
//! (commands and their output, diffs, file reads, subagents, todo lists), notes and turn
//! endings.

use bellona_components::Pressable;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::text::CodeBlock;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::chat_view::ChatView;
use crate::chat_core::tools::{self, ToolKind};
use crate::chat_core::transcript::{
    Entry, NoticeKind, ToolCall, ToolState, TurnEnd, parse_todos, strip_ansi,
};

/// Lines of output shown before "Show all".
const OUTPUT_LINES: usize = 12;
const DIFF_LINES: usize = 80;

pub(crate) fn kind_icon(kind: ToolKind) -> Lucide {
    match kind {
        ToolKind::Read => Lucide::FileText,
        ToolKind::Edit => Lucide::FilePen,
        ToolKind::Write => Lucide::FilePlus,
        ToolKind::Bash => Lucide::SquareTerminal,
        ToolKind::Search => Lucide::Search,
        ToolKind::Web => Lucide::Globe,
        ToolKind::Agent => Lucide::Bot,
        ToolKind::Todo => Lucide::ListTodo,
        ToolKind::Plan => Lucide::Map,
        ToolKind::Question => Lucide::MessageCircleQuestionMark,
        ToolKind::Mcp => Lucide::Plug,
        ToolKind::Other => Lucide::Wrench,
    }
}

/// A markdown block with copy buttons on code blocks.
pub(crate) fn markdown(id: impl Into<ElementId>, text: &str, streaming: bool) -> TextView {
    TextView::markdown(id, hard_breaks(text))
        .selectable(true)
        .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx))
        .stream_fade(streaming)
        .style(prose_style())
        .inline_code_style(inline_code_style())
        .code_block_actions(|block: &CodeBlock, _, _| {
            let code = block.code().to_string();
            let id = SharedString::from(format!("copy-code-{:x}", fxhash(&code)));
            Clipboard::new(id).value(code).tooltip("Copy")
        })
}

/// Body text size of the transcript.
pub(crate) const PROSE_SIZE: f32 = 12.;
/// Line height of the transcript, relative to the text size.
pub(crate) const PROSE_LEADING: f32 = 1.5;

/// Calm headings (a chat answer is not a document) and tighter paragraphs.
fn prose_style() -> TextViewStyle {
    TextViewStyle::default()
        .paragraph_gap(rems(0.55))
        .heading_font_size(|level, _| {
            px(match level {
                1 => 16.,
                2 => 14.5,
                3 => 13.,
                _ => PROSE_SIZE,
            })
        })
}

/// Smaller inline code on a faint tint that works in light and dark themes.
fn inline_code_style() -> StyleRefinement {
    StyleRefinement::default()
        .text_size(px(11.5))
        .bg(hsla(0., 0., 0.5, 0.1))
        .rounded(px(4.))
}

/// Keeps single line breaks as line breaks (as Claude Code's terminal shows them), outside
/// code: a line followed by another non-blank line gets a markdown hard break.
pub(crate) fn hard_breaks(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len() + lines.len() * 2);
    let mut fence: Option<&str> = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let marker = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m));
        match (fence, marker) {
            (None, Some(m)) => fence = Some(m),
            (Some(f), Some(m))
                if f == m
                    && trimmed
                        .trim_end()
                        .chars()
                        .all(|c| c == m.chars().next().unwrap()) =>
            {
                fence = None
            }
            _ => {}
        }
        out.push_str(line);
        if i + 1 < lines.len() {
            let next = lines[i + 1];
            let plain = fence.is_none()
                && marker.is_none()
                && !line.trim().is_empty()
                && !next.trim().is_empty();
            let code_like = line.starts_with("    ")
                || line.starts_with('\t')
                || next.trim_start().starts_with("```")
                || next.trim_start().starts_with("~~~");
            if plain && !code_like && !line.ends_with("  ") && !line.ends_with('\\') {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}

fn fxhash(s: &str) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl ChatView {
    /// One transcript row, in the centered column.
    pub(crate) fn render_row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = self.transcript.entries().get(ix).cloned() else {
            return div().into_any_element();
        };
        let last = ix + 1 == self.transcript.entries().len();
        let content = self.render_entry(&entry, ix, window, cx);
        h_flex()
            .w_full()
            .justify_center()
            .px_4()
            .when(last, |el| el.pb_4())
            .when(ix == 0, |el| el.pt_4())
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .text_size(px(PROSE_SIZE))
                    .line_height(relative(PROSE_LEADING))
                    .map(|el| match self.find_mark(ix) {
                        // The match shown, and the other matches.
                        Some(true) => el
                            .rounded_md()
                            .bg(cx.theme().warning.opacity(0.12))
                            .border_l_2()
                            .border_color(cx.theme().warning)
                            .pl_2(),
                        Some(false) => el.rounded_md().bg(cx.theme().warning.opacity(0.05)),
                        None => el,
                    })
                    .child(content),
            )
            .into_any_element()
    }

    fn render_entry(
        &mut self,
        entry: &Entry,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        match entry {
            Entry::User { text, images, .. } => self.render_user(text, *images, ix, cx),
            Entry::Text { text, streaming } => div()
                .py_1()
                .child(markdown(("md", ix), text, *streaming))
                .into_any_element(),
            Entry::Thinking { text, streaming } => {
                self.render_thinking(&format!("think-{ix}"), text, *streaming, cx)
            }
            Entry::Tool(tool) => div()
                .py_0p5()
                .child(self.render_tool(tool, false, window, cx))
                .into_any_element(),
            Entry::Notice { kind, text } => {
                let (icon, color) = match kind {
                    NoticeKind::Info => (Lucide::Info, theme.muted_foreground),
                    NoticeKind::Warning => (Lucide::TriangleAlert, theme.warning),
                    NoticeKind::Error => (Lucide::CircleAlert, theme.danger),
                };
                h_flex()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .text_xs()
                    .text_color(color)
                    .child(div().mt(px(3.)).size_3p5().flex_none().child(icon))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextView::markdown(("notice", ix), text.clone())
                                .selectable(true)
                                .on_link_click(|url, _, _, cx| {
                                    bellona_components::links::open(url, cx)
                                }),
                        ),
                    )
                    .into_any_element()
            }
            Entry::TurnEnd(end) => render_turn_end(end, &theme).into_any_element(),
        }
    }

    fn render_thinking(
        &mut self,
        key: &str,
        text: &str,
        streaming: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.is_open(key, false) && !text.is_empty();
        let label: AnyElement = if streaming {
            ShimmerText::new("Thinking…")
                .id(SharedString::from(format!("{key}-shimmer")))
                .into_any_element()
        } else {
            div().child("Thought").into_any_element()
        };
        let key_owned = key.to_string();
        v_flex()
            .py_0p5()
            .child(
                h_flex()
                    .id(SharedString::from(key.to_string()))
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .when(!text.is_empty(), |el| {
                        el.cursor_pointer()
                            .hover(|s| s.text_color(theme.foreground))
                    })
                    .child(div().size_3p5().child(Lucide::Brain))
                    .child(label)
                    .when(!text.is_empty(), |el| {
                        el.child(div().size_3().child(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        }))
                    })
                    .when(!text.is_empty(), |el| {
                        el.press().on_click(
                            cx.listener(move |this, _, _, cx| this.toggle(&key_owned, cx)),
                        )
                    }),
            )
            .when(open, |el| {
                el.child(
                    div()
                        .ml(px(7.))
                        .pl_3()
                        .border_l_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(markdown(
                            SharedString::from(format!("{key}-text")),
                            text,
                            streaming,
                        )),
                )
            })
            .into_any_element()
    }

    /// Whether a card starts open.
    fn opens_by_default(tool: &ToolCall) -> bool {
        match tool.name.as_str() {
            // While waiting, the permission card below shows the diff.
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                !matches!(tool.state, ToolState::Denied | ToolState::Waiting)
            }
            // While waiting, the plan / question card below shows them.
            "ExitPlanMode" | "AskUserQuestion" => tool.state != ToolState::Waiting,
            "TodoWrite" => true,
            "Task" | "Agent" => !tool.is_finished(),
            _ => tool.state == ToolState::Failed,
        }
    }

    pub(crate) fn render_tool(
        &mut self,
        tool: &ToolCall,
        nested: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let input = tool.input_or_partial();
        let mut summary = tools::summarize(
            &tool.name,
            &input,
            &self.cwd,
            matches!(tool.state, ToolState::Done | ToolState::Failed),
        );
        if matches!(
            tool.state,
            ToolState::Waiting | ToolState::Denied | ToolState::Interrupted
        ) && let Some(verb) = tools::base_verb(summary.kind)
        {
            summary.verb = verb.to_string();
        }
        let key = format!("tool-{}", tool.id);
        let open = self.is_open(&key, Self::opens_by_default(tool));
        let details = tool.output.as_ref().and_then(|o| o.details.as_ref());
        let diff = matches!(summary.kind, ToolKind::Edit | ToolKind::Write)
            .then(|| tools::file_diff(&tool.name, &input, details, &self.cwd))
            .flatten();
        let has_body = tool.output.is_some()
            || diff.is_some()
            || !tool.children.is_empty()
            || matches!(tool.name.as_str(), "TodoWrite" | "ExitPlanMode" | "Bash");

        let status: AnyElement = match tool.state {
            ToolState::Streaming | ToolState::Running => Spinner::new()
                .xsmall()
                .color(theme.muted_foreground)
                .into_any_element(),
            ToolState::Waiting => tag("Waiting for you", theme.warning),
            ToolState::Failed => div()
                .size_3p5()
                .text_color(theme.danger)
                .child(Lucide::CircleX)
                .into_any_element(),
            ToolState::Denied => tag("Denied", theme.danger),
            ToolState::Interrupted => tag("Interrupted", theme.warning),
            ToolState::Done => match &diff {
                Some(d) => {
                    let (added, removed) = tools::diff_stats(d);
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .child(div().text_color(theme.success).child(format!("+{added}")))
                        .child(div().text_color(theme.danger).child(format!("−{removed}")))
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
        };

        let subject: AnyElement = if summary.subject.is_empty() {
            div().into_any_element()
        } else if summary.subject_is_code {
            div()
                .min_w_0()
                .truncate()
                .px_1()
                .rounded_sm()
                .bg(theme.muted)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(one_line(&summary.subject, 160))
                .into_any_element()
        } else if let Some((path, line)) = self
            .file_links
            .then(|| super::host::tool_file(tool, &self.cwd))
            .flatten()
        {
            div()
                .id(SharedString::from(format!("{key}-file")))
                .test_support()
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .underline()
                .text_decoration_color(theme.muted_foreground.opacity(0.45))
                .hover(|s| s.text_decoration_color(theme.foreground))
                .tooltip({
                    let tip: SharedString = format!("Open {}", path.display()).into();
                    move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    }
                })
                .press()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_file(path.clone(), line, cx);
                }))
                .child(one_line(&summary.subject, 160))
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .child(one_line(&summary.subject, 160))
                .into_any_element()
        };

        let key_click = key.clone();
        let header = h_flex()
            .id(SharedString::from(key.clone()))
            .w_full()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .text_xs()
            .when(has_body, |el| {
                el.cursor_pointer().hover(|s| s.bg(theme.list_hover))
            })
            .child(
                div()
                    .size_3p5()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(kind_icon(summary.kind)),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(summary.verb.clone()),
            )
            .child(subject)
            .when_some(summary.detail.clone(), |el, d| {
                el.child(
                    div()
                        .flex_none()
                        .max_w(px(220.))
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(d),
                )
            })
            .child(div().flex_1())
            .child(status)
            .when(has_body, |el| {
                el.child(
                    div()
                        .size_3()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        }),
                )
            })
            .when(has_body, |el| {
                el.press()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key_click, cx)))
            });

        let body = (open && has_body)
            .then(|| self.render_tool_body(tool, &input, diff.as_deref(), &key, window, cx));
        v_flex()
            .w_full()
            .when(!nested, |el| {
                el.rounded_md()
                    .border_1()
                    .border_color(if tool.state == ToolState::Waiting {
                        theme.warning
                    } else {
                        theme.border
                    })
            })
            .child(header)
            .when_some(body, |el, body| el.child(div().px_2().pb_2().child(body)))
            .into_any_element()
    }

    fn render_tool_body(
        &mut self,
        tool: &ToolCall,
        input: &Value,
        diff: Option<&str>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let output = tool.output.as_ref();
        let output_text = output.map(|o| strip_ansi(&o.text)).unwrap_or_default();
        let failed = matches!(tool.state, ToolState::Failed | ToolState::Denied);
        let mut body = v_flex().gap_2();

        match tool.name.as_str() {
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" if diff.is_some() && !failed => {
                body = body.child(self.render_diff(diff.unwrap_or_default(), key, cx));
            }
            "Bash" => {
                let command = input.get("command").and_then(Value::as_str).unwrap_or("");
                let (stdout, stderr) =
                    tools::bash_output(&output_text, output.and_then(|o| o.details.as_ref()));
                let mut lines: Vec<(String, Option<Hsla>)> = command
                    .lines()
                    .enumerate()
                    .map(|(i, l)| {
                        (
                            format!("{} {l}", if i == 0 { "$" } else { " " }),
                            Some(theme.muted_foreground),
                        )
                    })
                    .collect();
                lines.extend(strip_ansi(&stdout).lines().map(|l| {
                    (
                        l.to_string(),
                        if failed { Some(theme.danger) } else { None },
                    )
                }));
                lines.extend(
                    strip_ansi(&stderr)
                        .lines()
                        .map(|l| (l.to_string(), Some(theme.danger))),
                );
                body = body.child(self.render_lines(
                    lines,
                    key,
                    OUTPUT_LINES + command.lines().count(),
                    cx,
                ));
            }
            "TodoWrite" => body = body.child(render_todos(&parse_todos(input), cx)),
            "ExitPlanMode" => {
                let plan = input.get("plan").and_then(Value::as_str).unwrap_or("");
                body = body.child(div().px_1().child(markdown(
                    SharedString::from(format!("{key}-plan")),
                    plan,
                    !tool.is_finished(),
                )));
            }
            "Task" | "Agent" => {
                let children = tool.children.clone();
                if !children.is_empty() {
                    let mut list = v_flex()
                        .gap_0p5()
                        .pl_3()
                        .border_l_1()
                        .border_color(theme.border)
                        .ml_1();
                    for (i, child) in children.iter().enumerate() {
                        list = list.child(self.render_child(
                            child,
                            &format!("{key}-c{i}"),
                            window,
                            cx,
                        ));
                    }
                    body = body.child(list);
                }
                if tool.is_finished() && !output_text.is_empty() {
                    body = body.child(div().px_1().text_xs().child(markdown(
                        SharedString::from(format!("{key}-out")),
                        &output_text,
                        false,
                    )));
                }
            }
            "AskUserQuestion" if !failed => {
                let answers = tools::question_answers(&output_text);
                if answers.is_empty() {
                    body = body.child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(output_text.clone()),
                    );
                }
                for (question, answer) in answers {
                    body = body.child(
                        v_flex()
                            .px_1()
                            .text_xs()
                            .child(div().text_color(theme.muted_foreground).child(question))
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .size_3p5()
                                            .text_color(theme.success)
                                            .child(Lucide::Check),
                                    )
                                    .child(answer),
                            ),
                    );
                }
            }
            "Read" if !failed => {
                let text = tools::strip_line_numbers(&output_text);
                let lines = text.lines().map(|l| (l.to_string(), None)).collect();
                body = body.child(self.render_lines(lines, key, OUTPUT_LINES, cx));
            }
            name => {
                // MCP and other tools: the arguments, then the result.
                if (tools::mcp_parts(name).is_some()
                    || matches!(
                        tools::summarize(name, input, &self.cwd, true).kind,
                        ToolKind::Other
                    ))
                    && input.as_object().is_some_and(|o| !o.is_empty())
                {
                    let pretty = serde_json::to_string_pretty(input).unwrap_or_default();
                    let lines = pretty
                        .lines()
                        .map(|l| (l.to_string(), Some(theme.muted_foreground)))
                        .collect();
                    body = body.child(self.render_lines(lines, &format!("{key}-input"), 8, cx));
                }
                if !output_text.is_empty() {
                    let color = failed.then_some(theme.danger);
                    let lines = output_text
                        .lines()
                        .map(|l| (l.to_string(), color))
                        .collect();
                    body = body.child(self.render_lines(lines, key, OUTPUT_LINES, cx));
                }
            }
        }
        if failed
            && matches!(
                tool.name.as_str(),
                "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "Read" | "TodoWrite"
            )
            && !output_text.is_empty()
        {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(one_line(&output_text, 400)),
            );
        }
        if let Some(o) = output
            && o.images > 0
        {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} image(s) returned", o.images)),
            );
        }
        body.into_any_element()
    }

    /// A subagent's step, compact.
    fn render_child(
        &mut self,
        entry: &Entry,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match entry {
            Entry::Tool(tool) => self.render_tool(tool, true, window, cx),
            Entry::Text { text, streaming } => div()
                .px_2()
                .text_xs()
                .child(markdown(
                    SharedString::from(format!("{key}-md")),
                    text,
                    *streaming,
                ))
                .into_any_element(),
            Entry::Thinking { text, streaming } => self.render_thinking(key, text, *streaming, cx),
            _ => div().into_any_element(),
        }
    }

    /// Monospace lines, cut to `limit` with a "Show all" toggle.
    fn render_lines(
        &mut self,
        lines: Vec<(String, Option<Hsla>)>,
        key: &str,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let all_key = format!("{key}-all");
        let show_all = self.is_open(&all_key, false);
        let total = lines.len();
        let shown = if show_all { total } else { total.min(limit) };
        let copy: String = lines
            .iter()
            .map(|(l, _)| l.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mut block = v_flex()
            .id(SharedString::from(format!("{key}-lines")))
            .w_full()
            .px_2()
            .py_1p5()
            .rounded_md()
            .bg(theme.muted.opacity(0.5))
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .overflow_x_scroll();
        for (line, color) in lines.into_iter().take(shown) {
            let line = if line.is_empty() {
                " ".to_string()
            } else {
                line.replace('\t', "    ")
            };
            block = block.child(
                div()
                    .whitespace_nowrap()
                    .when_some(color, |el, c| el.text_color(c))
                    .child(one_line(&line, 2000)),
            );
        }
        let toggle_key = all_key.clone();
        v_flex()
            .gap_1()
            .child(
                div().relative().child(block).child(
                    div().absolute().top_1().right_1().child(
                        Clipboard::new(SharedString::from(format!("{key}-copy")))
                            .value(copy)
                            .tooltip("Copy"),
                    ),
                ),
            )
            .when(total > limit, |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("{key}-more")))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme.foreground))
                        .child(if show_all {
                            "Show less".to_string()
                        } else {
                            format!("Show all {total} lines")
                        })
                        .press()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx))),
                )
            })
            .into_any_element()
    }

    /// A unified diff with line numbers and colored changes.
    pub(crate) fn render_diff(
        &mut self,
        patch: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let all_key = format!("{key}-all");
        let show_all = self.is_open(&all_key, false);
        let mut rows = Vec::new();
        let (mut old_no, mut new_no) = (0usize, 0usize);
        for line in patch.lines() {
            if line.starts_with("---") || line.starts_with("+++") {
                continue;
            }
            if let Some(rest) = line.strip_prefix("@@") {
                // @@ -a,b +c,d @@
                let mut parts = rest.split_whitespace();
                old_no = parts
                    .next()
                    .and_then(|p| p.trim_start_matches('-').split(',').next()?.parse().ok())
                    .unwrap_or(1);
                new_no = parts
                    .next()
                    .and_then(|p| p.trim_start_matches('+').split(',').next()?.parse().ok())
                    .unwrap_or(1);
                if !rows.is_empty() {
                    rows.push((None, None, "⋯".to_string(), 0i8));
                }
                continue;
            }
            let (kind, text) = match line.chars().next() {
                Some('+') => (1i8, &line[1..]),
                Some('-') => (-1, &line[1..]),
                Some(' ') => (0, &line[1..]),
                Some('\\') => continue,
                _ => (0, line),
            };
            let (o, n) = match kind {
                1 => (None, Some(new_no)),
                -1 => (Some(old_no), None),
                _ => (Some(old_no), Some(new_no)),
            };
            if kind <= 0 {
                old_no += 1;
            }
            if kind >= 0 {
                new_no += 1;
            }
            rows.push((o, n, text.replace('\t', "    "), kind));
        }
        let total = rows.len();
        let shown = if show_all {
            total
        } else {
            total.min(DIFF_LINES)
        };
        let added_bg = theme.success.opacity(0.14);
        let removed_bg = theme.danger.opacity(0.14);
        let mut block = v_flex()
            .id(SharedString::from(format!("{key}-diff")))
            .w_full()
            .py_1()
            .rounded_md()
            .bg(theme.muted.opacity(0.35))
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .overflow_x_scroll();
        let num = |n: Option<usize>| {
            div()
                .w(px(34.))
                .flex_none()
                .text_right()
                .pr_2()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        for (o, n, text, kind) in rows.into_iter().take(shown) {
            let sign = match kind {
                1 => "+",
                -1 => "-",
                _ => " ",
            };
            block = block.child(
                h_flex()
                    .min_w_full()
                    .when(kind == 1, |el| el.bg(added_bg))
                    .when(kind == -1, |el| el.bg(removed_bg))
                    .child(num(o))
                    .child(num(n))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(sign),
                    )
                    .child(div().whitespace_nowrap().pr_2().child(if text.is_empty() {
                        " ".to_string()
                    } else {
                        one_line(&text, 2000)
                    })),
            );
        }
        let toggle_key = all_key.clone();
        v_flex()
            .gap_1()
            .child(block)
            .when(total > DIFF_LINES, |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("{key}-more")))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .child(if show_all {
                            "Show less".to_string()
                        } else {
                            format!("Show all {total} lines")
                        })
                        .pressable()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx))),
                )
            })
            .into_any_element()
    }
}

pub(crate) fn render_todos(todos: &[crate::chat_core::transcript::Todo], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut list = v_flex().gap_0p5().px_1();
    for todo in todos {
        let (icon, color, strike) = match todo.status.as_str() {
            "completed" => (Lucide::CircleCheck, theme.success, true),
            "in_progress" => (Lucide::CircleDot, theme.primary, false),
            _ => (Lucide::Circle, theme.muted_foreground, false),
        };
        let text = if todo.status == "in_progress" {
            todo.active_form
                .clone()
                .unwrap_or_else(|| todo.content.clone())
        } else {
            todo.content.clone()
        };
        list = list.child(
            h_flex()
                .gap_2()
                .text_xs()
                .child(div().size_3p5().flex_none().text_color(color).child(icon))
                .child(
                    div()
                        .when(strike, |el| {
                            el.line_through().text_color(theme.muted_foreground)
                        })
                        .when(todo.status == "in_progress", |el| {
                            el.font_weight(FontWeight::MEDIUM)
                        })
                        .child(text),
                ),
        );
    }
    list.into_any_element()
}

fn render_turn_end(end: &TurnEnd, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    let mut parts = Vec::new();
    if end.interrupted {
        parts.push("Interrupted".to_string());
    }
    if end.duration_ms > 0 {
        parts.push(format!(
            "Worked for {}",
            format_duration(end.duration_ms / 1000)
        ));
    }
    if end.cost_usd > 0.0 {
        parts.push(format_cost(end.cost_usd));
    }
    h_flex()
        .py_2()
        .gap_2()
        .text_xs()
        .text_color(if end.interrupted {
            theme.warning
        } else {
            theme.muted_foreground.opacity(0.8)
        })
        .child(div().h(px(1.)).flex_1().bg(theme.border.opacity(0.6)))
        .child(parts.join(" · "))
        .child(div().h(px(1.)).flex_1().bg(theme.border.opacity(0.6)))
}

/// `$0.42`, or `<$0.01` for a fraction of a cent.
pub(crate) fn format_cost(usd: f64) -> String {
    if usd < 0.005 {
        "<$0.01".to_string()
    } else {
        format!("${usd:.2}")
    }
}

pub(crate) fn format_duration(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, (secs % 3600) / 60),
    }
}

fn tag(text: &str, color: Hsla) -> AnyElement {
    div()
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .text_color(color)
        .bg(color.opacity(0.12))
        .child(text.to_string())
        .into_any_element()
}

/// The first line, cut to `max` characters.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("");
    let more = text.lines().nth(1).is_some();
    if line.chars().count() > max {
        let mut s: String = line.chars().take(max).collect();
        s.push('…');
        s
    } else if more && max < 400 {
        format!("{line} …")
    } else {
        line.to_string()
    }
}
