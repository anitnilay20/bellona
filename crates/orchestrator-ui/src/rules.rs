//! The project rules editor (§7G): Settings › Projects › *project* › Rules.
//!
//! One page per [`RuleSection`]. Each has the input row (a sentence · an agent · Add ·
//! Suggest), its rules as [`RuleRow`]s, and, where the section is a setting rather than
//! sentences, its controls: approval mode per role, the Budgets table, worker limits and
//! cleanup, the stale-item auto-answer, and agent accounts. The top bar says which file
//! the section saves to. Every change goes through the [`Store`]'s runtime.

mod limits;
mod rule_list;

use bellona_components::DesignButton as _;
use std::cell::RefCell;
use std::collections::HashMap;

use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonGroup, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    model::{
        AccountPin, Actor, Autonomy, Budget, NeedAnswer, NeedKind, NeedState, ProjectPolicy, Rule,
        RuleSection, Snapshot, WindowAction,
    },
    rules, text,
};

use crate::components::{RuleRow, bar, color, mono_chip, pill, theme, tip};
use crate::store::Store;

/// The section titles, in order, for a host that lists them in its own sidebar.
pub const RULE_SECTIONS: [&str; 9] = [
    "Routing",
    "Review",
    "Autonomy",
    "Merge policy",
    "Approval mode",
    "Budgets",
    "Limits",
    "Protected paths",
    "Accounts",
];

const MODES: [Autonomy; 4] = [
    Autonomy::ReadOnlyPlan,
    Autonomy::AskOnWrite,
    Autonomy::ScopedAutoApprove,
    Autonomy::FullAccess,
];
const AGENTS: [&str; 4] = ["claude", "codex", "gemini", "coderabbit"];
const PARALLEL: [u8; 6] = [1, 2, 4, 6, 8, 12];
const STALE_MIN: [Option<u32>; 4] = [None, Some(10), Some(30), Some(60)];
const CAP_STEP: f64 = 5.0;

pub struct RulesView {
    focus_handle: FocusHandle,
    /// The project shown; `None` for the first one.
    project: Option<String>,
    section: usize,
    /// The host lists the sections in its own sidebar, so the view hides its nav.
    embedded: bool,
    input: Entity<InputState>,
    /// The input row's agent; `None` lets the sentence decide.
    agent: Option<&'static str>,
    suggestions: Vec<String>,
    message: Option<(SharedString, bool)>,
    /// The rule row under the pointer: its structured form shows.
    hovered: Option<String>,
    /// A focus handle per rule row (a tab stop): a focused row shows its form too.
    row_focus: RefCell<HashMap<String, FocusHandle>>,
    _subscriptions: Vec<Subscription>,
}

impl RulesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Write a rule, e.g. “Send auth work to Codex”")
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.add(window, cx);
            }
        });
        Self {
            focus_handle: cx.focus_handle(),
            project: None,
            section: 0,
            embedded: false,
            input,
            agent: None,
            suggestions: Vec::new(),
            message: None,
            hovered: None,
            row_focus: RefCell::new(HashMap::new()),
            _subscriptions: vec![enter],
        }
    }

    /// Shows `project`'s rules (`None`: the first project).
    pub fn set_project(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            self.suggestions.clear();
            self.message = None;
            cx.notify();
        }
    }

    pub fn set_embedded(&mut self, embedded: bool, cx: &mut Context<Self>) {
        self.embedded = embedded;
        cx.notify();
    }

    /// The index in [`RULE_SECTIONS`] on display.
    pub fn section(&self) -> usize {
        self.section
    }

    pub fn select_section(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.section = ix.min(RuleSection::ALL.len() - 1);
        self.suggestions.clear();
        self.message = None;
        cx.notify();
    }

    fn current(&self) -> RuleSection {
        RuleSection::ALL[self.section]
    }

    fn project_id(&self, s: &Snapshot) -> Option<String> {
        let own = |id: &str| s.project(id).is_some_and(|p| !p.linked);
        self.project
            .clone()
            .filter(|p| own(p))
            .or_else(|| s.projects.iter().find(|p| !p.linked).map(|p| p.id.clone()))
    }

    fn toggle(&mut self, mut rule: Rule, on: bool, cx: &mut Context<Self>) {
        rule.enabled = on;
        let done = if on { "Rule on" } else { "Rule off" };
        self.run(done, cx, |rt| rt.save_rule(rule));
    }

    fn remove(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        self.run("Rule removed", cx, |rt| rt.remove_rule(&project, &id));
    }
}

