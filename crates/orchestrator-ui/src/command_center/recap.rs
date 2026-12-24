//! The daily recap (§7I): the headline with the streak, six stats, the week's merges and
//! waiting items, spend by agent and project, usage-window peaks, what finished, the
//! coordinators that levelled (Full only), what's still open, and the cleanup line.
//!
//! Bellona 2: nothing here is yellow (yellow means "needs you"). "Inbox zero" and
//! "merged" are mint dots, level text is plain muted text, and "How XP and level-ups
//! work" is an expander.

use std::cell::Cell;

use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    model::{Snapshot, UnixSecs},
    recap::{DayBar, OpenItem, Recap, recap},
};

use super::CommandCenter;
use crate::components::{Gates, bar, color};

thread_local! {
    /// "How XP and level-ups work" is open (collapsed by default).
    static XP_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// A 7 px status dot.
fn dot(tone: Hsla) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(tone)
}

/// `● label`: a status dot and a short muted label.
fn dot_label(tone: Hsla, label: impl Into<SharedString>, theme: &Theme) -> Div {
    h_flex()
        .gap_1p5()
        .items_center()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(dot(tone))
        .child(label.into())
}

/// The user's offset from UTC in seconds, read once from the system.
pub(crate) fn utc_offset() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        let out = std::process::Command::new("date")
            .arg("+%z")
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default();
        parse_offset(out.trim()).unwrap_or(0)
    })
}

/// `+0530` → 19800.
fn parse_offset(text: &str) -> Option<i64> {
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    Some(sign * (hours * 3600 + minutes * 60))
}

fn heading(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(text)
}

/// A card that shares its row with the others (wrapping below `min`).
fn card(theme: &Theme) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(260.))
        .gap_2()
        .p_3()
        .rounded(px(12.))
        .bg(theme.sidebar)
}

/// Horizontal bars for `(name, usd)` rows, scaled to the largest.
fn spend_bars(rows: &[(String, f64)], theme: &Theme) -> Div {
    let top = rows.iter().map(|(_, v)| *v).fold(0.0, f64::max);
    v_flex()
        .gap_1()
        .when(rows.is_empty(), |el| {
            el.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No spend recorded yet."),
            )
        })
        .children(rows.iter().map(|(name, usd)| {
            let pct = if top > 0.0 {
                ((usd / top) * 100.0).round() as u8
            } else {
                0
            };
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .child(div().w(px(120.)).truncate().child(name.clone()))
                .child(bar(pct, px(140.), color(Token::Info, theme), theme))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("${usd:.2}")),
                )
        }))
}

