//! A Mate's guards and stats, as its drawer shows them.

use super::*;

/// A coordinator's guards, as pills: what it never changes, what it skips, its caps.
pub(crate) fn guard_pills(g: &orchestrator_core::model::Guards, theme: &Theme) -> Div {
    let mut pills = Vec::new();
    if !g.protected.is_empty() {
        pills.push((format!("never · {}", g.protected.join(", ")), Token::Bad));
    }
    if !g.exclude.is_empty() {
        pills.push((format!("skips · {}", g.exclude.join(", ")), Token::Warn));
    }
    if let Some(cap) = g.autonomy_cap {
        pills.push((format!("cap · {}", cap.label()), Token::MutedForeground));
    }
    if let Some(usd) = g.budget_usd {
        pills.push((format!("≤ ${usd}/day"), Token::MutedForeground));
    }
    if let Some(n) = g.max_workers {
        pills.push((
            format!("≤ {}", crate::words::words().n_bots(n as usize)),
            Token::MutedForeground,
        ));
    }
    if g.ask_before_merge {
        pills.push(("asks before merge".to_string(), Token::MutedForeground));
    }
    if let Some(env) = &g.environment {
        pills.push((format!("runs on · {env}"), Token::MutedForeground));
    }
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(pills.into_iter().map(|(t, tone)| pill(t, tone, theme)))
}

/// Health, Stamina and Fuel (Full only).
pub(crate) fn stat_bars(stats: derive::Stats, theme: &Theme) -> Div {
    let row = |label: &str, pct: u8, note: Option<&str>| {
        h_flex()
            .gap_2()
            .items_center()
            .text_xs()
            .child(
                div()
                    .w(px(54.))
                    .text_color(theme.muted_foreground)
                    .child(label.to_string()),
            )
            .child(bar(
                pct,
                px(120.),
                if pct < 25 {
                    theme.danger
                } else {
                    theme.sidebar_foreground
                },
                theme,
            ))
            .child(div().text_color(theme.muted_foreground).child(match note {
                Some(n) => format!("{pct}% · {n}"),
                None => format!("{pct}%"),
            }))
    };
    let fuel_note = match stats.fuel.limited_by {
        derive::FuelLimit::Budget => "budget",
        derive::FuelLimit::Window => "window",
    };
    v_flex()
        .gap_1()
        .child(row("Health", stats.health, Some("CI")))
        .child(row("Stamina", stats.stamina, Some("context")))
        .child(row("Fuel", stats.fuel.pct, Some(fuel_note)))
}
