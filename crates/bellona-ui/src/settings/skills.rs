use std::path::PathBuf;

use bellona_core::skills::{
    DiscoveredSkillItem, SkillSourceEntry, SkillTargetScope, create_skill_file,
    discover_all_skills, import_skill_file, import_skills_from_folder, import_skills_from_git,
    standard_cli_skill_dirs, target_dir_for_scope,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use crate::components::{SquircleCard, radius};
use crate::settings::SettingsStore;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkillImportTab {
    Git,
    Local,
    Create,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkillFilter {
    All,
    Project,
    Global,
    Provider,
}

const SKILL_PROVIDERS: &[(&str, &str)] = &[
    ("anthropic", "Claude"),
    ("openai", "Codex"),
    ("antigravity", "Antigravity"),
    ("gemini", "Gemini"),
    ("rovo", "Rovo"),
];

pub struct SkillsSettingsPage {
    filter: SkillFilter,
    import_tab: SkillImportTab,
    target_scope: SkillTargetScope,
    discovered: Vec<DiscoveredSkillItem>,
    cli_dirs: Vec<(&'static str, PathBuf)>,
    git_url_input: Entity<InputState>,
    new_name_input: Entity<InputState>,
    new_desc_input: Entity<InputState>,
    new_body_input: Entity<TextareaState>,
    busy: bool,
    status_banner: Option<(bool, String)>,
}

impl SkillsSettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let make = |window: &mut Window, cx: &mut App, ph: &str| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let settings = cx.global::<SettingsStore>().settings.clone();
        let default_scope = settings
            .active_project
            .map(|project_id| SkillTargetScope::Project { project_id })
            .unwrap_or(SkillTargetScope::Global);
        let discovered = discover_all_skills(&settings);
        let cli_dirs = standard_cli_skill_dirs();

        cx.new(|cx| Self {
            filter: SkillFilter::All,
            import_tab: SkillImportTab::Git,
            target_scope: default_scope,
            discovered,
            cli_dirs,
            git_url_input: make(
                window,
                cx,
                "https://github.com/owner/skills-repo or owner/repo",
            ),
            new_name_input: make(window, cx, "review-pr"),
            new_desc_input: make(window, cx, "Short description shown in / menu"),
            new_body_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(5)
                    .placeholder("Skill instructions…")
            }),
            busy: false,
            status_banner: None,
        })
    }

    pub fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        let settings = cx.global::<SettingsStore>().settings.clone();
        self.discovered = discover_all_skills(&settings);
        self.cli_dirs = standard_cli_skill_dirs();
        cx.notify();
    }

    fn resolved_target_dir(&self, cx: &App) -> Option<PathBuf> {
        let projects = &cx.global::<SettingsStore>().settings.projects;
        target_dir_for_scope(&self.target_scope, projects)
    }

    fn import_from_git(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let url = self.git_url_input.read(cx).value().trim().to_string();
        let Some(dest) = self.resolved_target_dir(cx) else {
            self.status_banner = Some((false, "Select a valid target scope first.".into()));
            cx.notify();
            return;
        };
        let scope = self.target_scope.clone();
        self.busy = true;
        self.status_banner = Some((true, format!("Cloning {url}…")));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let url_clone = url.clone();
            let dest_clone = dest.clone();
            let res = cx
                .background_spawn(async move { import_skills_from_git(&url_clone, &dest_clone) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(names) => {
                        cx.update_global::<SettingsStore, _>(|store, _| {
                            store.update(|s| {
                                s.skill_sources.push(SkillSourceEntry {
                                    id: Uuid::new_v4(),
                                    label: format!("Git: {url}"),
                                    path: dest.to_string_lossy().to_string(),
                                    origin_url: Some(url.clone()),
                                    scope: scope.clone(),
                                    enabled: true,
                                });
                            });
                        });
                        this.status_banner = Some((
                            true,
                            format!("Imported {} skill(s): {}", names.len(), names.join(", ")),
                        ));
                        this.refresh_skills(cx);
                    }
                    Err(err) => {
                        this.status_banner = Some((false, err.to_string()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn pick_folder_and_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(dest) = self.resolved_target_dir(cx) else {
            self.status_banner = Some((false, "Select a valid target scope first.".into()));
            cx.notify();
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Import Skills Folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(src) = picked.into_iter().next() else {
                return;
            };
            let res = cx
                .background_spawn(async move { import_skills_from_folder(&src, &dest) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(names) => {
                    this.status_banner = Some((
                        true,
                        format!("Imported {} skill(s): {}", names.len(), names.join(", ")),
                    ));
                    this.refresh_skills(cx);
                }
                Err(err) => {
                    this.status_banner = Some((false, err.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_file_and_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(dest) = self.resolved_target_dir(cx) else {
            self.status_banner = Some((false, "Select a valid target scope first.".into()));
            cx.notify();
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import SKILL.md File".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(src) = picked.into_iter().next() else {
                return;
            };
            let res = cx
                .background_spawn(async move { import_skill_file(&src, &dest) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(name) => {
                    this.status_banner = Some((true, format!("Imported skill `{name}`")));
                    this.refresh_skills(cx);
                }
                Err(err) => {
                    this.status_banner = Some((false, err.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn import_from_cli_dir(&mut self, src: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(dest) = self.resolved_target_dir(cx) else {
            self.status_banner = Some((false, "Select a valid target scope first.".into()));
            cx.notify();
            return;
        };
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { import_skills_from_folder(&src, &dest) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(names) => {
                        this.status_banner = Some((
                            true,
                            format!("Imported {} skill(s): {}", names.len(), names.join(", ")),
                        ));
                        this.refresh_skills(cx);
                    }
                    Err(err) => {
                        this.status_banner = Some((false, err.to_string()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn create_inline_skill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_name_input.read(cx).value().trim().to_string();
        let desc = self.new_desc_input.read(cx).value().trim().to_string();
        let body = self.new_body_input.read(cx).value().trim().to_string();
        if name.is_empty() || body.is_empty() {
            self.status_banner = Some((false, "Enter both a skill name and instructions.".into()));
            cx.notify();
            return;
        }
        let Some(dest) = self.resolved_target_dir(cx) else {
            self.status_banner = Some((false, "Select a valid target scope first.".into()));
            cx.notify();
            return;
        };
        match create_skill_file(&name, &desc, &body, &dest) {
            Ok(path) => {
                for input in [&self.new_name_input, &self.new_desc_input] {
                    input.update(cx, |st, cx| st.set_value(String::new(), window, cx));
                }
                self.new_body_input
                    .update(cx, |st, cx| st.set_value(String::new(), window, cx));
                self.status_banner = Some((true, format!("Created {}", path.display())));
                self.refresh_skills(cx);
            }
            Err(err) => {
                self.status_banner = Some((false, err.to_string()));
                cx.notify();
            }
        }
    }
}

impl Render for SkillsSettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let projects = cx.global::<SettingsStore>().settings.projects.clone();
        let disabled = cx
            .global::<SettingsStore>()
            .settings
            .disabled_skills
            .clone();

        let filtered: Vec<DiscoveredSkillItem> = self
            .discovered
            .iter()
            .filter(|item| match self.filter {
                SkillFilter::All => true,
                SkillFilter::Project => matches!(item.scope, SkillTargetScope::Project { .. }),
                SkillFilter::Global => matches!(item.scope, SkillTargetScope::Global),
                SkillFilter::Provider => matches!(item.scope, SkillTargetScope::Provider { .. }),
            })
            .cloned()
            .collect();

        v_flex()
            .size_full()
            .gap(px(16.0))
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Skills"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Manage skills loaded from your active project (.bellona/skills), global Bellona library, and provider folders. Toggle skills on or off or import new ones from Git, local folders, or Markdown files."),
                    ),
            )
            .child(
                SquircleCard::new()
                    .padding(px(16.0))
                    .child(
                        v_flex()
                            .gap(px(12.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .children([
                                                (SkillFilter::All, "All"),
                                                (SkillFilter::Project, "Project"),
                                                (SkillFilter::Global, "Global"),
                                                (SkillFilter::Provider, "Provider"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(ix, (flt, label))| {
                                                let active = self.filter == flt;
                                                Button::new(("skill-filter", ix))
                                                    .xsmall()
                                                    .when(active, |b| b.primary())
                                                    .when(!active, |b| b.outline())
                                                    .cursor_pointer()
                                                    .label(label)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.filter = flt;
                                                        cx.notify();
                                                    }))
                                            })),
                                    )
                                    .child(
                                        Button::new("skills-rescan")
                                            .xsmall()
                                            .ghost()
                                            .cursor_pointer()
                                            .icon(IconName::RefreshCw)
                                            .label("Rescan")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.refresh_skills(cx);
                                            })),
                                    ),
                            )
                            .when(filtered.is_empty(), |col| {
                                col.child(
                                    div()
                                        .py(px(12.0))
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("No skills found for this filter. Import or create a skill below."),
                                )
                            })
                            .children(filtered.into_iter().enumerate().map(|(ix, skill)| {
                                let enabled = !disabled
                                    .iter()
                                    .any(|d| d.eq_ignore_ascii_case(&skill.name));
                                let badge = skill.scope.short_badge(&projects);
                                let name_for_toggle = skill.name.clone();
                                let weak = cx.entity().downgrade();
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(radius::CONTROL)
                                    .bg(theme.secondary)
                                    .gap(px(10.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                Icon::new(IconName::Sparkles)
                                                    .size(px(15.0))
                                                    .text_color(if enabled {
                                                        theme.primary
                                                    } else {
                                                        theme.muted_foreground
                                                    }),
                                            )
                                            .child(
                                                v_flex()
                                                    .gap(px(2.0))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .child(
                                                                div()
                                                                    .text_sm()
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .font_family(theme.mono_font_family.clone())
                                                                    .child(format!("/{}", skill.name)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .px(px(6.0))
                                                                    .py(px(1.0))
                                                                    .rounded(radius::BADGE)
                                                                    .border_1()
                                                                    .border_color(theme.border)
                                                                    .text_xs()
                                                                    .text_color(theme.muted_foreground)
                                                                    .child(badge),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .truncate()
                                                            .child(format!(
                                                                "{} · {}",
                                                                skill.description, skill.source_label
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        Switch::new(("skill-switch", ix))
                                            .checked(enabled)
                                            .on_click(move |_, _, cx| {
                                                let name = name_for_toggle.clone();
                                                cx.update_global::<SettingsStore, _>(|store, _| {
                                                    store.update(|s| s.toggle_skill_enabled(&name));
                                                });
                                                let _ = weak.update(cx, |this, cx| {
                                                    this.refresh_skills(cx);
                                                });
                                            }),
                                    )
                            })),
                    ),
            )
            .child(
                SquircleCard::new()
                    .padding(px(16.0))
                    .child(
                        v_flex()
                            .gap(px(12.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Import or Create Skill"),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .children([
                                                (SkillImportTab::Git, "Git / GitHub"),
                                                (SkillImportTab::Local, "Local / CLI"),
                                                (SkillImportTab::Create, "Create New"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(ix, (tab, label))| {
                                                let active = self.import_tab == tab;
                                                Button::new(("skill-imp-tab", ix))
                                                    .xsmall()
                                                    .when(active, |b| b.primary())
                                                    .when(!active, |b| b.outline())
                                                    .cursor_pointer()
                                                    .label(label)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.import_tab = tab;
                                                        this.status_banner = None;
                                                        cx.notify();
                                                    }))
                                            })),
                                    ),
                            )
                            .child(self.render_scope_picker(&theme, cx))
                            .when(self.import_tab == SkillImportTab::Git, |col| {
                                col.child(labeled(
                                    "GitHub Repo or Git URL",
                                    &self.git_url_input,
                                    theme.muted_foreground,
                                ))
                                .child(
                                    h_flex().justify_end().child(
                                        Button::new("skill-git-import")
                                            .small()
                                            .primary()
                                            .cursor_pointer()
                                            .label(if self.busy {
                                                "Importing…"
                                            } else {
                                                "Import from Git"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.import_from_git(cx);
                                            })),
                                    ),
                                )
                            })
                            .when(self.import_tab == SkillImportTab::Local, |col| {
                                col.child(self.render_local_import(&theme, cx))
                            })
                            .when(self.import_tab == SkillImportTab::Create, |col| {
                                col.child(
                                    h_flex()
                                        .gap(px(10.0))
                                        .child(div().flex_1().child(labeled(
                                            "Skill Name (slash command)",
                                            &self.new_name_input,
                                            theme.muted_foreground,
                                        )))
                                        .child(div().flex_1().child(labeled(
                                            "Description",
                                            &self.new_desc_input,
                                            theme.muted_foreground,
                                        ))),
                                )
                                .child(
                                    v_flex()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Instructions (SKILL.md body)"),
                                        )
                                        .child(Textarea::new(&self.new_body_input)),
                                )
                                .child(
                                    h_flex().justify_end().child(
                                        Button::new("skill-create-btn")
                                            .small()
                                            .primary()
                                            .cursor_pointer()
                                            .label("Create Skill")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_inline_skill(window, cx);
                                            })),
                                    ),
                                )
                            })
                            .when_some(self.status_banner.clone(), |col, (ok, msg)| {
                                col.child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(radius::CONTROL)
                                        .bg(if ok { theme.success } else { theme.danger })
                                        .text_xs()
                                        .text_color(if ok {
                                            theme.success_foreground
                                        } else {
                                            theme.danger_foreground
                                        })
                                        .child(msg),
                                )
                            }),
                    ),
            )
    }
}

impl SkillsSettingsPage {
    fn render_scope_picker(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let projects = cx.global::<SettingsStore>().settings.projects.clone();
        let current = self.target_scope.clone();
        let current_label = current.label(&projects);

        let mut options: Vec<(String, SkillTargetScope)> = vec![(
            "Global (~/.bellona/skills)".into(),
            SkillTargetScope::Global,
        )];
        for proj in &projects {
            options.push((
                format!("Project · {} (.bellona/skills)", proj.name),
                SkillTargetScope::Project {
                    project_id: proj.id,
                },
            ));
        }
        for (prov_id, prov_name) in SKILL_PROVIDERS {
            options.push((
                format!("Provider · {prov_name}"),
                SkillTargetScope::Provider {
                    provider: (*prov_id).to_string(),
                },
            ));
        }

        v_flex()
            .gap(px(4.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Target Scope (Global, Project, or Provider-specific)"),
            )
            .child(
                Popover::new("skill-scope-popover")
                    .p(px(6.0))
                    .anchor(Anchor::TopLeft)
                    .trigger(
                        Button::new("skill-scope-dropdown")
                            .small()
                            .outline()
                            .cursor_pointer()
                            .icon(IconName::Folder)
                            .label(current_label)
                            .dropdown_caret(true),
                    )
                    .content(move |_, _window, cx| {
                        let t = cx.theme();
                        let pop_state = cx.entity().clone();
                        v_flex()
                            .min_w(px(280.0))
                            .max_h(px(300.0))
                            .overflow_y_scrollbar()
                            .gap(px(2.0))
                            .children(options.iter().enumerate().map(|(ix, (label, scope))| {
                                let checked = *scope == current;
                                let scope_clone = scope.clone();
                                let w = weak.clone();
                                let st = pop_state.clone();
                                ListItem::new(("skill-scope-opt", ix))
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(radius::CONTROL)
                                    .selected(checked)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| {
                                            this.target_scope = scope_clone.clone();
                                            cx.notify();
                                        });
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.foreground)
                                                    .child(label.clone()),
                                            )
                                            .when(checked, |row| {
                                                row.child(
                                                    Icon::new(IconName::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_local_import(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let cli_dirs = self.cli_dirs.clone();

        v_flex()
            .gap(px(10.0))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .flex_wrap()
                    .child(
                        Button::new("skill-pick-folder")
                            .small()
                            .outline()
                            .cursor_pointer()
                            .icon(IconName::Folder)
                            .label("Import Folder…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_folder_and_import(window, cx);
                            })),
                    )
                    .child(
                        Button::new("skill-pick-file")
                            .small()
                            .outline()
                            .cursor_pointer()
                            .icon(IconName::FileText)
                            .label("Import SKILL.md File…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_file_and_import(window, cx);
                            })),
                    )
                    .child(
                        Popover::new("skill-cli-popover")
                            .p(px(6.0))
                            .anchor(Anchor::TopLeft)
                            .trigger(
                                Button::new("skill-cli-dropdown")
                                    .small()
                                    .outline()
                                    .cursor_pointer()
                                    .icon(IconName::Sparkles)
                                    .label("Import from CLI Skills…")
                                    .dropdown_caret(true),
                            )
                            .content(move |_, _window, cx| {
                                let t = cx.theme();
                                let pop_state = cx.entity().clone();
                                if cli_dirs.is_empty() {
                                    return div()
                                        .min_w(px(240.0))
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .text_xs()
                                        .text_color(t.muted_foreground)
                                        .child("No ~/.claude, ~/.codex, ~/.gemini, or ~/.agents skill folders found")
                                        .into_any_element();
                                }
                                v_flex()
                                    .min_w(px(260.0))
                                    .max_h(px(280.0))
                                    .overflow_y_scrollbar()
                                    .gap(px(2.0))
                                    .children(cli_dirs.iter().enumerate().map(|(ix, (label, path))| {
                                        let w = weak.clone();
                                        let st = pop_state.clone();
                                        let p = path.clone();
                                        ListItem::new(("skill-cli-opt", ix))
                                            .w_full()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(radius::CONTROL)
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                                let _ = w.update(cx, |this, cx| {
                                                    this.import_from_cli_dir(p.clone(), cx);
                                                });
                                            })
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.foreground)
                                                    .child(*label),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Imported skills are copied into the selected Target Scope and immediately appear in the chat `/` menu."),
            )
    }
}

fn labeled(label: &'static str, state: &Entity<InputState>, label_color: Hsla) -> impl IntoElement {
    v_flex()
        .gap(px(4.0))
        .child(div().text_xs().text_color(label_color).child(label))
        .child(Input::new(state))
}
