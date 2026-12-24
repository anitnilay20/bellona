//! The setup flow as one view: Welcome, Agents (detected and manual), the six project
//! steps, and the hand-off to the Command Center for the first task. The app shows it
//! as a route inside its shell; Esc goes back, Enter is the screen's primary action.

mod agents;
mod chrome;
mod domains;
mod flow;
mod folder;
mod manual;
mod routing;
mod safety;
mod units;
mod welcome;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    input::{InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::draft::{self, DraftStore};
use onboarding_core::process::Cancel;
use onboarding_core::{AgentSpec, DetectedCli, ProjectDraft, ProjectStep, Verification};

use crate::components::{Activity, OuterStep, StepMark, StepperSidebar};
use crate::host::{self, SetupEvent, SetupHost};
use crate::jobs::{Job, POLL};
use crate::style::{R_ISLAND, kbd};
use crate::{BackStep, ChooseFolder, ContinueStep, KEY_CONTEXT, QuitSetup};

pub use manual::ManualForm;
pub(crate) use routing::{caps_of, role};

/// A footer or edge-card action that runs on the view.
pub(crate) type ViewAction = Rc<dyn Fn(&mut SetupView, &mut Window, &mut Context<SetupView>)>;

/// A component callback (`Fn(&mut Window, &mut App)`) that runs `f` on the view.
pub(crate) fn act<V: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |window, cx| {
        let _ = view.update(cx, |this, cx| f(this, window, cx));
    }
}

/// Like [`act`], for callbacks that carry a value (a toggle's new state).
pub(crate) fn act_with<V: 'static, T: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &T, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |v, window, cx| {
        let _ = view.update(cx, |this, cx| f(this, &v, window, cx));
    }
}

/// Which screen setup shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Agents,
    AgentManual,
    Project(ProjectStep),
}

/// Where setup starts (spec "start-page rule"): no agents and no projects → Welcome;
/// agents but no project → Welcome (resumed); an unfinished draft → its step.
pub fn start_screen(agents: &[AgentSpec], projects: usize, draft: Option<&ProjectDraft>) -> Screen {
    if let Some(d) = draft {
        return Screen::Project(d.step);
    }
    let _ = projects;
    let _ = agents;
    Screen::Welcome
}

