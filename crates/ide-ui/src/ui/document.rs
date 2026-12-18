//! An open file: GPUI Kit's code editor, saving, and the bridge to its language server.
//!
//! The editor has hooks for completion, hover and go-to-definition (provider traits) and
//! a diagnostics set; this module fills them from the server. Text goes to the server as
//! one replacement per change (the difference from what it last got), and positions are
//! converted between the editor's character columns and the server's UTF-16 ones when
//! the server didn't agree to characters.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, EditorState, HoverProvider, InputEvent, Rope,
    RopeExt as _, TabSize,
};
use gpui_kit::*;
use lsp_types::Position;
use lsp_types::*;

use super::lsp_store::{LspEvent, LspStore, spec_for};
use crate::ide_core::language::{self, Language, ServerSpec};
use crate::ide_core::lsp::LanguageServer;
use crate::ide_core::text::{self, path_to_uri, snippet_to_text, uri_to_path};

/// Files bigger than this open as a notice, not in the editor.
pub const MAX_FILE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum DocumentEvent {
    /// Edited, saved or reloaded (the tab's title and dot follow).
    Changed,
    /// Go to definition landed in another file: open it there (character positions).
    OpenLocation {
        path: PathBuf,
        range: Option<lsp_types::Range>,
    },
}

pub enum Content {
    Editor(Entity<EditorState>),
    /// Binary, too big or unreadable: why.
    Unavailable(String),
}

/// What the server last got, and how to talk to it about this file.
struct Sync {
    server: Arc<LanguageServer>,
    uri: Uri,
    text: String,
    version: i32,
    utf16: bool,
}

impl Sync {
    /// Sends what changed since the server last got the text.
    fn sync(&mut self, rope: &Rope) {
        let new = rope.to_string();
        let Some((range, inserted)) = text::diff(&self.text, &new) else {
            return;
        };
        self.version += 1;
        let change = match self.server.sync_kind() {
            TextDocumentSyncKind::INCREMENTAL => TextDocumentContentChangeEvent {
                range: Some(lsp_types::Range {
                    start: text::offset_to_position(&self.text, range.start, self.utf16),
                    end: text::offset_to_position(&self.text, range.end, self.utf16),
                }),
                range_length: None,
                text: inserted.to_string(),
            },
            TextDocumentSyncKind::NONE => {
                self.text = new;
                return;
            }
            _ => TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: new.clone(),
            },
        };
        let _ = self.server.notify::<notification::DidChangeTextDocument>(
            DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: self.uri.clone(),
                    version: self.version,
                },
                content_changes: vec![change],
            },
        );
        self.text = new;
    }

    fn position_params(&mut self, rope: &Rope, offset: usize) -> TextDocumentPositionParams {
        self.sync(rope);
        TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: self.uri.clone(),
            },
            position: text::offset_to_position(&self.text, offset, self.utf16),
        }
    }
}

struct Attached {
    id: &'static str,
    root: PathBuf,
    sync: Rc<RefCell<Sync>>,
}

