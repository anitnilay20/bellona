//! The waiting-item card (spec §5.5 compact, §6B full).
//!
//! - **Compact** (rail, strip): kind pill and age, who asked, the question, why it
//!   reached you, then the recommended option, the alternative and Reply….
//! - **Full** (Inbox): only the focused card opens; the others are one line (kind, path,
//!   question, age). The open card adds who it was escalated via, numbered option buttons
//!   (a click sends it; the recommendation is marked), the reply field (with its own
//!   Send), what is blocked, and the footer: Always do this, the kind's primary action
//!   only when there's nothing to pick, and one ⋯ menu (Snooze 1 h, Let the orchestrator
//!   decide). The top card has a 3 px yellow inset on its left edge.
//! - **Floating** (calm Command Center, over the canvas): kind pill · `coordinator · age`
//!   · Inbox, the short mono path (the whole one on hover), the question in two lines, the
//!   reason only after "Why me?", the answers, then Why me? · `+n more` · ⋯ (Snooze,
//!   Delegate, Keyboard shortcuts).

use bellona_components::DesignButton as _;
use std::rc::Rc;

use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Need, NeedKind, Snapshot, UnixSecs},
    text,
};

use super::{Gates, Handler, IndexHandler, color, pill, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NeedCardMode {
    #[default]
    Compact,
    Full,
    Floating,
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
    top: bool,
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
    coordinator: String,
    short_path: String,
    why_open: bool,
    keys_open: bool,
    more: usize,
    on_inbox: Option<Handler>,
    on_why: Option<Handler>,
    on_keys: Option<Handler>,
    on_more: Option<Handler>,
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
                NeedCardMode::Compact | NeedCardMode::Floating => age.rail_text(),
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
            top: false,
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
            coordinator: need.asker.coordinator.clone(),
            short_path: [
                Some(need.asker.coordinator.as_str()),
                need.asker.worker.as_deref(),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" › "),
            why_open: false,
            keys_open: false,
            more: 0,
            on_inbox: None,
            on_why: None,
            on_keys: None,
            on_more: None,
        }
    }

    /// Floating: the reason shows (after "Why me?").
    pub fn why_open(mut self, open: bool) -> Self {
        self.why_open = open;
        self
    }

    /// Floating: the keyboard legend shows (after `?`).
    pub fn keys_open(mut self, open: bool) -> Self {
        self.keys_open = open;
        self
    }

    /// Floating: how many more wait behind this card (`+n more`, from 2).
    pub fn more(mut self, more: usize) -> Self {
        self.more = more;
        self
    }

    pub fn on_inbox(mut self, f: Handler) -> Self {
        self.on_inbox = Some(f);
        self
    }

    pub fn on_why(mut self, f: Handler) -> Self {
        self.on_why = Some(f);
        self
    }

    pub fn on_keys(mut self, f: Handler) -> Self {
        self.on_keys = Some(f);
        self
    }

    pub fn on_more(mut self, f: Handler) -> Self {
        self.on_more = Some(f);
        self
    }

    /// The card the keys act on: a 2 px `accent-text` ring (and, in the Inbox, the only
    /// open card).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Full: the first card in the list, marked by a 3 px yellow inset on its left edge.
    pub fn top(mut self, top: bool) -> Self {
        self.top = top;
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

/// Labels longer than this get their full text in a tooltip (the button cuts them short
/// to fit the card).
const LONG_LABEL: usize = 28;

/// An option button no wider than its card: a long label ends in "…", whole on hover.
fn option_button(id: SharedString, label: impl Into<SharedString>) -> Button {
    let label: SharedString = label.into();
    let long = label.chars().count() > LONG_LABEL;
    Button::new(id)
        .md()
        .cursor_pointer()
        .max_w_full()
        .min_w_0()
        .label(label.clone())
        .when(long, |b| b.tooltip(label))
}

fn button(id: &str, label: impl Into<SharedString>, f: Option<Handler>) -> Button {
    let b = option_button(SharedString::from(id.to_string()), label).xsmall();
    match f {
        Some(f) => b.on_click(move |_, w, cx| f(w, cx)),
        None => b,
    }
}

/// One ⋯ menu for a card's secondary actions: (label, action, destructive).
fn more_menu(id: SharedString, items: Vec<(SharedString, Handler, bool)>) -> Popover {
    let items = Rc::new(items);
    Popover::new(id.clone())
        .p(px(4.))
        .anchor(Anchor::BottomRight)
        .trigger(
            Button::new(SharedString::from(format!("{id}-trigger")))
                .icon_sm()
                .dim()
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip("More")
                .cursor_pointer(),
        )
        .content(bellona_components::motion::menu_content(
            "menu-in",
            true,
            move |_, _, cx| {
                let popover = cx.entity();
                let theme = theme(cx);
                v_flex()
                    .min_w(px(220.))
                    .children(items.iter().enumerate().map(|(ix, (label, f, bad))| {
                        let f = f.clone();
                        let popover = popover.clone();
                        ListItem::new(SharedString::from(format!("more-{ix}")))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                f(window, cx);
                            })
                            .child(
                                div()
                                    .text_sm()
                                    .when(*bad, |el| el.text_color(color(Token::Bad, &theme)))
                                    .child(label.clone()),
                            )
                    }))
            },
        ))
}