/// What a background job reports.
pub(crate) enum Msg {
    Detected(Vec<DetectedCli>),
    Verify {
        agent: String,
        running: Option<String>,
        result: Option<Verification>,
    },
    Folder(PathBuf, onboarding_core::FolderInfo, Vec<String>),
    Manifest(onboarding_core::scan::ManifestScan),
    Scan(onboarding_core::scan::ScanEvent),
    Suggestions(Vec<onboarding_core::RoutingRule>),
    Restyle {
        tier: onboarding_core::UnitTier,
        event: RestyleEvent,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum RestyleEvent {
    Line(String),
    Done(Result<String, String>),
}

/// A destructive confirm waiting for an answer.
pub(crate) enum Confirm {
    /// Re-scanning would replace Domains the user edited.
    ReplaceDomains,
}

pub struct SetupView {
    pub(crate) screen: Screen,
    focus: FocusHandle,
    pub(crate) host: Rc<dyn SetupHost>,
    pub(crate) agents: Vec<AgentSpec>,
    pub(crate) detected: Vec<DetectedCli>,
    pub(crate) detecting: bool,
    pub(crate) selected: BTreeSet<String>,
    /// Agents being tested: what's running.
    pub(crate) probing: std::collections::HashMap<String, String>,
    /// The last result for an agent that wasn't added (not found, failed).
    pub(crate) failed: std::collections::HashMap<String, Verification>,
    pub(crate) manual: Option<Entity<ManualForm>>,
    /// Specs being tested, by provider (or id).
    pub(crate) pending_specs: std::collections::HashMap<String, AgentSpec>,
    /// The manual form's test in flight.
    pub(crate) manual_testing: Option<String>,
    pub(crate) drafts: DraftStore,
    pub(crate) draft: Option<ProjectDraft>,
    pub(crate) files: Rc<Vec<String>>,
    pub(crate) reading_folder: bool,
    pub(crate) domain_inputs: Vec<(Entity<InputState>, Entity<InputState>)>,
    pub(crate) domain_sel: BTreeSet<usize>,
    pub(crate) glob_errors: std::collections::HashMap<usize, String>,
    pub(crate) scan_agent: Option<String>,
    pub(crate) activity: Option<Activity>,
    pub(crate) manifest_note: Option<String>,
    pub(crate) rule_when: Entity<InputState>,
    pub(crate) rule_agent: Option<String>,
    pub(crate) protected_input: Entity<InputState>,
    pub(crate) unit_inputs: Vec<Entity<InputState>>,
    pub(crate) restyle_agent: Option<String>,
    pub(crate) restyle: std::collections::HashMap<onboarding_core::UnitTier, Activity>,
    pub(crate) restyle_errors: std::collections::HashMap<onboarding_core::UnitTier, String>,
    pub(crate) unit_errors: std::collections::HashMap<onboarding_core::UnitTier, String>,
    pub(crate) launch_error: Option<String>,
    pub(crate) confirm: Option<Confirm>,
    jobs: Vec<Job<Msg>>,
    polling: bool,
    pub(crate) offline: bool,
    /// A folder with more files than the scan reads (shown as an edge card).
    pub(crate) huge: Option<usize>,
    /// The domain list changed shape outside the inputs (rebuild them).
    pub(crate) domains_dirty: bool,
    pub(crate) domain_subs: Vec<Subscription>,
    pub(crate) scan_cancel: Option<Cancel>,
    /// Everything the scan agent printed (stdout and stderr), for its log tab.
    pub(crate) scan_output: Vec<String>,
    /// The app shows the scan's log tab: new lines go to it.
    pub(crate) scan_log: bool,
    /// The Split panel, open under one Domain.
    pub(crate) split: Option<domains::SplitState>,
    /// A Domain to open the Split panel on once the folder is read (by name).
    pub(crate) pending_split: Option<String>,
    /// How many domains the last AI scan changed (for its note).
    pub(crate) scan_changes: Option<usize>,
    pub(crate) safety_prepared: bool,
    pub(crate) show_overrides: bool,
    pub(crate) restyle_cancel: std::collections::HashMap<onboarding_core::UnitTier, Cancel>,
    pub(crate) restyle_by: std::collections::HashMap<onboarding_core::UnitTier, String>,
    /// The Welcome screen's logo (Idle, 72 px), made on first show.
    welcome_logo: Option<Entity<bellona_components::BellonaLogo>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SetupEvent> for SetupView {}

impl Focusable for SetupView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SetupView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = host::host(cx);
        let agents = host.agents(cx);
        let drafts = DraftStore::in_config(&host.config_dir());
        let draft = drafts.latest();
        let projects = host.projects(cx).len();
        let screen = start_screen(&agents, projects, draft.as_ref());
        let rule_when = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("When the task is… (e.g. UI and styling work in web)")
        });
        let protected_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Add a path or glob, Enter to add"));
        let protected_sub = cx.subscribe_in(
            &protected_input,
            window,
            |this: &mut Self, input, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    let v = input.read(cx).value().trim().to_string();
                    if !v.is_empty() {
                        this.edit_draft(cx, |d| {
                            if !d.safety.protected_paths.contains(&v) {
                                d.safety.protected_paths.push(v.clone());
                            }
                        });
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                }
            },
        );
        let rule_sub = cx.subscribe_in(
            &rule_when,
            window,
            |this: &mut Self, _, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.add_rule(window, cx);
                }
            },
        );
        let mut this = Self {
            screen,
            focus: cx.focus_handle(),
            host,
            agents,
            detected: Vec::new(),
            detecting: false,
            selected: BTreeSet::new(),
            probing: Default::default(),
            failed: Default::default(),
            manual: None,
            pending_specs: Default::default(),
            manual_testing: None,
            drafts,
            draft,
            files: Rc::new(Vec::new()),
            reading_folder: false,
            domain_inputs: Vec::new(),
            domain_sel: BTreeSet::new(),
            glob_errors: Default::default(),
            scan_agent: None,
            activity: None,
            manifest_note: None,
            rule_when,
            rule_agent: None,
            protected_input,
            unit_inputs: Vec::new(),
            restyle_agent: None,
            restyle: Default::default(),
            restyle_errors: Default::default(),
            unit_errors: Default::default(),
            launch_error: None,
            confirm: None,
            jobs: Vec::new(),
            polling: false,
            offline: false,
            huge: None,
            domains_dirty: true,
            domain_subs: Vec::new(),
            scan_cancel: None,
            scan_output: Vec::new(),
            scan_log: false,
            split: None,
            pending_split: None,
            scan_changes: None,
            safety_prepared: false,
            show_overrides: true,
            restyle_cancel: Default::default(),
            restyle_by: Default::default(),
            welcome_logo: None,
            _subs: vec![protected_sub, rule_sub],
        };
        this.sync_inputs(window, cx);
        this.focus.focus(window, cx);
        if let Some(d) = this.draft.clone() {
            // A resumed draft: read the folder again (files can change between sessions).
            this.read_folder(d.key.path.clone(), false, cx);
        }
        this
    }

    /// Opens on `screen` (from the app's route).
    pub fn show(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = screen;
        if screen == Screen::Agents && self.detected.is_empty() && !self.detecting {
            self.detect(cx);
        }
        if let Screen::Project(step) = screen
            && let Some(d) = self.draft.as_mut()
        {
            d.step = step;
        }
        self.sync_inputs(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// Re-reads agents from the host (after Settings changed them).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.agents = self.host.agents(cx);
        cx.notify();
    }

    // ------------------------------------------------------------------ jobs

    pub(crate) fn start_job(
        &mut self,
        work: impl FnOnce(&dyn Fn(Msg), &onboarding_core::process::Cancel) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> onboarding_core::process::Cancel {
        let job = Job::start(work);
        let cancel = job.cancel.clone();
        self.jobs.push(job);
        if !self.polling {
            self.polling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    let keep = this.update(cx, |this, cx| this.poll(cx)).unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
        cancel
    }

    /// Drains every job; returns whether any is still running.
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let mut msgs = Vec::new();
        self.jobs.retain(|j| {
            let finished = j.finished();
            msgs.extend(j.drain());
            !finished
        });
        let changed = !msgs.is_empty();
        for m in msgs {
            self.handle(m, cx);
        }
        let running = !self.jobs.is_empty();
        // Keep ticking while an activity panel shows elapsed time.
        if changed || running {
            cx.notify();
        }
        if !running {
            self.polling = false;
        }
        running
    }

    fn handle(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Detected(list) => self.on_detected(list, cx),
            Msg::Verify {
                agent,
                running,
                result,
            } => self.on_verify(agent, running, result, cx),
            Msg::Folder(path, info, files) => self.on_folder(path, info, files, cx),
            Msg::Manifest(m) => self.on_manifest(m, cx),
            Msg::Scan(e) => self.on_scan(e, cx),
            Msg::Suggestions(rules) => self.edit_draft(cx, |d| {
                for r in rules {
                    if !d.suggestions.iter().any(|s| s.when == r.when)
                        && !d.rules.iter().any(|s| s.when == r.when)
                    {
                        d.suggestions.push(r);
                    }
                }
            }),
            Msg::Restyle { tier, event } => self.on_restyle(tier, event, cx),
        }
    }

    // ----------------------------------------------------------------- draft

    /// Changes the draft and saves it to personal settings (never to the repo).
    pub(crate) fn edit_draft(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ProjectDraft)) {
        if let Some(d) = self.draft.as_mut() {
            f(d);
            let now = self.host.now();
            let _ = self.drafts.save(d, now);
            cx.notify();
        }
    }

    pub(crate) fn verified_agents(&self) -> Vec<&AgentSpec> {
        self.agents
            .iter()
            .filter(|a| a.verification.is_ok())
            .collect()
    }

    pub(crate) fn agent(&self, id: &str) -> Option<&AgentSpec> {
        self.agents.iter().find(|a| a.id == id)
    }

    /// Makes the text inputs match the draft (after a step change or a scan).
    pub(crate) fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.draft.clone() else {
            return;
        };
        self.sync_domain_inputs(&d, window, cx);
        if self.unit_inputs.is_empty() {
            for u in d.units.iter() {
                let name = u.name.clone();
                let tier = u.tier;
                let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
                let sub =
                    cx.subscribe(&input, move |this: &mut Self, input, e: &InputEvent, cx| {
                        if let InputEvent::Change = e {
                            let v = input.read(cx).value().trim().to_string();
                            this.edit_draft(cx, |d| {
                                if let Some(u) = d.units.iter_mut().find(|u| u.tier == tier) {
                                    u.name = if v.is_empty() {
                                        tier.default_name().to_string()
                                    } else {
                                        v.clone()
                                    };
                                }
                            });
                        }
                    });
                self._subs.push(sub);
                self.unit_inputs.push(input);
            }
        }
    }
}

impl Render for SetupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match self.screen {
            Screen::Welcome => self.render_welcome(window, cx),
            Screen::Agents => self.render_agents(window, cx),
            Screen::AgentManual => self.render_manual(window, cx),
            Screen::Project(ProjectStep::Folder) => self.render_folder(window, cx),
            Screen::Project(ProjectStep::Domains) => self.render_domains(window, cx),
            Screen::Project(ProjectStep::Routing) => self.render_routing(window, cx),
            Screen::Project(ProjectStep::Safety) => self.render_safety(window, cx),
            Screen::Project(ProjectStep::Units) => self.render_units(window, cx),
            Screen::Project(ProjectStep::Review) => self.render_review(window, cx),
        };
        let confirm = self.render_confirm(cx);
        div()
            .id("setup")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_continue))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_choose_folder))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_top(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .p_2()
                    .pt_0()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .rounded(px(R_ISLAND))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .overflow_hidden()
                            .child(body),
                    ),
            )
            .children(confirm)
    }
}

/// A scrolling column for a screen's content above its footer.
pub(crate) fn scroll_body(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(32.))
        .py_6()
        .flex()
        .flex_col()
        .gap_5()
}
