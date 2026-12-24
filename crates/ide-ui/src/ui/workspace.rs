//! The IDE: a file tree and project search in the sidebar, editor tabs in the middle, a
//! docked terminal below, and a status bar. A whole window, or a panel in a host's view.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, Enter, Escape, IndentInline};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::approvals::{Approvals, Decision};
use super::document::{Content, Document, DocumentEvent};
use super::file_tree::{FileTree, FileTreeEvent};
use super::lsp_store::{LspStore, ServerStatus};
use super::quick_open::{QuickOpen as QuickOpenView, QuickOpenEvent};
use super::search_panel::{SearchEvent, SearchPanel};
use super::settings_view::{SettingsEvent, SettingsView};
use crate::actions::*;
use crate::ide_core::env::ServerCheck;
use crate::ide_core::{language, project};

use gpui_kit::assets::IconName as Lucide;

/// Files listed for quick open, at most.
const MAX_FILES: usize = 200_000;

/// Whether the IDE is a whole window or a panel inside a host's view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdeMode {
    /// Owns its window: draws the title bar.
    Window,
    /// A part of a host's view: no title bar.
    Panel,
}

/// What an [`IdeWorkspace`] tells its host.
#[derive(Clone, Debug, PartialEq)]
pub enum IdeEvent {
    /// Another file came to the front (its path), or none did.
    ActiveFileChanged(Option<PathBuf>),
    /// A file was saved.
    Saved(PathBuf),
    /// ⌘J or the status bar's terminal button: show or hide the host's terminal.
    ToggleTerminal,
    /// Run a command where the user sees it (a language server install from the settings
    /// tab). With `recheck`, call [`crate::recheck_language_servers`] when it ends.
    RunCommand { command: String, recheck: bool },
    /// With [`PanelOptions::sidebar`] off: show or hide the host's sidebar, which holds
    /// [`IdeWorkspace::sidebar`].
    ToggleSidebar,
    /// With [`PanelOptions::sidebar`] off: show the host's sidebar (Find in Project,
    /// Reveal in Tree).
    ShowSidebar,
}

/// Set-up for [`IdeWorkspace::panel`].
#[derive(Clone, Debug)]
pub struct PanelOptions {
    /// The project folder.
    pub path: PathBuf,
    /// The host has a terminal: ⌘J and the status bar button send
    /// [`IdeEvent::ToggleTerminal`], and installs send [`IdeEvent::RunCommand`]. Without
    /// one, install commands are copied.
    pub terminal: bool,
    /// Draw the Files/Search sidebar. Off for a host that shows [`IdeWorkspace::sidebar`]
    /// in its own.
    pub sidebar: bool,
}

