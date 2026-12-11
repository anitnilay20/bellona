use std::path::{Path, PathBuf};
use std::sync::Arc;

use bellona_core::{CoreEngine, WorkerEvent};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::components::{colors, radius};

#[derive(Clone)]
pub struct FileEntry {
    pub rel_path: SharedString,
    pub abs_path: PathBuf,
    pub name: SharedString,
    pub depth: usize,
    pub is_dir: bool,
}

#[derive(Clone)]
pub struct OpenTab {
    pub rel_path: SharedString,
    pub abs_path: PathBuf,
    pub title: SharedString,
    pub dirty: bool,
}

pub struct IdeWorkspace {
    engine: Arc<CoreEngine>,
    files: Vec<FileEntry>,
    open_tabs: Vec<OpenTab>,
    active_tab: usize,
    editor: Entity<EditorState>,
    terminal_open: bool,
    terminal_lines: Vec<SharedString>,
    terminal_running: bool,
    status_msg: Option<SharedString>,
}

impl IdeWorkspace {
    pub fn new(engine: Arc<CoreEngine>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut files = Vec::new();
        collect_workspace_files(&engine.repo_root, &engine.repo_root, 0, &mut files);

        let initial_path = engine.repo_root.join("crates/bellona-core/src/lib.rs");
        let (rel, abs, title, content, lang) = if initial_path.is_file() {
            let txt = std::fs::read_to_string(&initial_path).unwrap_or_default();
            (
                SharedString::from("crates/bellona-core/src/lib.rs"),
                initial_path,
                SharedString::from("lib.rs"),
                txt,
                "rust",
            )
        } else {
            (
                SharedString::from("Cargo.toml"),
                engine.repo_root.join("Cargo.toml"),
                SharedString::from("Cargo.toml"),
                std::fs::read_to_string(engine.repo_root.join("Cargo.toml")).unwrap_or_default(),
                "toml",
            )
        };

        let editor = cx.new(|cx| {
            let mut st = EditorState::new(window, cx).language(lang);
            st.set_value(&content, window, cx);
            st
        });

        let open_tabs = vec![OpenTab {
            rel_path: rel,
            abs_path: abs,
            title,
            dirty: false,
        }];

        Self {
            engine,
            files,
            open_tabs,
            active_tab: 0,
            editor,
            terminal_open: true,
            terminal_lines: vec![
                "Bellona Integrated Terminal ready. Click Run Check to execute in workspace.".into(),
            ],
            terminal_running: false,
            status_msg: None,
        }
    }

    pub fn open_file(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.files.get(idx).cloned() else {
            return;
        };
        if entry.is_dir {
            return;
        }

        if let Some(existing) = self
            .open_tabs
            .iter()
            .position(|t| t.abs_path == entry.abs_path)
        {
            self.switch_tab(existing, window, cx);
            return;
        }

        let content = std::fs::read_to_string(&entry.abs_path)
            .unwrap_or_else(|e| format!("// Unable to read file: {e}"));
        let lang = detect_language(&entry.abs_path);

        self.open_tabs.push(OpenTab {
            rel_path: entry.rel_path,
            abs_path: entry.abs_path,
            title: entry.name,
            dirty: false,
        });
        self.active_tab = self.open_tabs.len() - 1;
        self.editor.update(cx, |ed, cx| {
            ed.set_highlighter(lang, cx);
            ed.set_value(&content, window, cx);
        });
        self.status_msg = None;
        cx.notify();
    }

    pub fn switch_tab(&mut self, tab_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.open_tabs.get(tab_idx).cloned() else {
            return;
        };
        self.active_tab = tab_idx;
        let content = std::fs::read_to_string(&tab.abs_path).unwrap_or_default();
        let lang = detect_language(&tab.abs_path);
        self.editor.update(cx, |ed, cx| {
            ed.set_highlighter(lang, cx);
            ed.set_value(&content, window, cx);
        });
        cx.notify();
    }

    pub fn save_active_file(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.open_tabs.get_mut(self.active_tab) else {
            return;
        };
        let text = self.editor.read(cx).value().to_string();
        match std::fs::write(&tab.abs_path, text) {
            Ok(_) => {
                tab.dirty = false;
                self.status_msg = Some(format!("Saved {}", tab.title).into());
            }
            Err(e) => {
                self.status_msg = Some(format!("Save failed: {e}").into());
            }
        }
        cx.notify();
    }