impl Focusable for RulesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A segmented control over `labels`, `selected` highlighted. `on_pick` gets the index.
fn segmented(
    id: impl Into<SharedString>,
    labels: impl IntoIterator<Item = String>,
    selected: Option<usize>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> ButtonGroup {
    let id: SharedString = id.into();
    ButtonGroup::new(id.clone())
        .small()
        .outline()
        .children(labels.into_iter().enumerate().map(|(ix, label)| {
            Button::new(SharedString::from(format!("{id}-{ix}")))
                .md()
                .cursor_pointer()
                .label(label)
                .selected(selected == Some(ix))
        }))
        .on_click(move |clicks, window, cx| {
            if let Some(ix) = clicks.first() {
                on_pick(*ix, window, cx)
            }
        })
}

fn mode_label(mode: Autonomy) -> String {
    match mode {
        Autonomy::ReadOnlyPlan => "Read-only plan",
        Autonomy::AskOnWrite => "Ask on write / shell",
        Autonomy::ScopedAutoApprove => "Scoped auto-approve",
        Autonomy::FullAccess => "Full access",
    }
    .into()
}

/// The section's title; what the section is for is the title's tooltip (helper text
/// moved off the page).
fn section_title(theme: &Theme, title: &str, detail: &str) -> Div {
    h_flex().gap_1p5().items_center().child(
        h_flex()
            .id("rules-section-title")
            .gap_1p5()
            .items_center()
            .tooltip(tip(detail.to_string()))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            )
            .child(
                gpui_kit::component::Icon::new(IconName::Info)
                    .xsmall()
                    .text_color(theme.muted_foreground),
            ),
    )
}

fn row(label: impl Into<SharedString>, theme: &Theme) -> Div {
    h_flex().gap_3().items_center().min_h(px(36.)).child(
        div()
            .w(px(150.))
            .flex_none()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(label.into()),
    )
}

impl RulesView {
    fn nav(&self, s: &Snapshot, project: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        v_flex()
            .w(px(190.))
            .flex_none()
            .h_full()
            .p_2()
            .gap_0p5()
            .bg(theme.sidebar)
            .children(RuleSection::ALL.iter().enumerate().map(|(ix, section)| {
                let count = s
                    .rules
                    .iter()
                    .filter(|r| r.project == project && r.section == *section)
                    .count();
                let active = ix == self.section;
                let hover = theme.accent;
                h_flex()
                    .id(("rules-nav", ix))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |el| el.bg(theme.secondary))
                    .hover(move |el| el.bg(hover))
                    .child(div().flex_1().child(section.label()))
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(count.to_string()),
                        )
                    })
                    .press()
                    .on_click(cx.listener(move |this, _, _, cx| this.select_section(ix, cx)))
            }))
    }
}

impl Render for RulesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let store = Store::global(cx).cloned();
        let Some(store) = store else {
            return div().size_full().into_any_element();
        };
        let s = store.read();
        let Some(project) = self.project_id(&s) else {
            drop(s);
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No project yet"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Onboard a project to give it rules."),
                )
                .into_any_element();
        };
        let section = self.current();
        let policy = s.policy(&project);
        let name = s
            .project(&project)
            .map_or(project.clone(), |p| p.name.clone());
        let top = h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().text_color(theme.muted_foreground).child("›"))
            .child(section.label())
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(section.storage().label()),
            );
        let controls: Option<Div> = match section {
            RuleSection::Approval => Some(self.approval(&policy, &theme, cx)),
            RuleSection::Budgets => Some(self.budgets(&s, &policy, &theme, cx)),
            RuleSection::Limits => Some(self.limits(&policy, &theme, cx)),
            RuleSection::Autonomy => Some(self.autonomy(&s, &policy, &theme, cx)),
            RuleSection::Accounts => Some(self.accounts(&s, &policy, &theme, cx)),
            RuleSection::Routing
            | RuleSection::Review
            | RuleSection::Merge
            | RuleSection::Paths => None,
        };
        // The line keeps its height when empty, so controls below don't jump after a click.
        let (text, bad) = self.message.clone().unwrap_or_default();
        let message = div()
            .h(px(16.))
            .text_xs()
            .text_color(if bad {
                color(Token::Bad, &theme)
            } else {
                theme.muted_foreground
            })
            .child(text);
        let rows = self.rule_rows(&s, &project, section, &theme, window, cx);
        let nav = (!self.embedded).then(|| self.nav(&s, &project, &theme, cx));
        drop(s);
        let content = v_flex()
            .id("rules-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(section_title(
                &theme,
                section.label(),
                section.description(),
            ))
            .child(self.input_row(&theme, cx))
            .child(message)
            .children(controls)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child("RULES"),
                    )
                    .child(rows),
            );
        v_flex()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(top)
            .child(h_flex().flex_1().min_h_0().children(nav).child(content))
            .into_any_element()
    }
}