pub struct Document {
    path: PathBuf,
    workspace_root: PathBuf,
    language: &'static Language,
    content: Content,
    dirty: bool,
    attached: Option<Attached>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocumentEvent> for Document {}

impl Document {
    /// Opens `path` (read now: files open in a blink, big ones are refused).
    pub fn open(
        path: PathBuf,
        workspace_root: PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let language = language::for_path(&path);
            let mut subscriptions = Vec::new();
            let content = match read_text(&path) {
                Ok(text) => {
                    let tab = TabSize {
                        tab_size: tab_width(language),
                        hard_tabs: matches!(language.id, "go" | "make"),
                    };
                    let editor = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language(language.highlight)
                            .tab_size(tab)
                            .default_value(text)
                    });
                    subscriptions.push(cx.subscribe(
                        &editor,
                        |this: &mut Self, editor, event: &InputEvent, cx| {
                            if let InputEvent::Change = event {
                                if let Some(attached) = &this.attached {
                                    attached.sync.borrow_mut().sync(editor.read(cx).text());
                                }
                                if !this.dirty {
                                    this.dirty = true;
                                    cx.emit(DocumentEvent::Changed);
                                }
                            }
                        },
                    ));
                    Content::Editor(editor)
                }
                Err(message) => Content::Unavailable(message),
            };
            let store = LspStore::global(cx);
            subscriptions.push(cx.subscribe(&store, Self::on_lsp_event));
            let mut this = Self {
                path,
                workspace_root,
                language,
                content,
                dirty: false,
                attached: None,
                _subscriptions: subscriptions,
            };
            this.connect(cx);
            this
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn language(&self) -> &'static Language {
        self.language
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn editor(&self) -> Option<&Entity<EditorState>> {
        match &self.content {
            Content::Editor(editor) => Some(editor),
            Content::Unavailable(_) => None,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The server this file uses and the root it runs at.
    pub fn server(&self) -> Option<(&'static ServerSpec, PathBuf)> {
        let spec = spec_for(&self.path)?;
        Some((
            spec,
            language::server_root(spec, &self.workspace_root, &self.path),
        ))
    }

    pub fn is_attached(&self) -> bool {
        self.attached.is_some()
    }

    /// Writes the editor's text to the file.
    pub fn save(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let Some(editor) = self.editor() else {
            return Ok(());
        };
        let text = editor.read(cx).text().to_string();
        std::fs::write(&self.path, &text)?;
        self.dirty = false;
        if let Some(attached) = &self.attached {
            let sync = attached.sync.borrow();
            if let Some(include_text) = sync.server.save_options() {
                let _ = sync.server.notify::<notification::DidSaveTextDocument>(
                    DidSaveTextDocumentParams {
                        text_document: TextDocumentIdentifier {
                            uri: sync.uri.clone(),
                        },
                        text: include_text.then_some(text),
                    },
                );
            }
        }
        cx.emit(DocumentEvent::Changed);
        Ok(())
    }

    /// Reads the file again (dropping unsaved changes).
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        match read_text(&self.path) {
            Ok(text) => {
                editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
                self.dirty = false;
                cx.emit(DocumentEvent::Changed);
            }
            Err(message) => self.content = Content::Unavailable(message),
        }
    }

    /// Puts the cursor at a (character) position, selecting `len` characters, and
    /// focuses the editor.
    pub fn reveal(&self, line: u32, column: u32, len: u32, window: &mut Window, cx: &mut App) {
        let Some(editor) = self.editor() else { return };
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line, column), window, cx);
            if len > 0 {
                let start = editor
                    .text()
                    .position_to_offset(&Position::new(line, column));
                let end = editor
                    .text()
                    .position_to_offset(&Position::new(line, column + len));
                editor.set_selected_range(start..end, cx);
            }
        });
    }

    /// The editor's text (with unsaved changes), if the file opened in the editor.
    pub fn text(&self, cx: &App) -> Option<String> {
        Some(self.editor()?.read(cx).text().to_string())
    }

    /// The server and request position for a (character, 0-based) place in the file,
    /// after bringing the server up to date. `None` until a server is attached.
    pub(crate) fn lsp_position(
        &self,
        line: u32,
        column: u32,
        cx: &App,
    ) -> Option<(Arc<LanguageServer>, TextDocumentPositionParams)> {
        let attached = self.attached.as_ref()?;
        let rope = self.editor()?.read(cx).text();
        let offset = rope.position_to_offset(&Position::new(line, column));
        let mut sync = attached.sync.borrow_mut();
        let params = sync.position_params(rope, offset);
        Some((sync.server.clone(), params))
    }

    /// Replaces the editor's text with `new`, as one edit of the part that differs (so
    /// the user can undo it and the cursor stays put elsewhere).
    pub(crate) fn replace_text(&mut self, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let old = editor.text().to_string();
            if let Some((range, inserted)) = text::diff(&old, new) {
                editor.set_selected_range(range, cx);
                editor.replace(inserted.to_string(), window, cx);
            }
        });
        if let Some(attached) = &self.attached {
            attached.sync.borrow_mut().sync(editor.read(cx).text());
        }
        self.dirty = true;
        cx.emit(DocumentEvent::Changed);
    }

    /// Asks the store for this file's server; attaches now if it runs (else when it's
    /// ready).
    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.attached.is_some() || self.editor().is_none() {
            return;
        }
        let Some((spec, root)) = self.server() else {
            return;
        };
        let store = LspStore::global(cx);
        if let Some(server) = store.update(cx, |store, cx| store.ensure_server(spec, &root, cx)) {
            self.attach(spec.id, root, server, cx);
        }
    }

    fn on_lsp_event(&mut self, _: Entity<LspStore>, event: &LspEvent, cx: &mut Context<Self>) {
        let mine = |id: &str, root: &Path| {
            self.server()
                .is_some_and(|(spec, r)| spec.id == id && r == root)
        };
        match event {
            LspEvent::ServerReady { id, root, server }
                if self.attached.is_none() && mine(id, root) =>
            {
                self.attach(id, root.clone(), server.clone(), cx);
            }
            LspEvent::ServerStopped { id, root }
                if self
                    .attached
                    .as_ref()
                    .is_some_and(|a| a.id == *id && a.root == *root) =>
            {
                self.detach(cx);
                // Restarted: ask again (starts a fresh one when it's enabled).
                self.connect(cx);
            }
            LspEvent::Diagnostics(path) if *path == self.path => self.show_diagnostics(cx),
            LspEvent::Changed if self.attached.is_none() => self.connect(cx),
            _ => {}
        }
    }

    fn attach(
        &mut self,
        id: &'static str,
        root: PathBuf,
        server: Arc<LanguageServer>,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let uri = path_to_uri(&self.path);
        let text = editor.read(cx).text().to_string();
        let _ = server.notify::<notification::DidOpenTextDocument>(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                uri.clone(),
                self.language.id.to_string(),
                0,
                text.clone(),
            ),
        });
        let sync = Rc::new(RefCell::new(Sync {
            server: server.clone(),
            uri,
            text,
            version: 0,
            utf16: server.uses_utf16(),
        }));
        let bridge = Rc::new(Bridge {
            sync: sync.clone(),
            path: self.path.clone(),
        });
        let weak = cx.entity().downgrade();
        let own_path = self.path.clone();
        editor.update(cx, |editor, cx| {
            let lsp = editor.lsp_mut();
            if server.completion_triggers().is_some() {
                lsp.completion_provider = Some(bridge.clone());
            }
            if server.supports_hover() {
                lsp.hover_provider = Some(bridge.clone());
            }
            if server.supports_definition() {
                lsp.definition_provider = Some(bridge.clone());
            }
            // Definitions in other files open there; in this file the editor jumps itself.
            lsp.show_document = Some(Rc::new(
                move |params: &ShowDocumentParams, _, cx: &mut App| {
                    let Some(path) = uri_to_path(&params.uri) else {
                        return false;
                    };
                    if path == own_path {
                        return false;
                    }
                    let range = params.selection;
                    weak.update(cx, |_, cx| {
                        cx.emit(DocumentEvent::OpenLocation { path, range })
                    })
                    .is_ok()
                },
            ));
            cx.notify();
        });
        self.attached = Some(Attached { id, root, sync });
        self.show_diagnostics(cx);
    }

    fn detach(&mut self, cx: &mut Context<Self>) {
        self.attached = None;
        if let Some(editor) = self.editor().cloned() {
            editor.update(cx, |editor, cx| {
                let lsp = editor.lsp_mut();
                lsp.completion_provider = None;
                lsp.hover_provider = None;
                lsp.definition_provider = None;
                lsp.show_document = None;
                cx.notify();
            });
        }
        self.show_diagnostics(cx);
    }

    /// Puts the store's diagnostics for this file in the editor.
    fn show_diagnostics(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let store = LspStore::global(cx);
        let text = editor.read(cx).text().to_string();
        let diagnostics: Vec<lsp_types::Diagnostic> = store
            .read(cx)
            .diagnostics(&self.path)
            .into_iter()
            .flat_map(|(utf16, set)| {
                let text = &text;
                set.iter().map(move |d| {
                    let mut d = d.clone();
                    d.range = convert_range(text, d.range, utf16);
                    d
                })
            })
            .collect();
        editor.update(cx, |editor, cx| {
            if let Some(set) = editor.diagnostics_mut() {
                set.clear();
                set.extend(diagnostics);
            }
            cx.notify();
        });
    }

    /// The tab's title.
    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Some(attached) = &self.attached {
            let sync = attached.sync.borrow();
            let _ = sync.server.notify::<notification::DidCloseTextDocument>(
                DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier {
                        uri: sync.uri.clone(),
                    },
                },
            );
        }
    }
}