    pub fn run_terminal_check(&mut self, cx: &mut Context<Self>) {
        if self.terminal_running {
            return;
        }
        self.terminal_open = true;
        self.terminal_running = true;
        self.terminal_lines.clear();
        self.terminal_lines
            .push("$ cargo check -p bellona-core".into());
        cx.notify();

        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerEvent>(64);
            let eng = engine.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio rt");
                let _ = rt.block_on(eng.run_live_check(
                    "ide-terminal",
                    vec![
                        "cargo".into(),
                        "check".into(),
                        "-p".into(),
                        "bellona-core".into(),
                    ],
                    tx,
                ));
            });

            while let Some(ev) = rx.recv().await {
                let ok = this
                    .update(cx, |ide, cx| {
                        match ev {
                            WorkerEvent::PtyLine(line) => {
                                ide.terminal_lines.push(line.into());
                            }
                            WorkerEvent::Completed { summary } => {
                                ide.terminal_lines.push(format!("[done] {summary}").into());
                                ide.terminal_running = false;
                            }
                            WorkerEvent::Failed { error } => {
                                ide.terminal_lines.push(format!("[err] {error}").into());
                                ide.terminal_running = false;
                            }
                            _ => {}
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !ok {
                    break;
                }
            }
            let _ = this.update(cx, |ide, cx| {
                ide.terminal_running = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for IdeWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_rel = self
            .open_tabs
            .get(self.active_tab)
            .map(|t| t.rel_path.clone())
            .unwrap_or_else(|| "No file".into());

        h_flex()
            .size_full()
            .overflow_hidden()
            // Left IDE File Explorer
            .child(
                v_flex()
                    .w(px(230.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(colors::bg_sidebar())
                    .border_r_1()
                    .border_color(colors::border_subtle())
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .px(px(12.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(colors::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_primary())
                                    .child("EXPLORER"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors::text_muted())
                                    .child("main"),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("ide-file-list")
                            .flex_1()
                            .w_full()
                            .overflow_y_scroll()
                            .p(px(6.0))
                            .gap(px(1.5))
                            .children(self.files.iter().enumerate().map(|(idx, f)| {
                                let is_open = self
                                    .open_tabs
                                    .get(self.active_tab)
                                    .map_or(false, |t| t.abs_path == f.abs_path);
                                let indent = px(8.0 + (f.depth as f32) * 12.0);
                                h_flex()
                                    .id(("ide-file", idx))
                                    .w_full()
                                    .items_center()
                                    .gap(px(6.0))
                                    .pl(indent)
                                    .pr(px(8.0))
                                    .py(px(4.0))
                                    .rounded(radius::BADGE)
                                    .cursor_pointer()
                                    .when(is_open, |this| this.bg(colors::bg_elevated()))
                                    .hover(|s| s.bg(colors::bg_hover()))
                                    .child(
                                        div()
                                            .text_color(if f.is_dir {
                                                colors::signal_amber()
                                            } else {
                                                colors::text_muted()
                                            })
                                            .text_size(px(12.0))
                                            .child(if f.is_dir {
                                                IconName::Folder
                                            } else {
                                                IconName::FileText
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if is_open {
                                                colors::text_primary()
                                            } else if f.is_dir {
                                                colors::text_secondary()
                                            } else {
                                                colors::text_muted()
                                            })
                                            .truncate()
                                            .child(f.name.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_file(idx, window, cx);
                                    }))
                            })),
                    ),
            )
            // Right Editor + Integrated Terminal Column
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .bg(colors::bg_base())
                    // Tab Bar + Save & Terminal Controls
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .px(px(10.0))
                            .py(px(6.0))
                            .bg(colors::bg_sidebar())
                            .border_b_1()
                            .border_color(colors::border_subtle())
                            .child(
                                h_flex()
                                    .gap(px(4.0))
                                    .items_center()
                                    .overflow_hidden()
                                    .children(self.open_tabs.iter().enumerate().map(|(t_idx, t)| {
                                        let active = t_idx == self.active_tab;
                                        h_flex()
                                            .id(("ide-tab", t_idx))
                                            .gap(px(6.0))
                                            .items_center()
                                            .px(px(10.0))
                                            .py(px(5.0))
                                            .rounded(radius::PILL)
                                            .cursor_pointer()
                                            .when(active, |this| {
                                                this.bg(colors::bg_elevated())
                                                    .border_1()
                                                    .border_color(colors::border_card())
                                            })
                                            .hover(|s| s.bg(colors::bg_hover()))
                                            .text_xs()
                                            .text_color(if active {
                                                colors::text_primary()
                                            } else {
                                                colors::text_muted()
                                            })
                                            .child(t.title.clone())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.switch_tab(t_idx, window, cx);
                                            }))
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .when_some(self.status_msg.clone(), |this, msg| {
                                        this.child(
                                            div()
                                                .text_xs()
                                                .text_color(colors::signal_green())
                                                .child(msg),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("ide-save")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(colors::bg_elevated())
                                            .border_1()
                                            .border_color(colors::border_card())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(colors::bg_hover()))
                                            .text_xs()
                                            .text_color(colors::text_primary())
                                            .child("Save")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_active_file(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("ide-term-toggle")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(colors::bg_elevated())
                                            .border_1()
                                            .border_color(colors::border_card())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(colors::bg_hover()))
                                            .text_xs()
                                            .text_color(colors::text_secondary())
                                            .child(if self.terminal_open {
                                                "Hide Terminal"
                                            } else {
                                                "Terminal"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.terminal_open = !this.terminal_open;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // Breadcrumb Path
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(4.0))
                            .border_b_1()
                            .border_color(colors::border_subtle())
                            .text_size(px(11.0))
                            .text_color(colors::text_muted())
                            .child(active_rel),
                    )
                    // Native GPUI Code Editor
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .overflow_hidden()
                            .child(
                                Editor::new(&self.editor)
                                    .h(relative(1.0))
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    // Integrated Terminal Panel
                    .when(self.terminal_open, |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .h(px(175.0))
                                .flex_shrink_0()
                                .bg(colors::bg_sidebar())
                                .border_t_1()
                                .border_color(colors::border_card())
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .border_b_1()
                                        .border_color(colors::border_subtle())
                                        .child(
                                            h_flex()
                                                .gap(px(6.0))
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_color(colors::text_muted())
                                                        .text_size(px(12.0))
                                                        .child(IconName::Terminal),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(colors::text_secondary())
                                                        .child("TERMINAL"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("ide-run-check")
                                                .px(px(10.0))
                                                .py(px(3.0))
                                                .rounded(radius::BADGE)
                                                .bg(colors::bg_elevated())
                                                .border_1()
                                                .border_color(colors::border_card())
                                                .cursor_pointer()
                                                .hover(|s| s.bg(colors::bg_hover()))
                                                .text_size(px(11.0))
                                                .text_color(colors::text_primary())
                                                .child(if self.terminal_running {
                                                    "Running..."
                                                } else {
                                                    "Run cargo check"
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.run_terminal_check(cx);
                                                })),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .id("ide-term-scroll")
                                        .flex_1()
                                        .w_full()
                                        .overflow_y_scroll()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .gap(px(3.0))
                                        .children(self.terminal_lines.iter().map(|line| {
                                            let fg = if line.contains("[done]") {
                                                colors::signal_green()
                                            } else if line.contains("error") || line.contains("[err]") {
                                                colors::signal_crimson_fg()
                                            } else {
                                                colors::text_secondary()
                                            };
                                            div().text_xs().text_color(fg).child(line.clone())
                                        })),
                                ),
                        )
                    }),
            )
    }
}

fn detect_language(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => "rust",
        Some("toml") => "toml",
        Some("json") => "json",
        Some("md") => "markdown",
        Some("ts") | Some("tsx") => "typescript",
        Some("js") | Some("jsx") => "javascript",
        _ => "text",
    }
}

fn collect_workspace_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<FileEntry>) {
    if depth > 4 || out.len() > 250 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| (!e.path().is_dir(), e.file_name()));

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            "target" | ".git" | ".bellona" | "node_modules" | ".DS_Store"
        ) {
            continue;
        }
        let is_dir = path.is_dir();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        out.push(FileEntry {
            rel_path: rel.into(),
            abs_path: path.clone(),
            name: name.into(),
            depth,
            is_dir,
        });
        if is_dir {
            collect_workspace_files(root, &path, depth + 1, out);
        }
    }
}