impl PanelOptions {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            terminal: true,
            sidebar: true,
        }
    }

    pub fn sidebar(mut self, on: bool) -> Self {
        self.sidebar = on;
        self
    }

    pub fn terminal(mut self, on: bool) -> Self {
        self.terminal = on;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarView {
    Files,
    Search,
}

#[derive(Clone)]
enum TabItem {
    Document(Entity<Document>),
    Settings(Entity<SettingsView>),
}

struct Tab {
    item: TabItem,
    _subscriptions: Vec<Subscription>,
}

pub struct IdeWorkspace {
    root: PathBuf,
    mode: IdeMode,
    focus_handle: FocusHandle,
    tree: Entity<FileTree>,
    search: Entity<SearchPanel>,
    sidebar: SidebarView,
    show_sidebar: bool,
    tabs: Vec<Tab>,
    active: usize,
    quick_open: Option<(Entity<QuickOpenView>, Subscription)>,
    files: Arc<Vec<String>>,
    _files_task: Option<Task<()>>,
    terminal_allowed: bool,
    /// Draws its own sidebar ([`PanelOptions::sidebar`]).
    own_sidebar: bool,
    /// Unsaved changes were confirmed away: the window may close.
    closing: bool,
    /// Agents' edits waiting for the user.
    approvals: Entity<Approvals>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<IdeEvent> for IdeWorkspace {}

impl IdeWorkspace {
    /// An IDE that fills a window (see [`crate::open_window`]).
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::create(IdeMode::Window, PanelOptions::new(path), window, cx)
    }

    /// An IDE to place inside one of your views.
    pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::create(IdeMode::Panel, options, window, cx)
    }

    fn create(
        mode: IdeMode,
        options: PanelOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let root = std::fs::canonicalize(&options.path).unwrap_or(options.path);
        let handle = window.window_handle();
        let workspace = cx.new(|cx| {
            let approvals = cx.new(|_| Approvals::new());
            let tree = cx.new(|cx| FileTree::new(root.clone(), cx));
            let this: WeakEntity<Self> = cx.entity().downgrade();
            let unsaved = move |cx: &App| {
                this.upgrade()
                    .map(|w| w.read(cx).unsaved_texts(cx))
                    .unwrap_or_default()
            };
            let search = cx.new(|cx| SearchPanel::new(root.clone(), unsaved, window, cx));
            let store = LspStore::global(cx);
            let subscriptions = vec![
                cx.subscribe_in(
                    &tree,
                    window,
                    |this: &mut Self, _, event: &FileTreeEvent, window, cx| match event {
                        FileTreeEvent::Open(path) => {
                            this.open_file(path.clone(), window, cx);
                        }
                    },
                ),
                cx.subscribe_in(
                    &search,
                    window,
                    |this: &mut Self, _, event: &SearchEvent, window, cx| match event {
                        SearchEvent::Open {
                            path,
                            line,
                            column,
                            len,
                        } => {
                            let path = this.root.join(path);
                            this.open_at(path, *line, *column, *len, window, cx);
                        }
                    },
                ),
                // The status bar shows server state and diagnostics counts.
                cx.observe(&store, |_: &mut Self, _, cx| cx.notify()),
                // Files may have changed while away.
                cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                    if window.is_window_active() {
                        this.tree.update(cx, |tree, cx| tree.refresh(cx));
                        this.list_files(cx);
                        // Agents' default project is the one used last.
                        crate::agent::workspace_used(cx.entity_id(), cx);
                    }
                }),
                cx.observe(&approvals, |_: &mut Self, _, cx| cx.notify()),
            ];
            let mut this = Self {
                root,
                mode,
                focus_handle: cx.focus_handle(),
                tree,
                search,
                sidebar: SidebarView::Files,
                show_sidebar: true,
                tabs: Vec::new(),
                active: 0,
                quick_open: None,
                files: Arc::default(),
                _files_task: None,
                terminal_allowed: options.terminal,
                own_sidebar: options.sidebar,
                closing: false,
                approvals,
                _subscriptions: subscriptions,
            };
            this.list_files(cx);
            this
        });
        crate::agent::register(handle, workspace.downgrade(), cx);
        workspace
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn mode(&self) -> IdeMode {
        self.mode
    }

    /// The text of open files with unsaved changes, by path, for searches to use in
    /// place of what's on disk.
    pub fn unsaved_texts(&self, cx: &App) -> HashMap<PathBuf, String> {
        self.documents()
            .iter()
            .filter(|d| d.read(cx).is_dirty())
            .filter_map(|d| Some((d.read(cx).path().to_path_buf(), d.read(cx).text(cx)?)))
            .collect()
    }

    /// The open files, in tab order.
    pub fn documents(&self) -> Vec<Entity<Document>> {
        self.tabs
            .iter()
            .filter_map(|t| match &t.item {
                TabItem::Document(d) => Some(d.clone()),
                TabItem::Settings(_) => None,
            })
            .collect()
    }

    /// The file in front.
    pub fn active_document(&self) -> Option<Entity<Document>> {
        match &self.tabs.get(self.active)?.item {
            TabItem::Document(d) => Some(d.clone()),
            TabItem::Settings(_) => None,
        }
    }

    pub fn has_unsaved_changes(&self, cx: &App) -> bool {
        self.documents().iter().any(|d| d.read(cx).is_dirty())
    }

    /// Lists the project's files for quick open (in the background).
    fn list_files(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self._files_task = Some(cx.spawn(async move |this, cx| {
            let files = cx
                .background_spawn(async move {
                    let (files, _) = project::list_files(&root, MAX_FILES);
                    files
                        .into_iter()
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.files = Arc::new(files);
                if let Some((quick_open, _)) = &this.quick_open {
                    let files = this.files.clone();
                    quick_open.update(cx, |q, cx| q.set_files(files, cx));
                }
            });
        }));
    }

    /// Opens a file in a tab (or shows its tab), and focuses it.
    pub fn open_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Document>> {
        self.open_document(path, true, window, cx)
    }

    /// Opens a file in a tab behind the one in front (or finds its tab), leaving focus
    /// where it is.
    pub fn open_in_background(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Document>> {
        self.open_document(path, false, window, cx)
    }

    /// The open file at `path`, if it has a tab.
    pub fn document_for(&self, path: &Path, cx: &App) -> Option<Entity<Document>> {
        self.documents()
            .into_iter()
            .find(|d| d.read(cx).path() == path)
    }

    fn open_document(
        &mut self,
        path: PathBuf,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Document>> {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if path.is_dir() {
            return None;
        }
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| matches!(&t.item, TabItem::Document(d) if d.read(cx).path() == path))
        {
            if activate {
                self.activate(ix, window, cx);
            }
            return self.document_for(&path, cx);
        }
        let document = Document::open(path, self.root.clone(), window, cx);
        let editor = document.read(cx).editor().cloned();
        let mut subscriptions = vec![cx.subscribe_in(
            &document,
            window,
            |this, _, event: &DocumentEvent, window, cx| match event {
                DocumentEvent::Changed => cx.notify(),
                DocumentEvent::OpenLocation { path, range } => {
                    let start = range.map(|r| r.start).unwrap_or_default();
                    this.open_at(path.clone(), start.line, start.character, 0, window, cx);
                }
            },
        )];
        // Cursor moves update the status bar.
        if let Some(editor) = editor {
            subscriptions.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        }
        // Opens next to the tab in front.
        let ix = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.tabs.insert(
            ix,
            Tab {
                item: TabItem::Document(document.clone()),
                _subscriptions: subscriptions,
            },
        );
        if activate || self.tabs.len() == 1 {
            self.activate(ix, window, cx);
        } else {
            cx.notify();
        }
        Some(document)
    }

    /// Opens a file at a (character) position, selecting `len` characters.
    pub fn open_at(
        &mut self,
        path: PathBuf,
        line: u32,
        column: u32,
        len: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(document) = self.open_file(path, window, cx) {
            document.update(cx, |d, cx| d.reveal(line, column, len, window, cx));
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.active = ix;
        self.focus_active(window, cx);
        let path = self
            .active_document()
            .map(|d| d.read(cx).path().to_path_buf());
        cx.emit(IdeEvent::ActiveFileChanged(path));
        cx.notify();
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.get(self.active).map(|t| t.item.clone()) {
            Some(TabItem::Document(d)) => {
                if let Some(editor) = d.read(cx).editor() {
                    let handle = editor.focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
            Some(TabItem::Settings(s)) => window.focus(&s.focus_handle(cx), cx),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        if let TabItem::Document(document) = &tab.item
            && document.read(cx).is_dirty()
        {
            let name = document.read(cx).title();
            let answer = window.prompt(
                PromptLevel::Warning,
                &format!("Save changes to {name}?"),
                Some("Your changes are lost if you don't save them."),
                &["Save", "Don't Save", "Cancel"],
                cx,
            );
            let document = document.clone();
            cx.spawn_in(window, async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update_in(cx, |this, window, cx| {
                    if answer == 0 && !this.save_document(&document, window, cx) {
                        return;
                    }
                    if answer <= 1
                        && let Some(ix) = this
                            .tabs
                            .iter()
                            .position(|t| matches!(&t.item, TabItem::Document(d) if *d == document))
                    {
                        this.remove_tab(ix, window, cx);
                    }
                });
            })
            .detach();
            return;
        }
        self.remove_tab(ix, window, cx);
    }

    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(ix);
        if self.active > ix || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.focus_active(window, cx);
        let path = self
            .active_document()
            .map(|d| d.read(cx).path().to_path_buf());
        cx.emit(IdeEvent::ActiveFileChanged(path));
        cx.notify();
    }

    /// Saves a file; says what went wrong in a dialog. False when it failed.
    fn save_document(
        &mut self,
        document: &Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.save_quietly(document, cx) {
            Ok(()) => true,
            Err(err) => {
                let name = document.read(cx).title();
                drop(window.prompt(
                    PromptLevel::Critical,
                    &format!("Couldn't save {name}"),
                    Some(&err.to_string()),
                    &["OK"],
                    cx,
                ));
                false
            }
        }
    }

    /// Saves a file and does what follows a save (settings reload, server restarts, the
    /// tree), returning errors instead of showing them.
    pub fn save_quietly(
        &mut self,
        document: &Entity<Document>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        match document.update(cx, |d, cx| d.save(cx)) {
            Ok(()) => {
                let path = document.read(cx).path().to_path_buf();
                // The settings file was edited here: use it.
                let store = LspStore::global(cx);
                if store.read(cx).config_path() == path {
                    store.update(cx, |store, cx| store.reload_config(cx));
                }
                // A new or changed Cargo.toml (or other root marker): the server reloads
                // the project when restarted.
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                let marked: Vec<_> = language::servers_marked_by(name)
                    .filter(|s| !store.read(cx).instances(s.id).is_empty())
                    .map(|s| s.id)
                    .collect();
                for id in marked {
                    store.update(cx, |store, cx| store.restart(id, cx));
                }
                self.tree.update(cx, |tree, cx| tree.refresh(cx));
                cx.emit(IdeEvent::Saved(path));
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Answers the agent edit the approval card shows.
    fn answer_agent(&mut self, decision: Decision, cx: &mut Context<Self>) {
        self.approvals.update(cx, |a, cx| a.answer(decision, cx));
    }

    /// Whether the editor of the file in front has focus.
    fn active_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.active_document()
            .and_then(|d| d.read(cx).editor().cloned())
            .is_some_and(|e| e.focus_handle(cx).is_focused(window))
    }

    /// Agents' edits waiting for the user, and whether they're trusted.
    pub(crate) fn approvals(&self) -> &Entity<Approvals> {
        &self.approvals
    }

    /// Lists the project's files again (after files were created outside the editor).
    pub(crate) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.refresh(cx));
        self.list_files(cx);
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(document) = self.active_document() {
            self.save_document(&document, window, cx);
        }
    }

    fn save_all(&mut self, _: &SaveAll, window: &mut Window, cx: &mut Context<Self>) {
        for document in self.documents() {
            if document.read(cx).is_dirty() && !self.save_document(&document, window, cx) {
                break;
            }
        }
    }

    fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let len = self.tabs.len() as isize;
        let ix = (self.active as isize + delta).rem_euclid(len) as usize;
        self.activate(ix, window, cx);
    }

    fn toggle_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        let files = self.files.clone();
        let quick_open = cx.new(|cx| QuickOpenView::new(files, window, cx));
        let subscription = cx.subscribe_in(
            &quick_open,
            window,
            |this, _, event: &QuickOpenEvent, window, cx| {
                this.quick_open = None;
                match event {
                    QuickOpenEvent::Open(rel) => {
                        let path = this.root.join(rel);
                        this.open_file(path, window, cx);
                    }
                    QuickOpenEvent::Dismiss => this.focus_active(window, cx),
                }
                cx.notify();
            },
        );
        self.quick_open = Some((quick_open, subscription));
        cx.notify();
    }

    fn find_in_project(&mut self, _: &FindInProject, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_sidebar(cx);
        self.sidebar = SidebarView::Search;
        let selection = self
            .active_document()
            .and_then(|d| d.read(cx).editor().cloned())
            .map(|editor| editor.read(cx).selected_text().to_string());
        self.search
            .update(cx, |search, cx| search.focus(selection, window, cx));
        cx.notify();
    }

    fn show_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_sidebar(cx);
        self.sidebar = SidebarView::Files;
        if let Some(document) = self.active_document() {
            let path = document.read(cx).path().to_path_buf();
            self.tree.update(cx, |tree, cx| tree.reveal(&path, cx));
        }
        let _ = window;
        cx.notify();
    }

    /// Opens (or shows) the settings tab.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| matches!(t.item, TabItem::Settings(_)))
        {
            self.activate(ix, window, cx);
            return;
        }
        let view = cx.new(|cx| SettingsView::new(window, cx));
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::RunCommand(command) => {
                    this.run_in_terminal(command.clone(), true, window, cx)
                }
                SettingsEvent::OpenFile(path) => {
                    this.open_file(path.clone(), window, cx);
                }
            },
        );
        let ix = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.tabs.insert(
            ix,
            Tab {
                item: TabItem::Settings(view),
                _subscriptions: vec![subscription],
            },
        );
        self.activate(ix, window, cx);
    }

    fn toggle_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal_allowed {
            cx.emit(IdeEvent::ToggleTerminal);
        }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.own_sidebar {
            self.show_sidebar = !self.show_sidebar;
            cx.notify();
        } else {
            cx.emit(IdeEvent::ToggleSidebar);
        }
    }

    fn reveal_sidebar(&mut self, cx: &mut Context<Self>) {
        self.show_sidebar = true;
        if !self.own_sidebar {
            cx.emit(IdeEvent::ShowSidebar);
        }
    }

    /// Runs a command in the host's terminal ([`IdeEvent::RunCommand`]); with `recheck`,
    /// the host checks the language servers again when it ends (it was an install).
    /// Without a terminal, copies the command instead.
    pub fn run_in_terminal(
        &mut self,
        command: String,
        recheck: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_allowed {
            cx.emit(IdeEvent::RunCommand { command, recheck });
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(command));
        }
    }

    /// The Files/Search sidebar, for a host that draws it in its own (with
    /// [`PanelOptions::sidebar`] off). Re-render when the workspace notifies.
    pub fn sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_sidebar(cx).into_any_element()
    }

    /// Asks about unsaved changes before the window closes. True: close now.
    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing || !self.has_unsaved_changes(cx) {
            return true;
        }
        let count = self
            .documents()
            .iter()
            .filter(|d| d.read(cx).is_dirty())
            .count();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!(
                "Save changes to {count} file{}?",
                if count == 1 { "" } else { "s" }
            ),
            Some("Your changes are lost if you don't save them."),
            &["Save All", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if answer == 0 {
                    this.save_all(&SaveAll, window, cx);
                    if this.has_unsaved_changes(cx) {
                        return;
                    }
                }
                if answer <= 1 {
                    this.closing = true;
                    window.remove_window();
                }
            });
        })
        .detach();
        false
    }

    /// Wires the window's close button to [`Self::confirm_close`] (Window mode).
    pub(crate) fn guard_window_close(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let weak = this.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.confirm_close(window, cx))
                .unwrap_or(true)
        });
    }

    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let name = self
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string());
        let file = self.active_document().map(|d| {
            let d = d.read(cx);
            d.path()
                .strip_prefix(&self.root)
                .unwrap_or(d.path())
                .display()
                .to_string()
        });
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_2()
            .pr_2()
            .items_center()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .children(file.map(|f| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(f)
            }))
            .child(div().flex_1())
            .child(
                Button::new("title-quick-open")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(Lucide::Search)
                    .label(if cfg!(target_os = "macos") {
                        "Go to file  ⌘P"
                    } else {
                        "Go to file  Ctrl+P"
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_quick_open(&QuickOpen, window, cx)
                    })),
            )
            .child(
                Button::new("title-settings")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(Lucide::Settings)
                    .tooltip("Settings")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tab = |id: &'static str,
                   icon: IconName,
                   label: &'static str,
                   view: SidebarView,
                   cx: &mut Context<Self>| {
            let selected = self.sidebar == view;
            Button::new(id)
                .icon_sm()
                .dim()
                .ghost()
                .selected(selected)
                .icon(icon)
                .tooltip(label)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sidebar = view;
                    if view == SidebarView::Search {
                        this.search.update(cx, |s, cx| s.focus(None, window, cx));
                    }
                    cx.notify();
                }))
        };
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(36.))
                    .px_2()
                    .gap_1()
                    .items_center()
                    .child(tab(
                        "sidebar-files",
                        IconName::Folder,
                        "Files",
                        SidebarView::Files,
                        cx,
                    ))
                    .child(tab(
                        "sidebar-search",
                        IconName::Search,
                        "Search",
                        SidebarView::Search,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        bellona_components::IconButton::new(
                            "refresh-tree",
                            Lucide::RefreshCw,
                            "Refresh",
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tree.update(cx, |tree, cx| tree.refresh(cx));
                            this.list_files(cx);
                        })),
                    ),
            )
            .child(div().flex_1().min_h_0().map(|el| match self.sidebar {
                SidebarView::Files => el.child(self.tree.clone()),
                SidebarView::Search => el.child(self.search.clone()),
            }))
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, border, active_bg, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.background,
            theme.list_hover,
        );
        h_flex()
            .id("ide-tabs")
            .flex_shrink_0()
            .h(px(36.))
            .overflow_x_scroll()
            .border_b_1()
            .border_color(border)
            .bg(theme.tab_bar)
            .children(self.tabs.iter().enumerate().map(|(ix, tab)| {
                let active = ix == self.active;
                let (title, dirty, icon) = match &tab.item {
                    TabItem::Document(d) => {
                        let d = d.read(cx);
                        (d.title(), d.is_dirty(), IconName::File)
                    }
                    TabItem::Settings(_) => ("Settings".to_string(), false, IconName::Settings),
                };
                h_flex()
                    .id(("ide-tab", ix))
                    .group("ide-tab")
                    .flex_shrink_0()
                    .h_full()
                    .pl_3()
                    .pr_1()
                    .gap_1p5()
                    .items_center()
                    .border_r_1()
                    .border_color(border)
                    .text_sm()
                    .text_color(if active { fg } else { muted })
                    .when(active, |el| el.bg(active_bg))
                    .when(!active, |el| el.hover(|s| s.bg(hover)))
                    .child(div().flex_shrink_0().size_4().child(icon))
                    .child(div().max_w(px(200.)).truncate().child(title))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size_5()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if dirty {
                                div().size(px(8.)).rounded_full().bg(fg).into_any_element()
                            } else {
                                Button::new(("close-ide-tab", ix))
                                    .icon_sm()
                                    .dim()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .tooltip("Close")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab_at(ix, window, cx);
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.close_tab_at(ix, window, cx)),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
            }))
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match self.tabs.get(self.active).map(|t| &t.item) {
            Some(TabItem::Document(d)) => match d.read(cx).content() {
                Content::Editor(editor) => {
                    // Tab picks the highlighted completion (as Enter does) while the
                    // completion menu is open; otherwise it indents as usual.
                    let state = editor.clone();
                    div()
                        .size_full()
                        .capture_action(move |_: &IndentInline, window, cx| {
                            let enter = Box::new(Enter {
                                secondary: false,
                                shift: false,
                            });
                            if state.update(cx, |state, cx| {
                                state.route_overlay_action(enter, window, cx)
                            }) {
                                cx.stop_propagation();
                            }
                        })
                        .child(Editor::new(editor).bordered(false).size_full())
                        .into_any_element()
                }
                Content::Unavailable(message) => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(message.clone())
                    .into_any_element(),
            },
            Some(TabItem::Settings(view)) => view.clone().into_any_element(),
            None => {
                let shortcut = |k: &str| {
                    if cfg!(target_os = "macos") {
                        format!("⌘{k}")
                    } else {
                        format!("Ctrl+{k}")
                    }
                };
                let hint = |label: &'static str, keys: String| {
                    h_flex().w(px(260.)).justify_between().child(label).child(
                        div()
                            .text_color(theme.muted_foreground)
                            .font_family(theme.mono_font_family.clone())
                            .child(keys),
                    )
                };
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_sm()
                    .child(hint("Go to file", shortcut("P")))
                    .child(hint(
                        "Find in project",
                        shortcut("⇧F").replace("Ctrl+⇧", "Ctrl+Shift+"),
                    ))
                    .child(hint("Toggle terminal", shortcut("J")))
                    .child(hint("Settings", shortcut(",")))
                    .into_any_element()
            }
        }
    }

    /// "MCP" in the status bar while the agent server runs: highlighted while an agent
    /// works, and while an edit waits for the user.
    fn render_agent_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let waiting = self.approvals.read(cx).is_waiting();
        let (color, text, tooltip) = match crate::agent::status(cx) {
            crate::agent::AgentStatus::Off => return None,
            crate::agent::AgentStatus::Failed(why) => (theme.danger, "MCP failed".to_string(), why),
            crate::agent::AgentStatus::Running { port } => {
                let trusted = self.approvals.read(cx).is_trusted();
                let text = if waiting {
                    "MCP · waiting for you".to_string()
                } else if trusted {
                    "MCP · edits allowed".to_string()
                } else {
                    "MCP".to_string()
                };
                let color = if waiting {
                    theme.warning
                } else if crate::agent::recently_active(cx) {
                    theme.primary
                } else {
                    theme.muted_foreground
                };
                (
                    color,
                    text,
                    format!(
                        "Agents can connect on port {port} ({})",
                        crate::agent::permission(cx).label().to_lowercase()
                    ),
                )
            }
        };
        Some(
            div()
                .id("status-agent")
                .flex()
                .gap_1()
                .items_center()
                .text_color(color)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.foreground))
                .child(div().size_3p5().child(Lucide::Bot))
                .child(text)
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .press()
                .on_click(cx.listener(|this, _, window, cx| {
                    // Back to asking, after "Allow all edits".
                    if this.approvals.read(cx).is_trusted() {
                        this.approvals.update(cx, |a, cx| a.revoke_trust(cx));
                    }
                    this.open_settings(window, cx)
                }))
                .into_any_element(),
        )
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let store = LspStore::global(cx).read(cx);
        let (errors, warnings) = store.diagnostic_counts(&self.root);
        let document = self.active_document();

        // The server for the file in front: running (and busy?), starting, failed, missing.
        let server = document
            .as_ref()
            .and_then(|d| d.read(cx).server())
            .map(|(spec, root)| {
                let enabled = store.config().server(spec.id).enabled;
                let (color, text, needs_attention) = match store.instance(spec.id, &root) {
                    _ if !enabled => (muted, format!("{} off", spec.id), false),
                    // rust-analyzer runs but does nothing for a loose file: say why.
                    _ if spec.needs_project && !language::has_project(spec, &root) => (
                        theme.warning,
                        format!("{} · no {} found", spec.id, spec.root_markers[0]),
                        false,
                    ),
                    Some(i) => match i.status {
                        ServerStatus::Running => (
                            muted,
                            i.progress
                                .map(|p| format!("{} · {p}", spec.id))
                                .unwrap_or_else(|| spec.id.to_string()),
                            false,
                        ),
                        ServerStatus::Starting => (muted, format!("{} starting…", spec.id), false),
                        ServerStatus::Failed(_) => {
                            (theme.danger, format!("{} failed", spec.id), true)
                        }
                    },
                    None => match store.check(spec.id) {
                        Some(ServerCheck::Missing { .. }) => {
                            (theme.warning, format!("{} not installed", spec.id), true)
                        }
                        Some(ServerCheck::Broken { .. }) => {
                            (theme.danger, format!("{} doesn't run", spec.id), true)
                        }
                        _ => (muted, spec.id.to_string(), false),
                    },
                };
                (color, text, needs_attention)
            });
        let cursor = document.as_ref().and_then(|d| {
            let d = d.read(cx);
            let editor = d.editor()?.read(cx);
            let p = editor.cursor_position();
            Some(format!("Ln {}, Col {}", p.line + 1, p.character + 1))
        });
        let language = document.as_ref().map(|d| d.read(cx).language().name);

        h_flex()
            .flex_shrink_0()
            .h(px(26.))
            .px_2()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.title_bar)
            .text_xs()
            .text_color(muted)
            .child(
                bellona_components::IconButton::new(
                    "status-sidebar",
                    Lucide::PanelLeft,
                    "Toggle sidebar",
                )
                .icon_size(px(13.))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .size_3p5()
                            .text_color(if errors > 0 { theme.danger } else { muted })
                            .child(Lucide::CircleX),
                    )
                    .child(errors.to_string())
                    .child(
                        div()
                            .ml_1()
                            .size_3p5()
                            .text_color(if warnings > 0 { theme.warning } else { muted })
                            .child(Lucide::TriangleAlert),
                    )
                    .child(warnings.to_string()),
            )
            .children(server.map(|(color, text, attention)| {
                div()
                    .id("status-server")
                    .flex()
                    .gap_1()
                    .items_center()
                    .text_color(color)
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.foreground))
                    .child(div().size_3p5().child(Lucide::Cpu))
                    .child(text)
                    .when(attention, |el| {
                        el.child(div().text_color(theme.foreground).child("· Set up"))
                    })
                    .press()
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))
            }))
            .children(self.render_agent_status(cx))
            .child(div().flex_1())
            .children(cursor)
            .children(language)
            .when(self.terminal_allowed, |el| {
                el.child(
                    bellona_components::IconButton::new(
                        "status-terminal",
                        Lucide::SquareTerminal,
                        "Toggle terminal",
                    )
                    .icon_size(px(13.))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_terminal(cx))),
                )
            })
    }
}