fn tab_width(language: &Language) -> usize {
    match language.id {
        "rust" | "python" | "c" | "cpp" | "go" | "markdown" => 4,
        _ => 2,
    }
}

/// A file's text, or why it can't be edited.
pub(crate) fn read_text(path: &Path) -> std::result::Result<String, String> {
    let meta = std::fs::metadata(path)
        .map_err(|err| format!("Couldn't open {}: {err}", path.display()))?;
    if meta.len() > MAX_FILE {
        return Err(format!(
            "This file is too big to edit here ({} MB).",
            meta.len() / (1024 * 1024)
        ));
    }
    let bytes =
        std::fs::read(path).map_err(|err| format!("Couldn't read {}: {err}", path.display()))?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err("This is a binary file.".into());
    }
    String::from_utf8(bytes).map_err(|_| "This file isn't UTF-8 text.".into())
}

fn convert_range(text: &str, range: lsp_types::Range, utf16: bool) -> lsp_types::Range {
    lsp_types::Range {
        start: text::to_char_position(text, range.start, utf16),
        end: text::to_char_position(text, range.end, utf16),
    }
}

/// The editor's LSP hooks, answered by the server.
struct Bridge {
    sync: Rc<RefCell<Sync>>,
    path: PathBuf,
}

impl CompletionProvider for Bridge {
    fn completions(
        &self,
        rope: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let mut sync = self.sync.borrow_mut();
        let params = CompletionParams {
            text_document_position: sync.position_params(rope, offset),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: Some(trigger),
        };
        let request = sync.server.request::<request::Completion>(params);
        let (text, utf16) = (sync.text.clone(), sync.utf16);
        cx.background_spawn(async move {
            let response = request
                .await?
                .unwrap_or(CompletionResponse::Array(Vec::new()));
            Ok(CompletionResponse::Array(prepare_completions(
                response, &text, utf16,
            )))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _: &mut App) -> bool {
        let sync = self.sync.borrow();
        if sync
            .server
            .completion_triggers()
            .is_some_and(|t| t.iter().any(|t| t == new_text))
        {
            return true;
        }
        !new_text.is_empty() && new_text.chars().all(|c| c.is_alphanumeric() || c == '_')
    }
}

/// Plain text for snippets, character positions, best first, at most 200.
fn prepare_completions(
    response: CompletionResponse,
    text: &str,
    utf16: bool,
) -> Vec<CompletionItem> {
    let mut items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    for item in &mut items {
        let snippet = item.insert_text_format == Some(InsertTextFormat::SNIPPET);
        if snippet {
            item.insert_text = item.insert_text.as_deref().map(snippet_to_text);
            item.insert_text_format = Some(InsertTextFormat::PLAIN_TEXT);
        }
        match &mut item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => {
                edit.range = convert_range(text, edit.range, utf16);
                if snippet {
                    edit.new_text = snippet_to_text(&edit.new_text);
                }
            }
            Some(CompletionTextEdit::InsertAndReplace(edit)) => {
                edit.insert = convert_range(text, edit.insert, utf16);
                edit.replace = convert_range(text, edit.replace, utf16);
                if snippet {
                    edit.new_text = snippet_to_text(&edit.new_text);
                }
            }
            None => {}
        }
    }
    items.sort_by(|a, b| {
        let key = |i: &CompletionItem| i.sort_text.clone().unwrap_or_else(|| i.label.clone());
        key(a).cmp(&key(b))
    });
    items.truncate(200);
    items
}

impl HoverProvider for Bridge {
    fn hover(
        &self,
        rope: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let mut sync = self.sync.borrow_mut();
        let params = HoverParams {
            text_document_position_params: sync.position_params(rope, offset),
            work_done_progress_params: Default::default(),
        };
        let request = sync.server.request::<request::HoverRequest>(params);
        let (text, utf16) = (sync.text.clone(), sync.utf16);
        cx.background_spawn(async move {
            let mut hover = request.await?;
            if let Some(hover) = &mut hover
                && let Some(range) = &mut hover.range
            {
                *range = convert_range(&text, *range, utf16);
            }
            Ok(hover)
        })
    }
}

impl DefinitionProvider for Bridge {
    fn definitions(
        &self,
        rope: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let mut sync = self.sync.borrow_mut();
        let params = GotoDefinitionParams {
            text_document_position_params: sync.position_params(rope, offset),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let request = sync.server.request::<request::GotoDefinition>(params);
        let (text, utf16, own) = (sync.text.clone(), sync.utf16, self.path.clone());
        cx.background_spawn(async move {
            let links = match request.await? {
                None => Vec::new(),
                Some(GotoDefinitionResponse::Scalar(location)) => vec![link(location)],
                Some(GotoDefinitionResponse::Array(locations)) => {
                    locations.into_iter().map(link).collect()
                }
                Some(GotoDefinitionResponse::Link(links)) => links,
            };
            // Other files' positions are converted with those files' text.
            Ok(links
                .into_iter()
                .map(|mut l| {
                    if utf16 {
                        let target = uri_to_path(&l.target_uri);
                        let other = target
                            .as_deref()
                            .filter(|p| *p != own)
                            .and_then(|p| std::fs::read_to_string(p).ok());
                        let text = other.as_deref().unwrap_or(&text);
                        l.target_range = convert_range(text, l.target_range, true);
                        l.target_selection_range =
                            convert_range(text, l.target_selection_range, true);
                    }
                    l
                })
                .collect())
        })
    }
}

fn link(location: Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: location.uri,
        target_range: location.range,
        target_selection_range: location.range,
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow the built-in one.
    use super::prepare_completions;
    use lsp_types::{
        CompletionItem, CompletionResponse, CompletionTextEdit, InsertTextFormat, Position,
        TextEdit,
    };

    #[test]
    fn prepares_completions() {
        let text = "let 😀 = fo";
        let item = CompletionItem {
            label: "foo".into(),
            sort_text: Some("b".into()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                // UTF-16: "let 😀 = " is 9 units, 8 characters.
                range: lsp_types::Range::new(Position::new(0, 9), Position::new(0, 11)),
                new_text: "foo(${1:x})$0".into(),
            })),
            ..Default::default()
        };
        let first = CompletionItem {
            label: "fob".into(),
            sort_text: Some("a".into()),
            ..Default::default()
        };
        let items = prepare_completions(CompletionResponse::Array(vec![item, first]), text, true);
        assert_eq!(items[0].label, "fob");
        let Some(CompletionTextEdit::Edit(edit)) = &items[1].text_edit else {
            panic!()
        };
        assert_eq!(
            edit.range,
            lsp_types::Range::new(Position::new(0, 8), Position::new(0, 10))
        );
        assert_eq!(edit.new_text, "foo(x)");
    }
}