/// Seven pairs of bars: merged (mint) and waiting items (grey; nothing on the recap is
/// yellow).
fn week(days: &[DayBar], theme: &Theme) -> Div {
    let top = days
        .iter()
        .map(|d| d.merged.max(d.needs))
        .max()
        .unwrap_or(0)
        .max(1) as f32;
    let tall = 64.;
    let (ok, warn) = (color(Token::Ok, theme), theme.muted_foreground.opacity(0.6));
    h_flex().gap_3().items_end().children(days.iter().map(|d| {
        let h = |n: u32| px((n as f32 / top * tall).max(if n > 0 { 3. } else { 1. }));
        v_flex()
            .items_center()
            .gap_1()
            .child(
                h_flex()
                    .h(px(tall))
                    .items_end()
                    .gap_0p5()
                    .child(div().w(px(8.)).h(h(d.merged)).rounded_sm().bg(ok))
                    .child(div().w(px(8.)).h(h(d.needs)).rounded_sm().bg(warn)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(d.label),
            )
    }))
}

fn list(items: &[String], empty: &'static str, theme: &Theme) -> Div {
    v_flex()
        .gap_1()
        .text_sm()
        .when(items.is_empty(), |el| {
            el.child(div().text_color(theme.muted_foreground).child(empty))
        })
        .children(items.iter().map(|i| div().child(format!("· {i}"))))
}

impl CommandCenter {
    /// What's still open, each opening its quest (or its waiting item in the Inbox).
    fn open_items(&self, items: &[OpenItem], theme: &Theme, cx: &mut Context<Self>) -> Div {
        let hover = theme.list_hover;
        v_flex()
            .gap_0p5()
            .text_sm()
            .when(items.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child("Nothing left open."),
                )
            })
            .children(items.iter().enumerate().map(|(ix, item)| {
                let (quest, need) = (item.quest.clone(), item.need.clone());
                h_flex()
                    .id(("recap-open", ix))
                    .gap_2()
                    .items_center()
                    .px_2()
                    .py_1()
                    .mx(px(-8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |el| el.bg(hover))
                    .child(div().flex_1().min_w_0().truncate().child(item.text.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(item.stage.clone()),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, _, cx| match &need {
                        Some(need) => this.open_inbox_at(Some(need), cx),
                        None => this.open_quest(quest.clone(), cx),
                    }))
            }))
    }

    /// "How XP and level-ups work": collapsed by default; a click opens it.
    fn xp_expander(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let open = XP_OPEN.with(Cell::get);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .id("recap-xp")
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .rounded(px(8.))
                    .px_1()
                    .mx(px(-4.))
                    .pressable()
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall(),
                    )
                    .child("How XP and level-ups work")
                    .on_click(cx.listener(|_, _, _, cx| {
                        XP_OPEN.with(|o| o.set(!o.get()));
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                el.child(bellona_components::motion::arrive(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "A coordinator earns {} XP for each quest merged without rework. \
                             Level 2 takes 100 XP, level 3 another 200, and so on. A level \
                             never changes a rule by itself: reaching one offers the next \
                             approval step in Needs you, at most once a day.",
                            orchestrator_core::levels::XP_PER_QUEST
                        )),
                    "recap-xp-body",
                    8.0,
                    bellona_components::motion::T_BASE,
                    std::time::Duration::ZERO,
                    bellona_components::motion::e_out,
                    cx,
                ))
            })
    }

    pub(super) fn recap_view(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        held: &[orchestrator_core::levels::LevelUp],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut r: Recap = recap(s, now, utc_offset());
        // Level-ups past the one Inbox item a day (R16).
        r.coordinators.extend(held.iter().map(|u| {
            format!(
                "{} reached Lv {} · not offered (one offer a day)",
                u.coordinator, u.level
            )
        }));
        let (streak, levels) = (gates.streak, gates.levels);
        let inbox_zero = !s
            .needs
            .iter()
            .any(|n| n.state == orchestrator_core::model::NeedState::Open);
        let stats = h_flex()
            .w_full()
            .flex_wrap()
            .items_stretch()
            .gap_2()
            .children(r.stats.iter().map(|(label, value)| {
                v_flex()
                    .flex_1()
                    .min_w(px(140.))
                    .gap_0p5()
                    .p_3()
                    .rounded(px(10.))
                    .bg(theme.sidebar)
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(value.clone()),
                    )
                    .child(if label == "PRs merged" {
                        // Merged reads as a mint dot.
                        dot_label(color(Token::Ok, theme), label.clone(), theme)
                    } else {
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(label.clone())
                    })
            }));
        let windows = v_flex()
            .gap_1()
            .when(r.window_peaks.is_empty(), |el| {
                el.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No usage readings yet."),
                )
            })
            .children(r.window_peaks.iter().map(|(name, pct)| {
                let tone = if *pct >= 90 {
                    Token::Bad
                } else if *pct >= 70 {
                    Token::Info
                } else {
                    Token::Ok
                };
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().w(px(120.)).truncate().child(name.clone()))
                    .child(bar(*pct, px(140.), color(tone, theme), theme))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{pct}%")),
                    )
            }));
        v_flex()
            .id("recap")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(r.headline(streak)),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .when(inbox_zero, |el| {
                                el.child(dot_label(color(Token::Ok, theme), "Inbox zero", theme))
                            })
                            .child(
                                div()
                                    .id("recap-when")
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .tooltip(crate::components::tip(
                                        "A summary goes out each morning",
                                    ))
                                    .child("Today so far"),
                            ),
                    ),
            )
            .child(stats)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .items_stretch()
                    .child(
                        card(theme)
                            .child(heading("THIS WEEK", theme))
                            .child(week(&r.week, theme))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(dot_label(color(Token::Ok, theme), "merged", theme))
                                    .child(dot_label(
                                        theme.muted_foreground.opacity(0.6),
                                        "needed you",
                                        theme,
                                    )),
                            ),
                    )
                    .child(
                        card(theme)
                            .child(heading("SPEND BY AGENT", theme))
                            .child(spend_bars(&r.spend_by_agent, theme))
                            .child(heading("SPEND BY PROJECT", theme))
                            .child(spend_bars(&r.spend_by_project, theme)),
                    )
                    .child(
                        card(theme)
                            .child(heading("USAGE WINDOWS", theme))
                            .child(windows),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .items_stretch()
                    .child(
                        card(theme)
                            .child(heading("FINISHED TODAY", theme))
                            .child(list(&r.finished, "Nothing merged yet today.", theme)),
                    )
                    .when(levels, |el| {
                        el.child(
                            card(theme)
                                .child(heading("COORDINATORS", theme))
                                // Level text is plain muted text.
                                .child(
                                    list(&r.coordinators, "No level changes today.", theme)
                                        .text_color(theme.muted_foreground),
                                )
                                .child(self.xp_expander(theme, cx)),
                        )
                    })
                    .child(
                        card(theme)
                            .flex_grow(2.)
                            .min_w(px(360.))
                            .child(heading("STILL OPEN OVERNIGHT", theme))
                            .child(self.open_items(&r.still_open, theme, cx)),
                    ),
            )
            .children(r.cleanup.map(|line| {
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(line)
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_utc_offsets() {
        assert_eq!(super::parse_offset("+0530"), Some(19_800));
        assert_eq!(super::parse_offset("-0800"), Some(-28_800));
        assert_eq!(super::parse_offset("+0000"), Some(0));
        assert_eq!(super::parse_offset("PST"), None);
    }
}