impl RenderOnce for NeedCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.mode == NeedCardMode::Floating {
            self.floating(cx).into_any_element()
        } else {
            self.standard(cx).into_any_element()
        }
    }
}

impl NeedCard {
    /// Compact (rail, strip) and Full (Inbox).
    fn standard(self, cx: &mut App) -> Stateful<Div> {
        let theme = theme(cx);
        let tone = derive::kind_tone(self.kind);
        let full = self.mode == NeedCardMode::Full;
        if full && !self.focused {
            return self.collapsed(cx);
        }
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
                        el.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("via {via}")),
                        )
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

        let warn = color(Token::Warn, &theme);
        let card = v_flex()
            .id(id.clone())
            .relative()
            .gap_1p5()
            .p_3()
            .rounded(px(12.))
            .bg(theme.sidebar)
            .border_2()
            .border_color(if self.focused {
                theme.ring
            } else {
                theme.ring.opacity(0.)
            })
            .when_some(self.on_click, |el, f| {
                el.cursor_pointer().on_click(move |_, w, cx| f(w, cx))
            })
            .when(self.top && full, |el| el.child(top_inset(warn)))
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
                        .bg(theme.secondary)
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
                .flex_wrap()
                // Every option; 1–3 pick the first three from the keyboard.
                .children(self.options.iter().enumerate().map(|(ix, option)| {
                    let f = pick.clone();
                    let mut label = if ix < 3 {
                        format!("{}  {option}", ix + 1)
                    } else {
                        option.clone()
                    };
                    if ix == self.recommended {
                        label.push_str("  · recommended");
                    }
                    option_button(SharedString::from(format!("{id}-opt-{ix}")), label)
                        .small()
                        .outline()
                        .selected(ix == chosen)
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
                    .border_color(theme.input)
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
                    .child(format!(
                        "Blocked while this waits: {}",
                        self.blocked.join(" · ")
                    )),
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
                            .cursor_pointer()
                            .when_some(self.on_always, |c, f| c.on_click(move |_, w, cx| f(w, cx))),
                    )
                })
                .child(div().flex_1())
                .map(|el| {
                    // Snooze and Let the orchestrator decide live in the card's ⋯ menu.
                    let mut items: Vec<(SharedString, Handler, bool)> = Vec::new();
                    if let Some(f) = self.on_snooze.clone() {
                        items.push(("Snooze 1 h".into(), f, false));
                    }
                    if let Some(f) = self.on_delegate.clone().filter(|_| !offer) {
                        items.push((
                            format!("Let the {} decide", crate::words::words().captain).into(),
                            f,
                            false,
                        ));
                    }
                    if items.is_empty() {
                        el
                    } else {
                        el.child(more_menu(SharedString::from(format!("{id}-more")), items))
                    }
                })
                // Clicking an option sends it, and the reply has its own Send: the footer's
                // button is only for an item with nothing to pick.
                .when(self.options.is_empty(), |el| {
                    el.child(
                        button(
                            &format!("{id}-send"),
                            self.kind.primary_action(),
                            self.on_send,
                        )
                        .primary(),
                    )
                }),
        )
    }
}

