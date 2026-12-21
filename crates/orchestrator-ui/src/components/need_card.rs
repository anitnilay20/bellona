//! The waiting-item card (spec §5.5 compact, §6B full).
//!
//! - **Compact** (rail, strip): kind pill and age, who asked, the question, why it
//!   reached you, then the recommended option, the alternative and Reply….
//! - **Full** (Inbox): adds the `escalated via` pill, numbered option buttons with the
//!   recommendation pre-selected, what is blocked, and the footer (Always do this · Snooze
//!   1 h · Let the orchestrator decide · the kind's primary action).

use gpui_kit::component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Need, NeedKind, Snapshot, UnixSecs},
    text,
};

use super::{Gates, Handler, IndexHandler, pill, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NeedCardMode {
    #[default]
    Compact,
    Full,
}

#[derive(IntoElement)]
pub struct NeedCard {
    id: SharedString,
    mode: NeedCardMode,
    kind: NeedKind,
    path: String,
    question: String,
    /// The whole question when it runs past one line (a multi-line command).
    detail: Option<String>,
    why: String,
    age: String,
    escalated_via: Option<String>,
    options: Vec<String>,
    recommended: usize,
    blocked: Vec<String>,
    evidence: Vec<(String, Token)>,
    reply: Option<AnyElement>,
    focused: bool,
    picked: Option<usize>,
    always: bool,
    gates: Gates,
    on_click: Option<Handler>,
    on_answer: Option<IndexHandler>,
    on_pick: Option<IndexHandler>,
    on_send: Option<Handler>,
    on_reply: Option<Handler>,
    on_snooze: Option<Handler>,
    on_delegate: Option<Handler>,
    on_always: Option<Handler>,
}

impl NeedCard {
    pub fn new(s: &Snapshot, need: &Need, now: UnixSecs, mode: NeedCardMode, gates: Gates) -> Self {
        let age = text::need_age(need, now);
        Self {
            id: format!("need-{}", need.id).into(),
            mode,
            kind: need.kind,
            path: text::asker_path(need),
            question: text::question_title(&need.question),
            detail: text::question_detail(&need.question).map(str::to_string),
            why: text::why_line(s, need),
            age: match mode {
                NeedCardMode::Compact => age.rail_text(),
                NeedCardMode::Full => age.inbox_text(),
            },
            escalated_via: need.escalated_via.as_ref().map(|a| {
                a.id.clone()
                    .unwrap_or_else(|| format!("{:?}", a.kind).to_lowercase())
            }),
            options: need.options.clone(),
            recommended: need.recommended,
            blocked: need.blocked.clone(),
            evidence: Vec::new(),
            reply: None,
            focused: false,
            picked: None,
            always: false,
            gates,
            on_click: None,
            on_answer: None,
            on_pick: None,
            on_send: None,
            on_reply: None,
            on_snooze: None,
            on_delegate: None,
            on_always: None,
        }
    }

    /// The 2 px `foreground` ring of the card the keys act on.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// The option picked so far (else the recommendation).
    pub fn picked(mut self, picked: Option<usize>) -> Self {
        self.picked = picked;
        self
    }

    /// Full: the evidence pills (CI, review, budget, usage window…).
    pub fn evidence(mut self, pills: Vec<(String, Token)>) -> Self {
        self.evidence = pills;
        self
    }

    /// Full: the free-text field (an `Input`), in place of the "Reply…" placeholder.
    pub fn reply(mut self, field: impl IntoElement) -> Self {
        self.reply = Some(field.into_any_element());
        self
    }

    pub fn always(mut self, always: bool) -> Self {
        self.always = always;
        self
    }

    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }

    /// Compact: answer at once with an option.
    pub fn on_answer(mut self, f: IndexHandler) -> Self {
        self.on_answer = Some(f);
        self
    }

    /// Full: pick an option (sent with the primary button).
    pub fn on_pick(mut self, f: IndexHandler) -> Self {
        self.on_pick = Some(f);
        self
    }

    pub fn on_send(mut self, f: Handler) -> Self {
        self.on_send = Some(f);
        self
    }

    pub fn on_reply(mut self, f: Handler) -> Self {
        self.on_reply = Some(f);
        self
    }

    pub fn on_snooze(mut self, f: Handler) -> Self {
        self.on_snooze = Some(f);
        self
    }

    pub fn on_delegate(mut self, f: Handler) -> Self {
        self.on_delegate = Some(f);
        self
    }

    pub fn on_always(mut self, f: Handler) -> Self {
        self.on_always = Some(f);
        self
    }
}

fn button(id: &str, label: impl Into<SharedString>, f: Option<Handler>) -> Button {
    let b = Button::new(SharedString::from(id.to_string()))
        .xsmall()
        .label(label);
    match f {
        Some(f) => b.on_click(move |_, w, cx| f(w, cx)),
        None => b,
    }
}

