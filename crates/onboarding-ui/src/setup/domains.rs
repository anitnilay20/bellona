//! Scan & Domains: the manifest scan gives Domains in under a second; an agent the user
//! picks refines them, streaming its work inline. The user edits the table (rename,
//! globs, merge, add, remove) while the board preview follows.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::capabilities::capabilities;
use onboarding_core::scan::{self, AI_TIMEOUT, PHASES, ScanEvent};
use onboarding_core::{
    Capability, ProjectDraft, ScanSource, ScanState, draft, identity, providers,
};
use std::collections::BTreeSet;

use super::{Confirm, Msg, SetupView, act, act_with, scroll_body};
use crate::components::{
    Activity, ActivityPanel, ActivityState, BoardPiece, BoardPreview, DomainRow, agent_identity,
    domain_header,
};
use crate::host::SetupEvent;
use crate::style::{R_CARD, bad, bad_bg, mono, note, ok};

/// The Split panel under a Domain: its pieces, which ones move, and the new name.
pub(crate) struct SplitState {
    pub ix: usize,
    /// The Domain's name when the panel opened (the panel closes if the list changes).
    pub of: String,
    pub pieces: Vec<(String, usize)>,
    pub moved: BTreeSet<String>,
    pub name: Entity<InputState>,
    pub error: Option<String>,
}

impl SetupView {
    /// Opens the Split panel on Domain `ix` (or closes it if it's open there).
    pub(crate) fn toggle_split(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.split.as_ref().is_some_and(|sp| sp.ix == ix) {
            self.split = None;
            cx.notify();
            return;
        }
        let Some(dom) = self.draft.as_ref().and_then(|d| d.domains.get(ix)).cloned() else {
            return;
        };
        let taken: Vec<String> = self
            .draft
            .as_ref()
            .map(|d| d.domains.iter().map(|x| x.name.clone()).collect())
            .unwrap_or_default();
        let mut n = 2;
        let mut suggested = format!("{}-2", dom.name);
        while taken.contains(&suggested) {
            n += 1;
            suggested = format!("{}-{n}", dom.name);
        }
        let name = cx.new(|cx| InputState::new(window, cx).default_value(suggested));
        self.split = Some(SplitState {
            ix,
            of: dom.name.clone(),
            pieces: scan::split_pieces(&dom.globs, &self.files),
            moved: BTreeSet::new(),
            name,
            error: None,
        });
        cx.notify();
    }

    /// Replaces piece `glob` with its subfolders, for a finer split.
    fn break_up_piece(&mut self, glob: &str, cx: &mut Context<Self>) {
        let Some(sp) = self.split.as_mut() else {
            return;
        };
        let Some(children) = scan::break_up(glob, &self.files) else {
            return;
        };
        if let Some(at) = sp.pieces.iter().position(|(g, _)| g == glob) {
            let moved = sp.moved.remove(glob);
            if moved {
                sp.moved.extend(children.iter().map(|(g, _)| g.clone()));
            }
            sp.pieces.splice(at..=at, children);
        }
        cx.notify();
    }