impl NeedCard {
    /// Full, not focused: one line (kind, path, question, age); a click focuses it.
    fn collapsed(self, cx: &mut App) -> Stateful<Div> {
        let theme = theme(cx);
        let tone = color(derive::kind_tone(self.kind), &theme);
        let warn = color(Token::Warn, &theme);
        h_flex()
            .id(self.id.clone())
            .relative()
            .w_full()
            .h(px(40.))
            .px_3()
            .gap_2()
            .items_center()
            .rounded(px(12.))
            .bg(theme.sidebar)
            .text_sm()
            .when_some(self.on_click, |el, f| {
                el.pressable().on_click(move |_, w, cx| f(w, cx))
            })
            .when(self.top, |el| el.child(top_inset(warn)))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(tone))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.kind.label()),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(200.))
                    .child(path(&self.path, &theme)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.question.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.age.clone()),
            )
    }

    /// Floating, over the canvas: one level of card, no boxes inside it.
    fn floating(self, cx: &mut App) -> Stateful<Div> {
        let theme = theme(cx);
        let tone = derive::kind_tone(self.kind);
        let chosen = self.picked.unwrap_or(self.recommended);
        let id = self.id.clone();
        let offer = self.kind.is_offer();
        let alternative = (0..self.options.len()).find(|ix| *ix != chosen);
        let answer = self.on_answer.clone();
        let ghost = |key: &str, label: &str, f: Option<Handler>| {
            button(&format!("{id}-{key}"), label.to_string(), f).ghost()
        };
        let keys = if offer {
            "j/k move · 1–2 pick · ⏎ send · s snooze"
        } else {
            "j/k move · 1–3 pick · ⏎ send · s snooze · d delegate · a always"
        };
        v_flex()
            .id(id.clone())
            .w_full()
            .gap_1p5()
            .p_3()
            .rounded(px(16.))
            .bg(theme.sidebar)
            .border_1()
            .border_color(if self.focused {
                theme.ring
            } else {
                theme.border
            })
            .shadow_lg()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .child(pill(self.kind.label(), tone, &theme))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {}", self.coordinator, self.age)),
                    )
                    .child(div().flex_1())
                    .child(ghost("inbox", "Inbox", self.on_inbox.or(self.on_click))),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-path")))
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .tooltip({
                        let full = SharedString::from(self.path.clone());
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                .build(window, cx)
                        }
                    })
                    .child(self.short_path.clone()),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.question.clone()),
            )
            .when(self.why_open, |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(self.why.clone()),
                )
            })
            .when(!self.options.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap_1()
                        .pt_0p5()
                        .flex_wrap()
                        .when_some(self.options.get(chosen), |el, rec| {
                            let f = answer.clone();
                            el.child(
                                button(&format!("{id}-rec"), rec.clone(), None)
                                    .primary()
                                    .when_some(f, |b, f| {
                                        b.on_click(move |_, w, cx| f(chosen, w, cx))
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
                            el.child(ghost("reply", "Reply…", self.on_reply.clone()))
                        }),
                )
            })
            .child({
                // Snooze, Delegate and the shortcuts live in one ⋯ menu.
                let mut items: Vec<(SharedString, Handler, bool)> = Vec::new();
                if let Some(f) = self.on_snooze.clone() {
                    items.push(("Snooze 1 h".into(), f, false));
                }
                if let Some(f) = self.on_delegate.clone().filter(|_| !offer) {
                    items.push((
                        format!("Let the {} decide", crate::words::words().captain).into(),
                        f,
                        false,
                    ));
                }
                if let Some(f) = self.on_keys.clone() {
                    items.push((
                        if self.keys_open {
                            "Hide keyboard shortcuts".into()
                        } else {
                            "Keyboard shortcuts".into()
                        },
                        f,
                        false,
                    ));
                }
                h_flex()
                    .mt_0p5()
                    .pt_1()
                    .gap_0p5()
                    .items_center()
                    .child(ghost("why", "Why me?", self.on_why).selected(self.why_open))
                    .child(div().flex_1())
                    .when(self.more > 1, |el| {
                        el.child(ghost("more", &format!("+{} more", self.more), self.on_more))
                    })
                    .when(!items.is_empty(), |el| {
                        el.child(more_menu(SharedString::from(format!("{id}-more")), items))
                    })
            })
            .when(self.keys_open, |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(keys),
                )
            })
    }
}

/// The top card's mark: a 3 px yellow inset on its left edge.
fn top_inset(warn: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(px(3.))
        .rounded_l(px(12.))
        .bg(warn)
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