impl Focusable for IdeWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for IdeWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let approval = self
            .approvals
            .read(cx)
            .is_waiting()
            .then(|| self.approvals.clone());
        let editor_area = v_flex()
            .size_full()
            .bg(theme.background)
            .child(self.render_tabs(cx))
            .children(approval)
            .child(div().flex_1().min_h_0().child(self.render_content(cx)));

        let _ = window;
        let body = h_resizable("ide-body")
            .child(
                resizable_panel()
                    .size(px(260.))
                    .size_range(px(160.)..px(600.))
                    .visible(self.own_sidebar && self.show_sidebar)
                    .child(
                        div()
                            .size_full()
                            .border_r_1()
                            .border_color(theme.border)
                            .child(self.render_sidebar(cx)),
                    ),
            )
            .child(resizable_panel().child(editor_area));

        let waiting = self.approvals.read(cx).is_waiting();
        let context = if waiting {
            format!("{IDE_CONTEXT} {AGENT_WAITING_CONTEXT}")
        } else {
            IDE_CONTEXT.to_string()
        };
        v_flex()
            .id("ide")
            .key_context(context.as_str())
            .track_focus(&self.focus_handle)
            // An agent's edit waits: ⌘↵ and Esc in the editor answer it (Esc first closes
            // a completion menu, as usual).
            .when(waiting, |el| {
                el.capture_action(cx.listener(|this, action: &Enter, window, cx| {
                    if action.secondary && this.active_editor_focused(window, cx) {
                        cx.stop_propagation();
                        this.answer_agent(
                            if action.shift {
                                Decision::AllowAlways
                            } else {
                                Decision::Allow
                            },
                            cx,
                        );
                    }
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    if !this.active_editor_focused(window, cx) {
                        return;
                    }
                    let editor = this
                        .active_document()
                        .and_then(|d| d.read(cx).editor().cloned());
                    let closed_menu = editor.is_some_and(|e| {
                        e.update(cx, |e, cx| {
                            e.route_overlay_action(Box::new(Escape), window, cx)
                        })
                    });
                    cx.stop_propagation();
                    if !closed_menu {
                        this.answer_agent(Decision::Deny, cx);
                    }
                }))
            })
            .on_action(
                cx.listener(|this, _: &AllowAgentEdit, _, cx| {
                    this.answer_agent(Decision::Allow, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &AllowAllAgentEdits, _, cx| {
                this.answer_agent(Decision::AllowAlways, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DenyAgentEdit, _, cx| this.answer_agent(Decision::Deny, cx)),
            )
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_all))
            .on_action(cx.listener(Self::toggle_quick_open))
            .on_action(cx.listener(Self::find_in_project))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if !this.tabs.is_empty() {
                    this.close_tab_at(this.active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.cycle_tab(-1, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &ShowFiles, window, cx| this.show_files(window, cx)))
            .on_action(
                cx.listener(|this, _: &RevealInTree, window, cx| this.show_files(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| this.toggle_terminal(cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshProject, _, cx| {
                this.tree.update(cx, |tree, cx| tree.refresh(cx));
                this.list_files(cx);
            }))
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .when(self.mode == IdeMode::Window, |el| {
                el.child(TitleBar::new().child(self.render_title(cx)))
            })
            .child(div().flex_1().min_h_0().child(body))
            .child(self.render_status(cx))
            .children(self.quick_open.as_ref().map(|(quick_open, _)| {
                div()
                    .absolute()
                    .top(px(if self.mode == IdeMode::Window {
                        56.
                    } else {
                        12.
                    }))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(quick_open.clone())
            }))
    }
}