    fn apply_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sp) = self.split.as_ref() else {
            return;
        };
        let pieces: Vec<String> = sp.pieces.iter().map(|(g, _)| g.clone()).collect();
        let moved: Vec<String> = sp.moved.iter().cloned().collect();
        let name = sp.name.read(cx).value().to_string();
        let ix = sp.ix;
        let files = self.files.clone();
        let mut result = Err("Nothing to split.".to_string());
        self.edit_draft(cx, |d| {
            result = draft::split_domain(d, ix, &pieces, &moved, &name, &files);
        });
        match result {
            Ok(_) => {
                self.split = None;
                self.domain_sel.clear();
                self.domains_dirty = true;
                if let Some(d) = self.draft.clone() {
                    self.sync_domain_inputs(&d, window, cx);
                }
            }
            Err(e) => {
                if let Some(sp) = self.split.as_mut() {
                    sp.error = Some(e);
                }
            }
        }
        cx.notify();
    }

    /// The Split panel, shown under the Domain being split.
    fn split_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sp = self.split.as_ref()?;
        let theme = cx.theme().clone();
        let total: usize = sp.pieces.iter().map(|(_, n)| n).sum();
        let going: usize = sp
            .pieces
            .iter()
            .filter(|(g, _)| sp.moved.contains(g))
            .map(|(_, n)| n)
            .sum();
        let ready = !sp.moved.is_empty() && sp.moved.len() < sp.pieces.len();
        let rows = sp.pieces.iter().enumerate().map(|(i, (glob, n))| {
            let g = glob.clone();
            let g2 = glob.clone();
            let can_break = scan::break_up(glob, &self.files).is_some();
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .child(
                    Checkbox::new(SharedString::from(format!("split-piece-{i}")))
                        .checked(sp.moved.contains(glob))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            if let Some(sp) = this.split.as_mut() {
                                if *on {
                                    sp.moved.insert(g.clone());
                                } else {
                                    sp.moved.remove(&g);
                                }
                                sp.error = None;
                            }
                            cx.notify();
                        })),
                )
                .child(mono(glob.clone(), &theme).flex_1().min_w_0().text_sm())
                .child(
                    div()
                        .w(px(72.))
                        .text_right()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if *n == 1 {
                            "1 file".to_string()
                        } else {
                            format!("{n} files")
                        }),
                )
                .child(div().w(px(88.)).flex().justify_end().when(can_break, |el| {
                    el.child(
                        Button::new(SharedString::from(format!("split-break-{i}")))
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Subfolders ▸")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.break_up_piece(&g2, cx)),
                            ),
                    )
                }))
        });
        Some(
            div()
                .ml(px(30.))
                .mb_2()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(R_CARD))
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("Split {}", sp.of)))
                .child(note(
                    format!(
                        "Tick what moves to the new Domain. The rest stays with {}, which keeps its Coordinator and that Coordinator's history; the new Domain gets its own Coordinator when you save.",
                        sp.of
                    ),
                    &theme,
                ))
                .when(sp.pieces.len() < 2, |el| {
                    el.child(note(
                        "This Domain is a single folder with nothing under it to cut. Edit its globs to split it by hand.",
                        &theme,
                    ))
                })
                .child(div().flex().flex_col().children(rows))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child("New Domain"))
                        .child(
                            div()
                                .w(px(220.))
                                .child(gpui_kit::component::input::Input::new(&sp.name).field_sm().small()),
                        )
                        .child(note(format!("{going} of {total} files move"), &theme))
                        .child(div().flex_1())
                        .child(
                            Button::new("split-cancel").sm().quiet()
                                .ghost()
                                .label("Cancel")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.split = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("split-apply").sm().strong()
                                .primary()
                                .disabled(!ready)
                                .label("Split into 2 Domains")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| this.apply_split(window, cx))),
                        ),
                )
                .when_some(sp.error.clone(), |el, e| {
                    el.child(div().text_xs().text_color(bad(&theme)).child(e))
                })
                .into_any_element(),
        )
    }

    /// Agents that can scan a project (verified, with Scan projects).
    pub(crate) fn scan_agents(&self) -> Vec<(String, String)> {
        self.agents
            .iter()
            .filter(|a| a.verification.is_ok())
            .filter(|a| {
                capabilities(
                    a.kind,
                    &a.runs_on,
                    a.provider.as_deref().and_then(providers::get),
                )
                .has(Capability::ScanProjects)
            })
            .map(|a| (a.id.clone(), a.display_name.clone()))
            .collect()
    }

    /// Rebuilds the Domain inputs when the list changed shape (scan, merge, add, remove).
    pub(crate) fn sync_domain_inputs(
        &mut self,
        d: &ProjectDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.domain_inputs.len() == d.domains.len()
            && self
                .domain_inputs
                .iter()
                .zip(&d.domains)
                .all(|((n, _), dom)| n.read(cx).value().trim() == dom.name);
        if same && !self.domains_dirty {
            return;
        }
        self.domains_dirty = false;
        self.domain_inputs.clear();
        self.domain_subs.clear();
        self.glob_errors.clear();
        for (ix, dom) in d.domains.iter().enumerate() {
            let name_value = dom.name.clone();
            let globs_value = dom.globs.join(", ");
            let name = cx.new(|cx| InputState::new(window, cx).default_value(name_value));
            let globs = cx.new(|cx| InputState::new(window, cx).default_value(globs_value));
            self.domain_subs.push(cx.subscribe(
                &name,
                move |this: &mut Self, input, e: &InputEvent, cx| {
                    if let InputEvent::Change = e {
                        let v = input.read(cx).value().to_string();
                        this.edit_draft(cx, |d| draft::rename_domain(d, ix, &v));
                    }
                },
            ));
            self.domain_subs.push(cx.subscribe(
                &globs,
                move |this: &mut Self, input, e: &InputEvent, cx| {
                    if let InputEvent::Change = e {
                        let v = input.read(cx).value().to_string();
                        let files = this.files.clone();
                        let mut err = None;
                        this.edit_draft(cx, |d| {
                            if let Err(e) = draft::set_globs(d, ix, &v, &files) {
                                err = Some(e);
                            }
                        });
                        match err {
                            Some(e) => this.glob_errors.insert(ix, e),
                            None => this.glob_errors.remove(&ix),
                        };
                        cx.notify();
                    }
                },
            ));
            self.domain_inputs.push((name, globs));
        }
    }

    /// Nothing to do: edits apply as they're typed. Kept as the step's commit point.
    pub(crate) fn commit_domain_inputs(&mut self, _: &mut Context<Self>) {}

    /// Starts the AI scan with the chosen agent (or the first that can), if any.
    pub(crate) fn begin_scan(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.clone() else {
            return;
        };
        let agents = self.scan_agents();
        let agent_id = self
            .scan_agent
            .clone()
            .filter(|id| agents.iter().any(|(a, _)| a == id))
            .or_else(|| {
                d.default_agent
                    .clone()
                    .filter(|id| agents.iter().any(|(a, _)| a == id))
            })
            .or_else(|| agents.first().map(|(id, _)| id.clone()));
        let Some(spec) = agent_id.and_then(|id| self.agent(&id).cloned()) else {
            // No agent can scan: the manifest scan stands.
            self.edit_draft(cx, |d| {
                d.scan = ScanState::Done {
                    source: ScanSource::Manifest,
                }
            });
            return;
        };
        let root = d.key.path.clone();
        let manifest = scan::ManifestScan {
            domains: d.domains.clone(),
            ..Default::default()
        };
        let allowed: Vec<(String, String)> = self
            .agents
            .iter()
            .filter(|a| a.verification.is_added())
            .map(|a| (a.id.clone(), a.display_name.clone()))
            .collect();
        let prompt = scan::scan_prompt(&root, &manifest, &allowed);
        let Some(cmd) = self.host.agent_command(&spec, &prompt, &root) else {
            self.edit_draft(cx, |d| {
                d.scan = ScanState::FellBack {
                    error: format!("{} can't be run for a scan from here.", spec.display_name),
                }
            });
            return;
        };
        let command_line = display_command(&cmd);
        let mut activity = Activity::new(
            spec.display_name.clone(),
            agent_identity(&spec),
            format!("AI scan of {}", d.name),
        )
        .phases(PHASES);
        activity.command_line = Some(command_line.clone());
        self.activity = Some(activity);
        self.scan_output = vec![
            format!("AI scan of {} with {}", d.name, spec.display_name),
            format!("$ {command_line}"),
            String::new(),
        ];
        if self.scan_log {
            self.scan_log = false;
            self.open_scan_log(cx);
        }
        self.scan_agent = Some(spec.id.clone());
        let agent_id = spec.id.clone();
        let by = spec.display_name.clone();
        self.edit_draft(cx, |d| d.scan = ScanState::Running { agent: agent_id });
        let cancel = self.start_job(
            move |emit, cancel| {
                let mut out = String::new();
                let _ = scan::ai_scan(cmd, &root, AI_TIMEOUT, cancel, |e| {
                    if let ScanEvent::Stdout(line) = &e {
                        out.push_str(line);
                        out.push('\n');
                    }
                    emit(Msg::Scan(e));
                });
                let rules = scan::parse_ai_suggestions(&out, &allowed, &by);
                if !rules.is_empty() {
                    emit(Msg::Suggestions(rules));
                }
            },
            cx,
        );
        self.scan_cancel = Some(cancel);
    }

    /// Keeps a line of the scan's output, and shows it in the log tab if that's open.
    fn log_line(&mut self, line: String, cx: &mut Context<Self>) {
        const KEEP: usize = 5_000;
        if self.scan_output.len() >= KEEP {
            self.scan_output.remove(3);
        }
        self.scan_output.push(line.clone());
        if self.scan_log {
            cx.emit(SetupEvent::LogLine(line));
        }
    }

    /// Opens a Terminal tab that shows the scan's output so far, then follows it.
    pub(crate) fn open_scan_log(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else {
            return;
        };
        cx.emit(SetupEvent::OpenLog {
            title: format!("Scan · {}", d.name),
            cwd: Some(d.key.path.clone()),
            lines: self.scan_output.clone(),
        });
        self.scan_log = true;
    }

    /// Re-runs the AI scan; asks first if it would replace edited Domains.
    pub(crate) fn rescan(&mut self, force: bool, _: &mut Window, cx: &mut Context<Self>) {
        if !force && self.draft.as_ref().is_some_and(|d| d.domains_edited) {
            self.confirm = Some(Confirm::ReplaceDomains);
            cx.notify();
            return;
        }
        self.cancel_scan(cx);
        self.begin_scan(cx);
    }

    pub(crate) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.scan_cancel.take() {
            c.cancel();
        }
        if let Some(a) = self.activity.as_mut()
            && a.is_running()
        {
            a.state = ActivityState::Cancelled;
        }
        cx.notify();
    }

    pub(super) fn on_scan(&mut self, e: ScanEvent, cx: &mut Context<Self>) {
        match e {
            ScanEvent::Phase(p) => {
                if let Some(a) = self.activity.as_mut() {
                    a.set_phase(p);
                }
            }
            ScanEvent::Stdout(line) | ScanEvent::Stderr(line) => {
                if let Some(a) = self.activity.as_mut() {
                    a.push_line(line.clone());
                }
                self.log_line(line, cx);
            }
            ScanEvent::Done(domains) => {
                if let Some(a) = self.activity.as_mut() {
                    a.state = ActivityState::Done;
                }
                self.log_line(format!("\n— Scan finished: {} Domains.", domains.len()), cx);
                self.scan_cancel = None;
                let mut kept = None;
                self.edit_draft(cx, |d| {
                    kept = draft::apply_scan(d, domains, true);
                    d.scan = ScanState::Done {
                        source: ScanSource::Ai,
                    };
                });
                self.scan_changes = kept;
                if kept.is_none() {
                    self.domains_dirty = true;
                }
            }
            ScanEvent::Failed(error) => {
                let cancelled = self
                    .activity
                    .as_ref()
                    .is_some_and(|a| a.state == ActivityState::Cancelled);
                if let Some(a) = self.activity.as_mut()
                    && !cancelled
                {
                    a.state = ActivityState::Failed(error.clone());
                }
                self.log_line(
                    if cancelled {
                        "\n— Scan cancelled.".to_string()
                    } else {
                        format!("\n— Scan failed: {error}")
                    },
                    cx,
                );
                self.scan_cancel = None;
                self.edit_draft(cx, |d| {
                    d.scan = if cancelled {
                        ScanState::Done {
                            source: ScanSource::Manifest,
                        }
                    } else if d.domains.is_empty() {
                        ScanState::Failed { error }
                    } else {
                        ScanState::FellBack { error }
                    };
                });
            }
        }
        cx.notify();
    }

    fn scan_agent_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.scan_agents();
        let current = self
            .scan_agent
            .clone()
            .or_else(|| agents.first().map(|(id, _)| id.clone()));
        let label = current
            .as_deref()
            .and_then(|id| self.agent(id))
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "No agent can scan".into());
        if agents.is_empty() {
            return note(label, &cx.theme().clone()).into_any_element();
        }
        let view = cx.entity().downgrade();
        Button::new("scan-agent")
            .sm()
            .label(format!("{label} ▾"))
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in &agents {
                    let id = id.clone();
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(current.as_deref() == Some(id.as_str()))
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.scan_agent = Some(id.clone());
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    pub(super) fn render_domains(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        if let Some(d) = self.draft.clone() {
            self.sync_domain_inputs(&d, window, cx);
        }
        let Some(d) = self.draft.clone() else {
            return div().into_any_element();
        };
        let scanning = matches!(d.scan, ScanState::Running { .. });
        let scan_name = self
            .scan_agent
            .clone()
            .or_else(|| self.scan_agents().first().map(|(id, _)| id.clone()))
            .as_deref()
            .and_then(|id| self.agent(id))
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "the agent".into());
        let lead = if scanning {
            format!(
                "{scan_name} is reading the repo. The manifest scan already found {} Domains; the AI pass refines names and globs.",
                d.domains.len()
            )
        } else {
            "Edit the Domains before anything is saved: rename, change globs, merge two, or add one. The board on the right is what the Command Center will show.".into()
        };
        let ai_line: Option<(String, Hsla)> = match &d.scan {
            ScanState::NotRun => None,
            ScanState::Running { .. } => Some((
                format!("AI scan · {scan_name} · running"),
                theme.muted_foreground,
            )),
            ScanState::Done {
                source: ScanSource::Ai,
            } => Some((
                match self.scan_changes {
                    Some(n) => format!(
                        "AI scan · {scan_name} · finished · {n} changes not applied (you edited the Domains)"
                    ),
                    None => format!("AI scan · {scan_name} ✓"),
                },
                ok(&theme),
            )),
            ScanState::Done {
                source: ScanSource::Manifest,
            } => Some(("Manifest scan only".into(), theme.muted_foreground)),
            ScanState::FellBack { .. } => Some(("AI scan failed · fell back".into(), bad(&theme))),
            ScanState::Failed { .. } => Some(("AI scan failed".into(), bad(&theme))),
        };
        // A split asked for from outside (the Command Center) opens once files are read.
        if let Some(want) = self.pending_split.clone()
            && !self.reading_folder
        {
            self.pending_split = None;
            if let Some(ix) = d
                .domains
                .iter()
                .position(|x| x.name == want || slug(&x.name) == slug(&want))
            {
                self.split = None;
                self.toggle_split(ix, window, cx);
            }
        }
        // The panel belongs to a Domain; if the list moved under it, close it.
        if self
            .split
            .as_ref()
            .is_some_and(|sp| d.domains.get(sp.ix).is_none_or(|x| x.name != sp.of))
        {
            self.split = None;
        }
        let sel: Vec<usize> = self.domain_sel.iter().copied().collect();
        let split_at = self.split.as_ref().map(|sp| sp.ix);
        let mut split_panel = self.split_panel(cx);
        let rows: Vec<AnyElement> = d
            .domains
            .iter()
            .enumerate()
            .filter_map(|(ix, dom)| {
                let (name, globs) = self.domain_inputs.get(ix)?.clone();
                let panel = if split_at == Some(ix) {
                    split_panel.take()
                } else {
                    None
                };
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            DomainRow::new(
                                format!("domain-{ix}"),
                                identity::domain_color(dom.colour_slot),
                                name,
                                globs,
                                dom.file_count,
                            )
                            .selected(self.domain_sel.contains(&ix))
                            .error(self.glob_errors.get(&ix).cloned())
                            .on_select(act_with(cx, move |this, on: &bool, _, cx| {
                                if *on {
                                    this.domain_sel.insert(ix);
                                } else {
                                    this.domain_sel.remove(&ix);
                                }
                                cx.notify();
                            }))
                            .splitting(split_at == Some(ix))
                            .on_split(act(cx, move |this, window, cx| {
                                this.toggle_split(ix, window, cx)
                            }))
                            .on_remove(act(
                                cx,
                                move |this, window, cx| {
                                    this.edit_draft(cx, |d| draft::remove_domain(d, ix));
                                    this.domain_sel.clear();
                                    this.domains_dirty = true;
                                    if let Some(d) = this.draft.clone() {
                                        this.sync_domain_inputs(&d, window, cx);
                                    }
                                },
                            )),
                        )
                        .children(panel)
                        .into_any_element(),
                )
            })
            .collect();
        let activity = self.activity.clone().filter(|_| scanning).map(|a| {
            let view = cx.entity().downgrade();
            let view2 = view.clone();
            ActivityPanel::new("scan-activity", a)
                .on_cancel(move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.cancel_scan(cx));
                })
                .on_terminal(move |_, cx| {
                    let _ = view2.update(cx, |this, cx| this.open_scan_log(cx));
                })
        });
        let fallback = match &d.scan {
            ScanState::FellBack { error } => Some((
                "Used the quick manifest scan because the AI scan failed".to_string(),
                format!(
                    "{error} The {} Domains below come from manifests only; names and globs may be coarse.",
                    d.domains.len()
                ),
            )),
            ScanState::Failed { error } => Some((
                "Both scans failed".to_string(),
                format!("{error} Add Domains by hand, or fix the cause and retry."),
            )),
            _ => None,
        };
        let pieces: Vec<(String, BoardPiece)> = d
            .domains
            .iter()
            .map(|dom| {
                (
                    dom.name.clone(),
                    BoardPiece::Builtin(identity::domain_color(dom.colour_slot)),
                )
            })
            .collect();
        let orch_name = d.units[0].name.clone();
        let n_domains = d.domains.len();
        let left = scroll_body("domains-body")
            .child(crate::style::heading("Scan & Domains", lead, &theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Scan"))
                    .child(self.scan_agent_picker(cx))
                    .child(div().flex_1())
                    .when(scanning, |el| {
                        el.child(
                            Button::new("scan-cancel").sm().quiet()
                                .ghost()
                                .label("Cancel scan")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_scan(cx))),
                        )
                    })
                    .when(!scanning && !self.scan_agents().is_empty(), |el| {
                        el.child(
                            Button::new("scan-rescan").sm()
                                .label(if matches!(d.scan, ScanState::NotRun) { "Run AI scan" } else { "Re-scan" })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| this.rescan(false, window, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .when_some(self.manifest_note.clone(), |el, n| {
                        el.child(div().text_xs().text_color(ok(&theme)).child(format!("✓ {n}")))
                    })
                    .when_some(ai_line, |el, (t, c)| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(c).child(t))
                                .when(!scanning && self.scan_output.len() > 3, |el| {
                                    el.child(
                                        Button::new("scan-output").sm().quiet()
                                            .ghost()
                                            .label("Show output")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| this.open_scan_log(cx))),
                                    )
                                }),
                        )
                    }),
            )
            .children(activity)
            .when_some(fallback, |el, (title, body)| {
                let failed_all = matches!(d.scan, ScanState::Failed { .. });
                el.child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded(px(R_CARD))
                        .bg(bad_bg(&theme))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(bad(&theme)).child(title))
                        .child(div().text_sm().child(body))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    Button::new("scan-retry").sm()
                                        .label("Retry AI scan")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| this.rescan(true, window, cx))),
                                )
                                .when(failed_all, |el| {
                                    el.child(
                                        Button::new("scan-add-by-hand").sm().strong()
                                            .primary()
                                            .label("Add a Domain")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| this.add_domain(window, cx))),
                                    )
                                }),
                        ),
                )
            })
            .when_some(d.folder.as_ref().filter(|f| !f.stack_hints.is_empty()), |el, f| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Stack:")
                        .children(f.stack_hints.iter().map(|h| {
                            mono(h.clone(), &theme).px_1p5().rounded(px(6.)).bg(theme.muted)
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("Domains · {n_domains}")))
                    .child(note("one Coordinator each", &theme))
                    .child(div().flex_1())
                    .when(sel.len() >= 2, |el| {
                        el.child(
                            Button::new("domains-merge").sm()
                                .label(format!("Merge {} selected", sel.len()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| this.merge_selected(window, cx))),
                        )
                    })
                    .child(
                        Button::new("domains-add").sm().quiet()
                            .ghost()
                            .label("+ Add Domain")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.add_domain(window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(domain_header(cx))
                    .children(rows)
                    .when(n_domains == 0, |el| {
                        el.child(note("No Domains yet. Add one, or retry the scan.", &theme).p_3())
                    }),
            )
            .child(note(
                "Tip: select two rows to merge them, or Split one to move some of its folders into a new Domain. You can do both later from Settings › Projects or a Coordinator's screen. Files outside every glob stay with the Orchestrator.",
                &theme,
            ));
        let right = div()
            .w(px(340.))
            .flex_none()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .border_l_1()
            .border_color(theme.border)
            .child(note("Live preview · updates as you edit", &theme))
            .child(
                BoardPreview::new(
                    "domains-board",
                    (orch_name, BoardPiece::Builtin(identity::color(0))),
                )
                .coordinators(pieces)
                .height(300.)
                .caption(format!(
                    "{n_domains} Coordinators · Workers appear when a task runs"
                )),
            );
        let can = !d.domains.is_empty();
        let note_text = if scanning {
            "You can continue while the AI scan runs; it updates the Domains if you haven't edited them".to_string()
        } else if can {
            format!("{n_domains} Domains · saved to .bellona/project.json at launch")
        } else {
            "Add at least one Domain".into()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(left).child(right))
            .child(self.footer(
                note_text,
                None,
                ("Continue to Agents & routing".into(), can),
                true,
                cx,
            ))
            .into_any_element()
    }

    fn merge_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sel: Vec<usize> = self.domain_sel.iter().copied().collect();
        self.edit_draft(cx, |d| {
            draft::merge_domains(d, &sel);
        });
        self.domain_sel.clear();
        self.domains_dirty = true;
        if let Some(d) = self.draft.clone() {
            self.sync_domain_inputs(&d, window, cx);
        }
    }

    pub(crate) fn add_domain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_draft(cx, draft::add_domain);
        self.domains_dirty = true;
        if let Some(d) = self.draft.clone() {
            self.sync_domain_inputs(&d, window, cx);
        }
    }
}

/// The scan's command for its log: the program and arguments, with the long prompt cut.
fn display_command(cmd: &std::process::Command) -> String {
    let quote = |a: &str| {
        if a.is_empty() || a.contains(char::is_whitespace) || a.contains(['"', '\'', '$']) {
            format!("'{}'", a.replace('\'', "'\\''"))
        } else {
            a.to_string()
        }
    };
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|a| {
            let a = a.to_string_lossy();
            if a.chars().count() > 120 || a.contains('\n') {
                format!("<prompt, {} characters>", a.chars().count())
            } else {
                quote(&a)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Domain name as a Coordinator id (`Review Engine` → `review-engine`).
fn slug(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .replace(|c: char| !c.is_alphanumeric(), "-")
}
