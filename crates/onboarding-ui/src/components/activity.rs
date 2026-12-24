//! The inline panel for long agent work (the AI scan, Restyle, a slow test): who is
//! working, the phases, the last lines of output, and a way out. Never a modal.

use bellona_components::DesignButton as _;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    spinner::Spinner,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Handler, Monogram};
use crate::style::{R_PANEL, bad, mono, ok, warn};

/// Lines kept; the panel shows the last [`SHOWN`].
pub const RING: usize = 200;
pub const SHOWN: usize = 6;
/// Silence after which the panel says it's still running.
pub const QUIET: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivityState {
    Running,
    Done,
    Failed(String),
    Cancelled,
}

/// One piece of agent work being shown.
#[derive(Clone, Debug)]
pub struct Activity {
    pub agent_name: String,
    pub monogram: (String, u32),
    /// What it's doing (`scanning acme-shop`).
    pub doing: String,
    pub phases: Vec<String>,
    pub phase: usize,
    pub lines: VecDeque<String>,
    pub started: Instant,
    pub last_output: Instant,
    pub state: ActivityState,
    /// The command, for Open in Terminal.
    pub command_line: Option<String>,
}

impl Activity {
    pub fn new(
        agent_name: impl Into<String>,
        monogram: (String, u32),
        doing: impl Into<String>,
    ) -> Self {
        let now = Instant::now();
        Self {
            agent_name: agent_name.into(),
            monogram,
            doing: doing.into(),
            phases: Vec::new(),
            phase: 0,
            lines: VecDeque::new(),
            started: now,
            last_output: now,
            state: ActivityState::Running,
            command_line: None,
        }
    }

    pub fn phases(mut self, phases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.phases = phases.into_iter().map(Into::into).collect();
        self
    }

    pub fn push_line(&mut self, line: impl Into<String>) {
        let line: String = line.into();
        if line.trim().is_empty() {
            return;
        }
        if self.lines.len() == RING {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.last_output = Instant::now();
    }

    pub fn set_phase(&mut self, phase: usize) {
        self.phase = self.phase.max(phase);
    }

    pub fn is_running(&self) -> bool {
        self.state == ActivityState::Running
    }

    pub fn elapsed(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// Silent for long enough to say so.
    pub fn quiet(&self) -> bool {
        self.is_running() && self.last_output.elapsed() >= QUIET
    }
}

#[derive(IntoElement)]
pub struct ActivityPanel {
    id: SharedString,
    activity: Activity,
    on_cancel: Option<Handler>,
    on_terminal: Option<Handler>,
}

impl ActivityPanel {
    pub fn new(id: impl Into<SharedString>, activity: Activity) -> Self {
        Self {
            id: id.into(),
            activity,
            on_cancel: None,
            on_terminal: None,
        }
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_terminal(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_terminal = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for ActivityPanel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let a = self.activity;
        let id = self.id.clone();
        let running = a.is_running();
        let (mono_text, mono_color) = a.monogram.clone();
        let status = match &a.state {
            ActivityState::Running => format!("{} · {} s", a.doing, a.elapsed()),
            ActivityState::Done => format!("{} · done in {} s", a.doing, a.elapsed()),
            ActivityState::Failed(_) => format!("{} · stopped", a.doing),
            ActivityState::Cancelled => format!("{} · cancelled", a.doing),
        };
        let shown: Vec<String> = a
            .lines
            .iter()
            .skip(a.lines.len().saturating_sub(SHOWN))
            .cloned()
            .collect();
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(R_PANEL))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Monogram::new(mono_text, mono_color).size(18.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(a.agent_name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(status),
                    )
                    .when(running, |el| el.child(Spinner::new().xsmall())),
            )
            .when(!a.phases.is_empty(), |el| {
                el.child(div().flex().flex_wrap().gap_3().children(
                    a.phases.iter().enumerate().map(|(i, p)| {
                        let (glyph, color) = if i < a.phase || a.state == ActivityState::Done {
                            ("✓", ok(&theme))
                        } else if i == a.phase && running {
                            ("●", theme.foreground)
                        } else {
                            ("○", theme.muted_foreground)
                        };
                        div()
                            .flex()
                            .gap_1()
                            .text_xs()
                            .text_color(color)
                            .child(glyph)
                            .child(p.clone())
                    }),
                ))
            })
            .when(!shown.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .px_2()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(theme.background)
                        .text_color(theme.muted_foreground)
                        .children(shown.into_iter().map(|l| mono(l, &theme).truncate())),
                )
            })
            .when(a.quiet(), |el| {
                el.child(div().text_xs().text_color(warn(&theme)).child(format!(
                    "No output for {} s. It may still be working; you can cancel any time.",
                    a.last_output.elapsed().as_secs()
                )))
            })
            .when_some(
                match &a.state {
                    ActivityState::Failed(e) => Some(e.clone()),
                    _ => None,
                },
                |el, e| el.child(div().text_xs().text_color(bad(&theme)).child(e)),
            )
            .when(running, |el| {
                el.child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .when_some(self.on_terminal, |el, f| {
                            el.child(
                                Button::new(SharedString::from(format!("{id}-term")))
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Open in Terminal")
                                    .cursor_pointer()
                                    .on_click(move |_, w, cx| f(w, cx)),
                            )
                        })
                        .when_some(self.on_cancel, |el, f| {
                            el.child(
                                Button::new(SharedString::from(format!("{id}-cancel")))
                                    .sm()
                                    .label("Cancel")
                                    .cursor_pointer()
                                    .on_click(move |_, w, cx| f(w, cx)),
                            )
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, RING};

    #[test]
    fn the_ring_keeps_the_last_200_lines_and_phases_only_advance() {
        let mut a = Activity::new("Codex CLI", ("CX".into(), 0), "scanning");
        for i in 0..250 {
            a.push_line(format!("line {i}"));
        }
        a.push_line("   ");
        assert_eq!(a.lines.len(), RING);
        assert_eq!(a.lines.front().map(String::as_str), Some("line 50"));
        a.set_phase(2);
        a.set_phase(1);
        assert_eq!(a.phase, 2);
        assert!(!a.quiet());
    }
}