impl RenderOnce for NeedCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let tone = derive::kind_tone(self.kind);
        let full = self.mode == NeedCardMode::Full;
        let chosen = self.picked.unwrap_or(self.recommended);
        let id = self.id.clone();
        let offer = self.kind.is_offer();

        let header = h_flex()
            .gap_2()
            .items_center()
            .min_w_0()
            .child(pill(self.kind.label(), tone, &theme))
            .when(!full, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .whitespace_nowrap()
                        .child(self.age.clone()),
                )
            })
            .when(full, |el| {
                el.child(path(&self.path, &theme))
                    .when_some(self.escalated_via.clone(), |el, via| {
                        el.child(pill(
                            format!("escalated via {via}"),
                            Token::MutedForeground,
                            &theme,
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.age.clone()),
                    )
            });

        let card = v_flex()
            .id(id.clone())
            .gap_1p5()
            .p_3()
            .rounded(px(13.))
            .bg(theme.background)
            .border_color(if self.focused {
                theme.foreground
            } else {
                theme.border
            })
            .map(|el| {
                if self.focused {
                    el.border_2()
                } else {
                    el.border_1()
                }
            })
            .when_some(self.on_click, |el, f| {
                el.cursor_pointer().on_click(move |_, w, cx| f(w, cx))
            })
            .child(header)
            .when(!full, |el| el.child(path(&self.path, &theme)))
            .child(
                div()
                    .text_size(if full { px(14.) } else { px(12.5) })
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!full, |el| el.truncate())
                    .child(self.question.clone()),
            )
            // The whole command, in a box that scrolls past a few lines.
            .when_some(self.detail.clone().filter(|_| full), |el, detail| {
                el.child(
                    div()
                        .id(SharedString::from(format!("{id}-detail")))
                        .max_h(px(132.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(theme.muted.opacity(0.5))
                        .border_1()
                        .border_color(theme.border)
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .whitespace_normal()
                        .children(detail.lines().map(|l| div().child(l.to_string()))),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if full {
                        format!("ⓘ {}", self.why)
                    } else {
                        self.why.clone()
                    }),
            );

        if !full {
            // The primary button is the picked option (the recommendation until 1–3).
            let alternative = (0..self.options.len()).find(|ix| *ix != chosen);
            let answer = self.on_answer.clone();
            return card.when(!self.options.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap_1()
                        .pt_1()
                        .flex_wrap()
                        .when_some(self.options.get(chosen), |el, rec| {
                            let f = answer.clone();
                            let rec_ix = chosen;
                            el.child(
                                button(&format!("{id}-rec"), rec.clone(), None)
                                    .primary()
                                    .when_some(f, |b, f| {
                                        b.on_click(move |_, w, cx| f(rec_ix, w, cx))
                                    }),
                            )
                        })
                        .when_some(alternative, |el, alt| {
                            let f = answer.clone();
                            el.child(
                                button(&format!("{id}-alt"), self.options[alt].clone(), None)
                                    .outline()
                                    .when_some(f, |b, f| b.on_click(move |_, w, cx| f(alt, w, cx))),
                            )
                        })
                        .when(!self.gates.calm && !offer, |el| {
                            el.child(
                                button(&format!("{id}-reply"), "Reply…", self.on_reply).ghost(),
                            )
                        }),
                )
            });
        }

        let pick = self.on_pick.clone();
        card.when(!self.evidence.is_empty(), |el| {
            el.child(
                h_flex().gap_1().flex_wrap().children(
                    self.evidence
                        .iter()
                        .map(|(text, tone)| pill(text.clone(), *tone, &theme)),
                ),
            )
        })
        .child(
            h_flex()
                .gap_1()
                .pt_1()
                .children(self.options.iter().enumerate().take(3).map(|(ix, option)| {
                    let f = pick.clone();
                    let mut label = format!("{}  {option}", ix + 1);
                    if ix == self.recommended {
                        label.push_str("  · recommended");
                    }
                    Button::new(SharedString::from(format!("{id}-opt-{ix}")))
                        .small()
                        .outline()
                        .selected(ix == chosen)
                        .label(label)
                        .when_some(f, |b, f| b.on_click(move |_, w, cx| f(ix, w, cx)))
                })),
        )
        .map(|el| match self.reply {
            _ if offer => el,
            Some(field) => el.child(field),
            None => el.child(
                div()
                    .id(SharedString::from(format!("{id}-reply-field")))
                    .h(px(34.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Reply in your own words… (r)")
                    .when_some(self.on_reply, |el, f| {
                        el.cursor_text().on_click(move |_, w, cx| f(w, cx))
                    }),
            ),
        })
        .when(!self.blocked.is_empty(), |el| {
            el.child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Blocked while this waits:")
                    .children(
                        self.blocked
                            .iter()
                            .map(|b| pill(b.clone(), Token::MutedForeground, &theme)),
                    ),
            )
        })
        .child(
            h_flex()
                .gap_2()
                .pt_1()
                .items_center()
                .when(!offer, |el| {
                    el.child(
                        Checkbox::new(SharedString::from(format!("{id}-always")))
                            .checked(self.always)
                            .label("Always do this, save as a project rule")
                            .when_some(self.on_always, |c, f| c.on_click(move |_, w, cx| f(w, cx))),
                    )
                })
                .child(div().flex_1())
                .child(button(&format!("{id}-snooze"), "Snooze 1 h", self.on_snooze).ghost())
                .when(!offer, |el| {
                    el.child(
                        button(
                            &format!("{id}-delegate"),
                            "Let the orchestrator decide",
                            self.on_delegate,
                        )
                        .ghost(),
                    )
                })
                .child(
                    button(
                        &format!("{id}-send"),
                        self.kind.primary_action(),
                        self.on_send,
                    )
                    .primary(),
                ),
        )
    }
}

fn path(text: &str, theme: &gpui_kit::component::Theme) -> Div {
    div()
        .min_w_0()
        .text_xs()
        .font_family(theme.mono_font_family.clone())
        .text_color(theme.muted_foreground)
        .truncate()
        .child(text.to_string())
}
