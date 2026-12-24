//! Moving through setup: Continue, Back and Quit, and starting, editing or clearing
//! a project.

use super::*;

impl SetupView {
    // ------------------------------------------------------------- navigation

    pub(super) fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.show(screen, window, cx);
        if let (Screen::Project(_), Some(d)) = (screen, self.draft.as_ref()) {
            let now = self.host.now();
            let _ = self.drafts.save(d, now);
        }
    }

    pub(super) fn on_continue(
        &mut self,
        _: &ContinueStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn project_continue(
        &mut self,
        step: ProjectStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn on_back(&mut self, _: &BackStep, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn on_quit(&mut self, _: &QuitSetup, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SetupEvent::Quit);
    }

    pub(super) fn on_choose_folder(
        &mut self,
        _: &ChooseFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
    pub(super) fn clear_project(&mut self) {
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
}
