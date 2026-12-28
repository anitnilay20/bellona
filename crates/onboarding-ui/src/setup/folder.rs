//! Add a project · Folder: pick or drop a repo. Bellona only reads it; the edge states
//! (already onboarded, not a git repo, an unreadable project.json, a huge monorepo) each
//! say what happens and offer the fix.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::draft;
use onboarding_core::path::tilde;
use onboarding_core::scan::{self, GROUP_THRESHOLD};
use onboarding_core::{ExistingState, FolderInfo, ProjectDraft, ProjectStep};

use super::{Msg, SetupView, act, scroll_body};
use crate::components::FolderDropZone;
use crate::host::SetupEvent;
use crate::style::{R_CARD, bad, bad_bg, note, warn, warn_bg};

impl SetupView {
    pub(crate) fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add this project".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.read_folder(path, true, cx));
        })
        .detach();
    }

    /// Reads the folder (and its manifests) in the background. `fresh`: it was just
    /// chosen, so a draft for another folder is set aside.
    pub(crate) fn read_folder(&mut self, path: PathBuf, fresh: bool, cx: &mut Context<Self>) {
        if !path.is_dir() {
            return;
        }
        if fresh && self.draft.as_ref().is_none_or(|d| d.key.path != path) {
            let found = self.drafts.find(&path, None);
            self.draft = Some(found.unwrap_or_else(|| ProjectDraft::new(path.clone())));
            self.domain_inputs.clear();
            self.domain_sel.clear();
            self.activity = None;
        }
        self.reading_folder = true;
        self.start_job(
            move |emit, _| {
                let info = scan::folder_info(&path);
                let files = scan::files(&path);
                emit(Msg::Folder(path.clone(), info, files));
                emit(Msg::Manifest(scan::manifest_scan(&path)));
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn on_folder(
        &mut self,
        path: PathBuf,
        info: FolderInfo,
        files: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.reading_folder = false;
        if self.draft.as_ref().is_none_or(|d| d.key.path != path) {
            return;
        }
        self.files = Rc::new(files);
        let remote = info.remote.clone();
        self.edit_draft(cx, |d| {
            // Re-configure keeps going even though the folder is onboarded.
            let reconfiguring = matches!(
                d.folder.as_ref().map(|f| &f.existing),
                Some(ExistingState::None)
            ) && matches!(info.existing, ExistingState::Onboarded { .. })
                && d.step > ProjectStep::Folder;
            let mut info = info;
            if reconfiguring {
                info.existing = ExistingState::None;
            }
            d.key.remote = remote;
            d.folder = Some(info);
            if d.import.files.is_empty() {
                d.import = scan::import_candidates(&d.key.path);
            }
        });
    }

    pub(super) fn on_manifest(&mut self, m: scan::ManifestScan, cx: &mut Context<Self>) {
        let grouped = m.grouped;
        let packages = m.packages.len();
        self.manifest_note = Some(format!(
            "Manifest scan · {:.1} s",
            m.elapsed_ms as f32 / 1000.
        ));
        let had = self.draft.as_ref().is_some_and(|d| !d.domains.is_empty());
        self.edit_draft(cx, |d| {
            if !had {
                draft::apply_scan(d, m.domains.clone(), false);
            }
        });
        if grouped {
            self.manifest_note = Some(format!(
                "{packages} packages grouped into {} Domains",
                self.draft.as_ref().map(|d| d.domains.len()).unwrap_or(0)
            ));
        }
        self.huge = grouped.then_some(packages).filter(|n| *n > GROUP_THRESHOLD);
    }

    fn folder_note(&self) -> String {
        let Some(d) = self.draft.as_ref() else {
            return "Choose a folder to continue".into();
        };
        match d.folder.as_ref() {
            None => "Reading the folder…".into(),
            Some(f) => match &f.existing {
                ExistingState::Onboarded { .. } => {
                    "Open the existing project or re-configure it".into()
                }
                ExistingState::BrokenJson { .. } => {
                    "Fix or move aside .bellona/project.json to continue".into()
                }
                ExistingState::None if !f.is_git => {
                    "Continue works, with Workers disabled until the folder is a git repo".into()
                }
                ExistingState::None => "Nothing is written yet".into(),
            },
        }
    }

    fn edge_card(
        &self,
        title: &str,
        body: String,
        tone: (Hsla, Hsla),
        actions: Vec<(&'static str, bool, super::ViewAction)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(R_CARD))
            .bg(tone.1)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone.0)
                    .child(title.to_string()),
            )
            .child(div().text_sm().text_color(theme.foreground).child(body))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(
                        actions
                            .into_iter()
                            .enumerate()
                            .map(|(i, (label, primary, f))| {
                                let b = Button::new(SharedString::from(format!("edge-{i}")))
                                    .sm()
                                    .label(label)
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| f(this, window, cx)),
                                    );
                                if primary { b.primary() } else { b.outline() }
                            }),
                    ),
            )
    }

    pub(super) fn render_folder(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let chosen = self
            .draft
            .as_ref()
            .and_then(|d| d.folder.clone().map(|f| (d.key.path.clone(), f)));
        let path = self.draft.as_ref().map(|d| d.key.path.clone());
        let edge: Option<Div> = chosen.as_ref().and_then(|(p, f)| {
            let p = p.clone();
            match &f.existing {
                ExistingState::Onboarded { domains, default_agent } => {
                    let agent = default_agent
                        .as_deref()
                        .and_then(|id| self.agent(id))
                        .map(|a| a.display_name.clone())
                        .or(default_agent.clone())
                        .map(|n| format!(" · default agent {n}"))
                        .unwrap_or_default();
                    let open_path = p.clone();
                    Some(self.edge_card(
                        "This folder is already a Bellona project",
                        format!("{domains} Domains{agent}. Open it, or re-run the scan and keep its rules."),
                        (theme.foreground, theme.muted),
                        vec![
                            (
                                "Open project",
                                true,
                                Rc::new(move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                    cx.emit(SetupEvent::OpenCommandCenter {
                                        path: open_path.clone(),
                                        first_task: false,
                                    })
                                }),
                            ),
                            (
                                "Re-configure",
                                false,
                                Rc::new(|this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                    this.edit_draft(cx, |d| {
                                        if let Some(f) = d.folder.as_mut() {
                                            f.existing = ExistingState::None;
                                        }
                                    })
                                }),
                            ),
                        ],
                        cx,
                    ))
                }
                ExistingState::BrokenJson { line, msg } => {
                    let ide = p.join(".bellona").join("project.json");
                    let aside = p.clone();
                    Some(self.edge_card(
                        ".bellona/project.json can't be read",
                        format!(
                            "line {line}: {msg}. Bellona won't overwrite it. Fix it in the IDE, or move it aside and start fresh (the old file is kept as project.json.bak)."
                        ),
                        (bad(&theme), bad_bg(&theme)),
                        vec![
                            (
                                "Open in IDE",
                                false,
                                Rc::new(move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                    cx.emit(SetupEvent::OpenIde { path: ide.clone() })
                                }),
                            ),
                            (
                                "Move aside",
                                true,
                                Rc::new(move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                    match scan::move_aside(&aside) {
                                        Ok(_) => this.read_folder(aside.clone(), false, cx),
                                        Err(e) => {
                                            this.launch_error = Some(format!("Couldn't move it aside: {e}"));
                                            cx.notify();
                                        }
                                    }
                                }),
                            ),
                        ],
                        cx,
                    ))
                }
                ExistingState::None if !f.is_git => {
                    let init = p.clone();
                    Some(self.edge_card(
                        "Workers need git worktrees",
                        "Without a repo, agents can chat and read the folder, but the Orchestrator can't run Workers in isolation or open PRs.".into(),
                        (warn(&theme), warn_bg(&theme)),
                        vec![(
                            "Run git init here",
                            true,
                            Rc::new(move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                match scan::git_init(&init) {
                                    Ok(()) => this.read_folder(init.clone(), false, cx),
                                    Err(e) => {
                                        this.launch_error = Some(e);
                                        cx.notify();
                                    }
                                }
                            }),
                        )],
                        cx,
                    ))
                }
                ExistingState::None => None,
            }
        });
        let huge = self.huge;
        let recents: Vec<(String, PathBuf, bool)> = {
            let mut list: Vec<(String, PathBuf, bool)> = self
                .drafts
                .all()
                .into_iter()
                .filter(|d| Some(&d.key.path) != path.as_ref())
                .map(|d| (d.name.clone(), d.key.path.clone(), false))
                .collect();
            list.extend(
                self.host
                    .projects(cx)
                    .into_iter()
                    .map(|p| (p.name.clone(), p.path.clone(), true)),
            );
            list.truncate(4);
            list
        };
        let drop = FolderDropZone::new("folder-drop")
            .chosen(chosen.clone())
            .on_choose(act(cx, |this, window, cx| this.choose_folder(window, cx)))
            .on_drop({
                let view = cx.entity().downgrade();
                move |p, _, cx| {
                    let _ = view.update(cx, |this, cx| this.read_folder(p, true, cx));
                }
            });
        let body = scroll_body("folder-body")
            .child(crate::style::heading(
                "Add a project",
                "Pick the repo the Orchestrator will work in. Monorepos are fine; the next step splits it into Domains.",
                &theme,
            ))
            .child(drop)
            .when(self.reading_folder, |el| el.child(note("Reading the folder…", &theme)))
            .when_some(edge, |el, e| el.child(e))
            .when_some(huge, |el, n| {
                el.child(self.edge_card(
                    "Large monorepo",
                    format!("{n} workspace packages found. The scan proposes groups so you don't end up with {n} Coordinators; you can split them later."),
                    (theme.foreground, theme.muted),
                    vec![],
                    cx,
                ))
            })
            .when(chosen.is_none(), |el| {
                el.child(note(
                    "Bellona reads the folder to find manifests and domains. Nothing is written until you launch.",
                    &theme,
                ))
            })
            .when(!recents.is_empty() && chosen.is_none(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Recent folders"))
                        .children(recents.into_iter().enumerate().map(|(i, (name, p, onboarded))| {
                            let pick = p.clone();
                            div()
                                .id(SharedString::from(format!("recent-{i}")))
                                .h(px(36.))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .rounded(px(8.))
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.muted))
                                .press()
                                .on_click(cx.listener(move |this, _, _, cx| this.read_folder(pick.clone(), true, cx)))
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name))
                                .child(crate::style::mono(tilde(&p), &theme).text_color(theme.muted_foreground))
                                .child(div().flex_1())
                                .when(onboarded, |el| el.child(note("already a project", &theme)))
                                .when(!onboarded, |el| el.child(note("setting up", &theme)))
                        })),
                )
            })
            .when_some(self.launch_error.clone(), |el, e| {
                el.child(div().text_sm().text_color(bad(&theme)).child(e))
            })
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_3()
                    .child(side_note(
                        "What happens next",
                        "Bellona reads manifests (Cargo, npm/pnpm workspaces, apps|packages|services|crates/*) in under a second, then asks an agent you pick to refine the Domains. You edit the result before anything is saved.",
                        cx,
                    ))
                    .child(side_note(
                        "What Bellona writes",
                        ".bellona/project.json in the repo (domains, routing, protected paths; safe to commit) and personal settings outside it (budgets, accounts). Removing the project later deletes only Bellona's data.",
                        cx,
                    )),
            );
        let ok = self
            .draft
            .as_ref()
            .is_some_and(|d| draft::can_continue(d).is_ok());
        let note_text = self.folder_note();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(
                note_text,
                None,
                ("Continue to Scan".into(), ok && !self.reading_folder),
                true,
                cx,
            ))
            .into_any_element()
    }
}

fn side_note(title: &'static str, body: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(R_CARD))
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(body),
        )
}
