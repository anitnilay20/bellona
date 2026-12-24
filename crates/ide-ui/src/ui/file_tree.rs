//! The project's files as a tree: folders expand on click, ignored files stay hidden.
//! Rows are a uniform list, so big folders scroll smoothly.

use bellona_components::Pressable;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::{ActiveTheme as _, IconName, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ide_core::project::{self, DirEntry};

#[derive(Clone, Debug, PartialEq)]
pub enum FileTreeEvent {
    Open(PathBuf),
}

struct Row {
    entry: DirEntry,
    depth: usize,
}

pub struct FileTree {
    root: PathBuf,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<DirEntry>>,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl FileTree {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            expanded: HashSet::from([root.clone()]),
            root,
            children: HashMap::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        this.rebuild();
        this
    }

    /// Lists the open folders again (files changed on disk).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.children.clear();
        self.expanded.retain(|p| p.is_dir());
        self.rebuild();
        cx.notify();
    }

    /// Expands the folders above `path`, selects it and scrolls to it.
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let mut dir = path.parent();
        while let Some(d) = dir {
            if !d.starts_with(&self.root) {
                break;
            }
            self.expanded.insert(d.to_path_buf());
            dir = d.parent();
        }
        self.selected = Some(path.to_path_buf());
        self.rebuild();
        if let Some(ix) = self.rows.iter().position(|r| r.entry.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.push_rows(&root, 0, &mut rows);
        self.rows = rows;
    }

    fn push_rows(&mut self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        let entries = self
            .children
            .entry(dir.to_path_buf())
            .or_insert_with(|| project::list_dir(dir))
            .clone();
        for entry in entries {
            let expand = entry.is_dir && self.expanded.contains(&entry.path);
            let path = entry.path.clone();
            rows.push(Row { entry, depth });
            if expand {
                self.push_rows(&path, depth + 1, rows);
            }
        }
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else { return };
        let path = row.entry.path.clone();
        self.selected = Some(path.clone());
        if row.entry.is_dir {
            if !self.expanded.remove(&path) {
                self.expanded.insert(path);
            }
            self.rebuild();
        } else {
            cx.emit(FileTreeEvent::Open(path));
        }
        cx.notify();
    }
}

impl Focusable for FileTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.rows.len();
        if count == 0 {
            return div()
                .size_full()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("This folder is empty.")
                .into_any_element();
        }
        uniform_list(
            "file-tree",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let theme = cx.theme();
                let (fg, muted, hover, selected_bg) = (
                    theme.foreground,
                    theme.muted_foreground,
                    theme.list_hover,
                    theme.list_active,
                );
                range
                    .map(|ix| {
                        let row = &this.rows[ix];
                        let selected = this.selected.as_deref() == Some(row.entry.path.as_path());
                        let expanded = row.entry.is_dir && this.expanded.contains(&row.entry.path);
                        let icon = if row.entry.is_dir {
                            if expanded {
                                IconName::FolderOpen
                            } else {
                                IconName::Folder
                            }
                        } else {
                            IconName::File
                        };
                        let ignored_look = row.entry.name.starts_with('.');
                        h_flex()
                            .id(("tree-row", ix))
                            .h(px(26.))
                            .w_full()
                            .pl(px(10. + row.depth as f32 * 14.))
                            .pr_2()
                            .gap_1p5()
                            .items_center()
                            .text_sm()
                            .rounded(px(6.))
                            .text_color(if ignored_look { muted } else { fg })
                            .when(selected, |el| el.bg(selected_bg))
                            .when(!selected, |el| el.hover(|s| s.bg(hover)))
                            .child(div().flex_shrink_0().size_3().text_color(muted).when(
                                row.entry.is_dir,
                                |el| {
                                    el.child(if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                },
                            ))
                            .child(div().flex_shrink_0().size_4().text_color(muted).child(icon))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(row.entry.name.clone()),
                            )
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| this.click(ix, cx)))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .px_1()
        .into_any_element()
    }
}
