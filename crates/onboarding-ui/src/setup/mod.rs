//! The setup flow as one view: Welcome, Agents (detected and manual), the six project
//! steps, and the hand-off to the Command Center for the first task. The app shows it
//! as a route inside its shell; Esc goes back, Enter is the screen's primary action.

mod agents;
mod domains;
mod folder;
mod manual;
mod routing;
mod safety;
mod units;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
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
                                        tier.label().to_string()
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

    // ------------------------------------------------------------- navigation

    fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.show(screen, window, cx);
        if let (Screen::Project(_), Some(d)) = (screen, self.draft.as_ref()) {
            let now = self.host.now();
            let _ = self.drafts.save(d, now);
        }
    }

    fn on_continue(&mut self, _: &ContinueStep, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            // Enter never confirms a destructive action.
            self.confirm = None;
            cx.notify();
            return;
        }
        self.primary(window, cx);
    }

    /// The screen's primary action.
    pub(crate) fn primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Welcome => {
                let next = if self.verified_agents().is_empty() {
                    Screen::Agents
                } else {
                    self.start_project(window, cx);
                    return;
                };
                self.go(next, window, cx);
            }
            Screen::Agents => {
                if !self.verified_agents().is_empty() {
                    self.start_project(window, cx);
                }
            }
            Screen::AgentManual => {
                if let Some(form) = self.manual.clone() {
                    form.update(cx, |f, cx| f.save_if_ok(cx));
                }
            }
            Screen::Project(step) => self.project_continue(step, window, cx),
        }
    }

    fn project_continue(&mut self, step: ProjectStep, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else {
            return;
        };
        if draft::can_continue(d).is_err() {
            return;
        }
        let scan_first =
            step == ProjectStep::Folder && matches!(d.scan, onboarding_core::ScanState::NotRun);
        if step == ProjectStep::Review {
            self.launch(window, cx);
            return;
        }
        if step == ProjectStep::Domains {
            self.commit_domain_inputs(cx);
            self.prepare_routing(cx);
        }
        if step == ProjectStep::Routing {
            self.prepare_safety(cx);
        }
        if let Some(next) = step.next() {
            self.go(Screen::Project(next), window, cx);
        }
        if scan_first {
            self.begin_scan(cx);
        }
    }

    fn on_back(&mut self, _: &BackStep, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.take().is_some() {
            cx.notify();
            return;
        }
        match self.screen {
            Screen::Welcome => cx.emit(SetupEvent::Quit),
            Screen::Agents => self.go(Screen::Welcome, window, cx),
            Screen::AgentManual => {
                self.manual = None;
                self.go(Screen::Agents, window, cx);
            }
            Screen::Project(step) => match step.prev() {
                Some(prev) => self.go(Screen::Project(prev), window, cx),
                None => self.go(Screen::Welcome, window, cx),
            },
        }
    }

    fn on_quit(&mut self, _: &QuitSetup, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SetupEvent::Quit);
    }

    fn on_choose_folder(&mut self, _: &ChooseFolder, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.screen, Screen::Project(ProjectStep::Folder)) {
            self.choose_folder(window, cx);
        }
    }

    /// Starts (or resumes) setting up the project at `path`, on the Folder step.
    pub fn open_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.read_folder(path, true, cx);
        self.go(Screen::Project(ProjectStep::Folder), window, cx);
    }

    /// Forgets the project on screen (its draft stays saved) so another can start.
    fn clear_project(&mut self) {
        self.draft = None;
        self.files = Rc::new(Vec::new());
        self.domain_inputs.clear();
        self.domain_sel.clear();
        self.unit_inputs.clear();
        self.domains_dirty = true;
        self.safety_prepared = false;
        self.activity = None;
        self.manifest_note = None;
        self.launch_error = None;
        self.scan_output.clear();
        self.scan_log = false;
        self.split = None;
        self.pending_split = None;
    }

    /// "Add a project…": a new project on the Folder step.
    pub fn new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_project();
        self.go(Screen::Project(ProjectStep::Folder), window, cx);
    }

    /// Edits an onboarded project in place, on `step`. Falls back to the Folder step
    /// for `path` when the host can't turn the project into a draft.
    pub fn edit_project(
        &mut self,
        id: &str,
        path: PathBuf,
        step: ProjectStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_project();
        match self.host.draft_for_project(id, cx) {
            Some(mut d) => {
                d.step = step;
                let root = d.key.path.clone();
                self.draft = Some(d);
                // Its saved choices stand; don't suggest over them.
                self.safety_prepared = true;
                self.read_folder(root, false, cx);
                self.go(Screen::Project(step), window, cx);
            }
            None => self.open_folder(path, window, cx),
        }
    }

    /// Edits an onboarded project on Scan & Domains with the Split panel open on the
    /// Domain called `domain` (a Coordinator's id is its Domain's name, slugged).
    pub fn split_domain(
        &mut self,
        id: &str,
        path: PathBuf,
        domain: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_project(id, path, ProjectStep::Domains, window, cx);
        self.pending_split = Some(domain.to_string());
        cx.notify();
    }

    /// Opens the project steps on the current draft, or a new one.
    pub(crate) fn start_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.draft.as_ref().map(|d| d.step).unwrap_or_default();
        self.go(Screen::Project(step), window, cx);
    }

    // ---------------------------------------------------------------- chrome

    fn outer_steps(&self) -> Vec<OuterStep> {
        let added = self
            .agents
            .iter()
            .filter(|a| a.verification.is_added())
            .count();
        let verified = self.verified_agents().len();
        let agents_done = verified > 0;
        let in_project = matches!(self.screen, Screen::Project(_));
        let agents_status = if added == 0 {
            "Detect the CLIs on this Mac".to_string()
        } else if added > verified {
            format!("{verified} connected · {} needs sign-in", added - verified)
        } else {
            format!("{verified} connected")
        };
        let project_status = match (&self.draft, self.screen) {
            (Some(d), Screen::Project(step)) => {
                let _ = d;
                format!("{} {} of 6", step.label(), step.index() + 1)
            }
            (Some(d), _) => format!("{} (setting up)", d.name),
            (None, _) if agents_done => "Pick a folder to scan".into(),
            _ => "A repo, scanned into Domains".into(),
        };
        let current_agents = matches!(self.screen, Screen::Agents | Screen::AgentManual)
            || (self.screen == Screen::Welcome && !agents_done);
        vec![
            OuterStep {
                label: "Agents".into(),
                status: agents_status,
                mark: if current_agents {
                    StepMark::Current
                } else if agents_done {
                    StepMark::Done
                } else {
                    StepMark::Todo
                },
            },
            OuterStep {
                label: "Project".into(),
                status: project_status,
                mark: if in_project || (self.screen == Screen::Welcome && agents_done) {
                    StepMark::Current
                } else {
                    StepMark::Todo
                },
            },
            OuterStep {
                label: "Import & tools".into(),
                status: "optional · rules, MCP servers, skills".into(),
                mark: StepMark::Todo,
            },
            OuterStep {
                label: "First task".into(),
                status: "Command Center, composer focused".into(),
                mark: StepMark::Todo,
            },
        ]
    }

    fn sub_statuses(&self) -> Vec<String> {
        let Some(d) = self.draft.as_ref() else {
            return Vec::new();
        };
        vec![
            String::new(),
            draft::scan_label(d),
            if d.rules.is_empty() {
                String::new()
            } else {
                format!("{} rules", d.rules.len())
            },
            String::new(),
            String::new(),
            String::new(),
        ]
    }

    fn crumb(&self) -> (String, String) {
        let project = self
            .draft
            .as_ref()
            .filter(|_| matches!(self.screen, Screen::Project(_)))
            .map(|d| format!("{} (setting up)", d.name))
            .unwrap_or_else(|| "No project".into());
        let here = match self.screen {
            Screen::Welcome => "Welcome".to_string(),
            Screen::Agents => "Set up · Agents".into(),
            Screen::AgentManual => "Set up · Agents / Add manually".into(),
            Screen::Project(_) => "Set up · Project".into(),
        };
        (project, here)
    }

    fn step_of_four(&self) -> Option<usize> {
        match self.screen {
            Screen::Welcome => None,
            Screen::Agents | Screen::AgentManual => Some(1),
            Screen::Project(_) => Some(2),
        }
    }

    fn sidebar_hint(&self) -> &'static str {
        match self.screen {
            Screen::Welcome => {
                "You can quit at any point. Bellona reopens here, on the step you left."
            }
            Screen::Agents | Screen::AgentManual => {
                "An agent is any CLI, API or remote that can write code. Bellona runs them in their own worktrees; it never signs you in to a provider."
            }
            Screen::Project(ProjectStep::Folder) => {
                "A Project is one git repo. Bellona keeps its own files in .bellona/ inside it and never changes your code during setup."
            }
            Screen::Project(ProjectStep::Domains) => {
                "A Domain is one area of the code. Each gets a Coordinator that plans and dispatches Workers inside that area's files."
            }
            Screen::Project(ProjectStep::Routing) => {
                "Rules read top to bottom; the first match wins. Anything no rule matches goes to the default agent."
            }
            Screen::Project(ProjectStep::Safety) => {
                "Every Worker runs in its own git worktree. These settings decide what it may touch and how much it may spend."
            }
            Screen::Project(ProjectStep::Units) => {
                "Names and pieces are cosmetic. The three levels keep their roles whatever you call them, and the defaults are fine to launch with."
            }
            Screen::Project(ProjectStep::Review) => {
                "Launch writes .bellona/project.json and the files listed here. Nothing else in the repo changes."
            }
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut stepper = StepperSidebar::new(self.outer_steps())
            .on_outer({
                let view = cx.entity().downgrade();
                move |i, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if i == 0 {
                            this.go(Screen::Agents, window, cx);
                        }
                    });
                }
            })
            .on_inner({
                let view = cx.entity().downgrade();
                move |j, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(step) = ProjectStep::ALL.get(j) {
                            this.go(Screen::Project(*step), window, cx);
                        }
                    });
                }
            });
        if let Screen::Project(step) = self.screen {
            stepper = stepper.project(step, self.sub_statuses());
        }
        div()
            .w(px(264.))
            .flex_none()
            .h_full()
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .rounded(px(R_ISLAND))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.border)
            .child(stepper)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.sidebar_hint()),
            )
    }

    fn render_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (project, here) = self.crumb();
        div()
            .h(px(40.))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(div().text_color(theme.foreground).child(project))
            .child(div().text_color(theme.muted_foreground).child("/"))
            .child(div().text_color(theme.muted_foreground).child(here))
            .child(div().flex_1())
            .when_some(self.step_of_four(), |el, n| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Step {n} of 4")),
                )
            })
            .child(
                Button::new("setup-quit")
                    .xsmall()
                    .ghost()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(if self.screen == Screen::AgentManual {
                                "Back to detected"
                            } else {
                                "Quit setup"
                            })
                            .child(kbd("esc", &theme)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.screen == Screen::AgentManual {
                            this.on_back(&BackStep, window, cx);
                        } else {
                            cx.emit(SetupEvent::Quit);
                        }
                    })),
            )
    }

    /// The footer: Back · a note · secondary · the primary button.
    pub(crate) fn footer(
        &self,
        note: impl Into<SharedString>,
        secondary: Option<(SharedString, ViewAction)>,
        primary: (SharedString, bool),
        back: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let (label, enabled) = primary;
        div()
            .flex_none()
            .h(px(56.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(theme.border)
            .when(back, |el| {
                el.child(
                    Button::new("setup-back")
                        .small()
                        .ghost()
                        .label("Back")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.on_back(&BackStep, window, cx)),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.into()),
            )
            .when_some(secondary, |el, (label, f)| {
                el.child(
                    Button::new("setup-secondary")
                        .small()
                        .ghost()
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))),
                )
            })
            .child(
                Button::new("setup-primary")
                    .small()
                    .primary()
                    .disabled(!enabled)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(label)
                            .child(div().text_size(px(10.)).opacity(0.7).child("⏎")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.primary(window, cx))),
            )
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let verified = self.verified_agents();
        let resumed = !verified.is_empty();
        let names: Vec<String> = verified
            .iter()
            .take(3)
            .map(|a| a.display_name.clone())
            .collect();
        let (title, lead, cta) = if resumed {
            (
                "Welcome back. One step done, two to go.".to_string(),
                format!(
                    "Your agents are connected ({}). Next: add a project so the Orchestrator has somewhere to work.",
                    names.join(", ")
                ),
                "Continue with Project",
            )
        } else {
            (
                "Run your coding agents in parallel, safely.".to_string(),
                "Three short steps: connect the agents already on this Mac, add a project, give the Orchestrator its first task. About three minutes.".to_string(),
                "Start with agents",
            )
        };
        let steps = [
            (
                "Connect your agents",
                "Bellona looks for the coding-agent CLIs already on this Mac. Add the ones you use; no sign-in happens here.",
                "~30 s",
            ),
            (
                "Add a project",
                "Pick a repo. Bellona scans it into Domains (api, web, db…) and sets safe defaults for the Orchestrator.",
                "~2 min",
            ),
            (
                "Give the first task",
                "The Command Center opens with the composer ready. Importing rules, MCP servers and skills can wait.",
                "whenever",
            ),
        ];
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(px(56.))
                    .gap_6()
                    .max_w(px(760.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(theme.muted_foreground).child(lead)),
                    )
                    .child(div().flex().flex_col().gap_2().children(steps.iter().enumerate().map(
                        |(i, (t, d, time))| {
                            let done = resumed && i == 0;
                            div()
                                .flex()
                                .items_start()
                                .gap_3()
                                .p_3()
                                .rounded(px(13.))
                                .bg(theme.muted)
                                .border_1()
                                .border_color(theme.border)
                                .when(done, |el| el.opacity(0.6))
                                .child(
                                    div()
                                        .size(px(22.))
                                        .flex_none()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme.border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .child(if done { "✓".to_string() } else { (i + 1).to_string() }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(div().font_weight(FontWeight::SEMIBOLD).child(*t))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(*d),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(*time),
                                )
                        },
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                Button::new("welcome-cta")
                                    .primary()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(cta)
                                            .child(div().text_size(px(10.)).opacity(0.7).child("⏎")),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| this.primary(window, cx))),
                            )
                            .child(
                                Button::new("welcome-later")
                                    .ghost()
                                    .label("I'll do this later")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::Quit))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Nothing leaves this Mac during setup. Bellona never signs in to a provider for you."),
                    ),
            )
            .into_any_element()
    }

    fn render_confirm(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.confirm.as_ref()?;
        match confirm {
            Confirm::ReplaceDomains => {
                let changes = self.draft.as_ref().map(|d| d.domains.len()).unwrap_or(0);
                Some(
                    crate::components::ConfirmDialog::new(
                        "confirm-rescan",
                        "Replace your edited Domains?",
                        "A new scan proposes Domains from scratch. Your renames, globs and merges are lost.",
                        "Re-scan and replace",
                    )
                    .affected(format!("{changes} Domains you edited"))
                    .on_cancel(act(cx, |this, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    }))
                    .on_confirm(act(cx, |this, window, cx| {
                        this.confirm = None;
                        this.edit_draft(cx, |d| d.domains_edited = false);
                        this.rescan(true, window, cx);
                    }))
                    .into_any_element(),
                )
            }
        }
    }
}

impl Render for SetupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match self.screen {
            Screen::Welcome => self.render_welcome(cx),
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
