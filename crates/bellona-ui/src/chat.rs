use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bellona_core::{ProjectConfig, run_provider_cli_in_dir_streaming};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Selectable, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::components::{IconButton, colors, radius};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadStatus {
    Idle,
    Running,
    Waiting,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub role: ChatRole,
    pub author: String,
    pub provider: Option<String>,
    pub content: String,
    pub tool_events: Vec<String>,
    #[serde(default)]
    pub duration_secs: Option<u64>,
    #[serde(default)]
    pub changed_files_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatThread {
    pub id: String,
    pub title: String,
    pub domain: Option<String>,
    pub provider: String,
    pub mode: String,
    pub status: ThreadStatus,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone)]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub domain: Option<String>,
    pub provider: String,
    pub status: ThreadStatus,
    pub message_count: usize,
}

pub enum ChatEvent {
    ThreadsChanged,
    OpenMap,
    OpenIde,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompletionMode {
    Mention(String),
    Slash(String),
}

const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/plan", "Switch to Read-Only Plan mode"),
    ("/turbo", "Switch to Turbo execution mode"),
    ("/ask", "Switch to Ask Before Edits mode"),
    ("/compact", "Compact older messages in this thread"),
    ("/new", "Start a new conversation"),
    ("/map", "Open 2.5D Command Map"),
    ("/ide", "Open Workspace IDE"),
    ("/clear", "Clear messages in active thread"),
];

pub struct ChatWorkspace {
    project_path: PathBuf,
    available_providers: Vec<String>,
    domains: Vec<String>,
    project_files: Vec<String>,
    plugins_list: Vec<String>,
    git_changed_files: Vec<String>,
    threads: Vec<ChatThread>,
    active_thread_id: Option<String>,
    composer: Entity<TextareaState>,
    scroll_handle: ScrollHandle,
    selected_provider: String,
    selected_effort: String,
    selected_mode: String,
    running_started: Option<Instant>,
    live_stream_lines: Vec<String>,
    show_overview: bool,
    expanded_traces: HashSet<String>,
    copied_msg_id: Option<String>,
    dictation_hint: Option<String>,
    completion_dismissed: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ChatWorkspace {}

impl ChatWorkspace {
    pub fn new(
        project_path: PathBuf,
        config: Option<&ProjectConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Ask anything, @ to mention, / for actions")
        });
        let sub_composer = cx.subscribe(&composer, |this, ent, ev: &InputEvent, cx| {
            match ev {
                InputEvent::Change => {
                    let _ = ent;
                    this.completion_dismissed = false;
                    this.dictation_hint = None;
                    cx.notify();
                }
                InputEvent::PressEnter { secondary: true, .. } => {
                    // Handled by on_key_down Cmd+Enter
                }
                _ => {}
            }
        });

        let available_providers = Self::extract_providers(config);
        let domains = Self::extract_domains(config);
        let project_files = collect_project_files(&project_path);
        let plugins_list = collect_plugins(&project_path);
        let git_changed_files = collect_git_changed_files(&project_path);
        let selected_provider = available_providers
            .first()
            .cloned()
            .unwrap_or_else(|| "anthropic".to_string());
        let threads = Self::load_threads(&project_path);
        let active_thread_id = threads.first().map(|t| t.id.clone());

        Self {
            project_path,
            available_providers,
            domains,
            project_files,
            plugins_list,
            git_changed_files,
            threads,
            active_thread_id,
            composer,
            scroll_handle: ScrollHandle::new(),
            selected_provider,
            selected_effort: "Medium".to_string(),
            selected_mode: "Turbo".to_string(),
            running_started: None,
            live_stream_lines: Vec::new(),
            show_overview: true,
            expanded_traces: HashSet::new(),
            copied_msg_id: None,
            dictation_hint: None,
            completion_dismissed: false,
            _subscriptions: vec![sub_composer],
        }
    }

    fn extract_providers(config: Option<&ProjectConfig>) -> Vec<String> {
        let mut list = config
            .map(|c| c.connected_providers.clone())
            .unwrap_or_default();
        if let Some(init) = config.map(|c| c.initial_provider.clone())
            && !list.contains(&init)
        {
            list.insert(0, init);
        }
        if list.is_empty() {
            list.push("anthropic".to_string());
        }
        list
    }

    fn extract_domains(config: Option<&ProjectConfig>) -> Vec<String> {
        config
            .map(|c| c.domains.iter().map(|d| d.name.clone()).collect())
            .unwrap_or_default()
    }

    fn threads_file(project_path: &Path) -> PathBuf {
        project_path.join(".bellona").join("threads.json")
    }

    fn load_threads(project_path: &Path) -> Vec<ChatThread> {
        let path = Self::threads_file(project_path);
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(parsed) = serde_json::from_str::<Vec<ChatThread>>(&raw)
        {
            return parsed;
        }
        Vec::new()
    }

    fn save_threads(&self) {
        let path = Self::threads_file(&self.project_path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.threads) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn set_project(
        &mut self,
        project_path: PathBuf,
        config: Option<&ProjectConfig>,
        cx: &mut Context<Self>,
    ) {
        self.project_path = project_path;
        self.available_providers = Self::extract_providers(config);
        self.domains = Self::extract_domains(config);
        self.project_files = collect_project_files(&self.project_path);
        self.plugins_list = collect_plugins(&self.project_path);
        self.git_changed_files = collect_git_changed_files(&self.project_path);
        if !self.available_providers.contains(&self.selected_provider) {
            self.selected_provider = self
                .available_providers
                .first()
                .cloned()
                .unwrap_or_else(|| "anthropic".to_string());
        }
        self.threads = Self::load_threads(&self.project_path);
        self.active_thread_id = self.threads.first().map(|t| t.id.clone());
        self.live_stream_lines.clear();
        self.running_started = None;
        self.expanded_traces.clear();
        self.completion_dismissed = false;
        cx.emit(ChatEvent::ThreadsChanged);
        cx.notify();
    }

    pub fn threads_summary(&self) -> Vec<ThreadSummary> {
        self.threads
            .iter()
            .map(|t| ThreadSummary {
                id: t.id.clone(),
                title: t.title.clone(),
                domain: t.domain.clone(),
                provider: t.provider.clone(),
                status: t.status,
                message_count: t.messages.len(),
            })
            .collect()
    }

    pub fn active_thread_id(&self) -> Option<&str> {
        self.active_thread_id.as_deref()
    }

    pub fn active_thread_title(&self) -> Option<&str> {
        let id = self.active_thread_id.as_deref()?;
        self.threads
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.as_str())
    }

    pub fn select_thread(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(t) = self.threads.iter().find(|t| t.id == id) {
            self.active_thread_id = Some(t.id.clone());
            self.selected_provider = t.provider.clone();
            self.selected_mode = t.mode.clone();
            self.scroll_handle.scroll_to_bottom();
            cx.notify();
        }
    }

    pub fn create_thread(&mut self, domain: Option<String>, cx: &mut Context<Self>) -> String {
        let id = format!(
            "thr-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        let title = match &domain {
            Some(d) => format!("{d} Thread"),
            None => format!("Thread {}", self.threads.len() + 1),
        };
        let thread = ChatThread {
            id: id.clone(),
            title,
            domain,
            provider: self.selected_provider.clone(),
            mode: self.selected_mode.clone(),
            status: ThreadStatus::Idle,
            messages: Vec::new(),
        };
        self.threads.insert(0, thread);
        self.active_thread_id = Some(id.clone());
        self.save_threads();
        cx.emit(ChatEvent::ThreadsChanged);
        cx.notify();
        id
    }

    fn set_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        self.selected_provider = provider.clone();
        if let Some(id) = self.active_thread_id.clone()
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
        {
            t.provider = provider;
            self.save_threads();
        }
        cx.notify();
    }

    fn set_effort(&mut self, effort: &str, cx: &mut Context<Self>) {
        self.selected_effort = effort.to_string();
        cx.notify();
    }

    fn set_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.selected_mode = mode.to_string();
        if let Some(id) = self.active_thread_id.clone()
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
        {
            t.mode = self.selected_mode.clone();
            self.save_threads();
        }
        cx.notify();
    }

    fn insert_into_composer(&mut self, snippet: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.composer.read(cx).value().to_string();
        let next = if current.is_empty() || current.ends_with(' ') || current.ends_with('\n') {
            format!("{current}{snippet}")
        } else {
            format!("{current} {snippet}")
        };
        self.composer.update(cx, |state, cx| {
            state.set_value(&next, window, cx);
        });
        self.completion_dismissed = true;
        cx.notify();
    }

    fn apply_mention(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.composer.read(cx).value().to_string();
        let next = if let Some(pos) = current.rfind('@') {
            format!("{}@{} ", &current[..pos], target)
        } else {
            format!("{current} @{target} ")
        };
        self.composer.update(cx, |state, cx| {
            state.set_value(&next, window, cx);
        });
        self.completion_dismissed = true;
        cx.notify();
    }

    fn execute_slash_command(&mut self, cmd: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let normalized = cmd.trim().to_ascii_lowercase();
        let handled = match normalized.as_str() {
            "/plan" => {
                self.set_mode("Plan", cx);
                true
            }
            "/turbo" => {
                self.set_mode("Turbo", cx);
                true
            }
            "/ask" => {
                self.set_mode("Ask", cx);
                true
            }
            "/new" => {
                self.create_thread(None, cx);
                true
            }
            "/map" => {
                cx.emit(ChatEvent::OpenMap);
                true
            }
            "/ide" => {
                cx.emit(ChatEvent::OpenIde);
                true
            }
            "/clear" => {
                if let Some(id) = self.active_thread_id.clone()
                    && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
                {
                    t.messages.clear();
                    t.status = ThreadStatus::Idle;
                    self.save_threads();
                    cx.emit(ChatEvent::ThreadsChanged);
                }
                true
            }
            "/compact" => {
                if let Some(id) = self.active_thread_id.clone()
                    && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
                    && t.messages.len() > 2
                {
                    let count = t.messages.len();
                    let last = t.messages.pop();
                    t.messages.clear();
                    t.messages.push(ChatMessage {
                        id: format!("msg-compact-{count}"),
                        role: ChatRole::Assistant,
                        author: "Bellona".to_string(),
                        provider: None,
                        content: format!("Compacted {count} earlier messages into thread context."),
                        tool_events: Vec::new(),
                        duration_secs: None,
                        changed_files_count: None,
                    });
                    if let Some(m) = last {
                        t.messages.push(m);
                    }
                    self.save_threads();
                    cx.emit(ChatEvent::ThreadsChanged);
                }
                true
            }
            _ => false,
        };
        if handled {
            self.composer.update(cx, |state, cx| {
                state.set_value("", window, cx);
            });
            self.completion_dismissed = false;
            cx.notify();
        }
        handled
    }

    fn attach_file_to_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo_root = self.project_path.clone();
        let win_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let out = std::process::Command::new("osascript")
                        .args(["-e", "POSIX path of (choose file with prompt \"Attach file to prompt\")"])
                        .output()
                        .ok()?;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !s.is_empty() {
                            let p = PathBuf::from(&s);
                            let rel = p.strip_prefix(&repo_root).unwrap_or(&p);
                            return Some(format!("@{} ", rel.display()));
                        }
                    }
                    None
                })
                .await;
            if let Some(mention) = picked {
                let _ = cx.update_window(win_handle, |_, window, cx| {
                    let _ = this.update(cx, |view, cx| {
                        view.insert_into_composer(&mention, window, cx);
                    });
                });
            }
        })
        .detach();
    }

    fn trigger_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictation_hint = Some("Dictation triggered (press Fn twice if macOS Dictation isn't enabled)".to_string());
        cx.notify();
        std::thread::spawn(|| {
            let _ = std::process::Command::new("osascript")
                .args(["-e", "tell application \"System Events\" to key code 63"])
                .output();
        });
    }

    fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.composer.read(cx).value().trim().to_string();
        if prompt.is_empty() || self.running_started.is_some() {
            return;
        }
        if prompt.starts_with('/') && self.execute_slash_command(&prompt, window, cx) {
            return;
        }
        self.composer.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
        self.completion_dismissed = false;
        self.dispatch_prompt_text(prompt, cx);
    }

    fn retry_last_prompt(&mut self, cx: &mut Context<Self>) {
        if self.running_started.is_some() {
            return;
        }
        let last_user_prompt = self
            .active_thread_id
            .as_deref()
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
            .and_then(|t| {
                t.messages
                    .iter()
                    .rev()
                    .find(|m| m.role == ChatRole::User)
                    .map(|m| m.content.clone())
            });
        if let Some(prompt) = last_user_prompt {
            self.dispatch_prompt_text(prompt, cx);
        }
    }

    fn dispatch_prompt_text(&mut self, prompt: String, cx: &mut Context<Self>) {
        let thread_id = match self.active_thread_id.clone() {
            Some(id) if self.threads.iter().any(|t| t.id == id) => id,
            _ => self.create_thread(None, cx),
        };

        let provider = self.selected_provider.clone();
        let mode = self.selected_mode.clone();
        let mut domain_scope: Option<String> = None;

        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            if t.messages.is_empty() && t.domain.is_none() {
                let short_title: String = prompt.chars().take(42).collect();
                t.title = if prompt.chars().count() > 42 {
                    format!("{short_title}...")
                } else {
                    short_title
                };
            }
            domain_scope = t.domain.clone();
            t.provider = provider.clone();
            t.mode = mode.clone();
            t.status = ThreadStatus::Running;
            t.messages.push(ChatMessage {
                id: format!("msg-u-{}", t.messages.len() + 1),
                role: ChatRole::User,
                author: "You".to_string(),
                provider: None,
                content: prompt.clone(),
                tool_events: Vec::new(),
                duration_secs: None,
                changed_files_count: None,
            });
        }
        self.save_threads();
        self.running_started = Some(Instant::now());
        self.live_stream_lines.clear();
        self.scroll_handle.scroll_to_bottom();
        cx.emit(ChatEvent::ThreadsChanged);
        cx.notify();

        let effort = self.selected_effort.clone();
        let full_prompt = match (&domain_scope, mode.as_str()) {
            (Some(dom), "Plan") => format!(
                "[Mode: Read-Only Plan | Reasoning Effort: {effort} | Domain: {dom}]\nProvide a concise, actionable plan without editing files.\n\nUser request:\n{prompt}"
            ),
            (Some(dom), "Ask") => format!(
                "[Mode: Ask Before Edits | Reasoning Effort: {effort} | Domain: {dom}]\nExplain your proposed changes and ask for confirmation before modifying files.\n\nUser request:\n{prompt}"
            ),
            (Some(dom), _) => format!(
                "[Mode: {mode} | Reasoning Effort: {effort} | Domain: {dom}]\n\n{prompt}"
            ),
            (None, "Plan") => format!(
                "[Mode: Read-Only Plan | Reasoning Effort: {effort}]\nProvide a concise, actionable plan without editing files.\n\nUser request:\n{prompt}"
            ),
            (None, "Ask") => format!(
                "[Mode: Ask Before Edits | Reasoning Effort: {effort}]\nExplain your proposed changes and ask for confirmation before modifying files.\n\nUser request:\n{prompt}"
            ),
            (None, _) => format!("[Mode: {mode} | Reasoning Effort: {effort}]\n\n{prompt}"),
        };

        enum StreamMsg {
            Line(String),
            Done(Result<String, String>, Vec<String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<StreamMsg>();
        let repo_root = self.project_path.clone();
        let prov_for_thread = provider.clone();

        std::thread::spawn(move || {
            let res = run_provider_cli_in_dir_streaming(
                Some(&repo_root),
                &prov_for_thread,
                &full_prompt,
                &mut |line| {
                    let _ = tx.send(StreamMsg::Line(line.to_string()));
                },
            )
            .map_err(|e| e.to_string());
            let changed = collect_git_changed_files(&repo_root);
            let _ = tx.send(StreamMsg::Done(res, changed));
        });

        let tid = thread_id;
        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                StreamMsg::Line(l) => {
                                    view.live_stream_lines.push(l);
                                    if view.live_stream_lines.len() > 60 {
                                        view.live_stream_lines.remove(0);
                                    }
                                    view.scroll_handle.scroll_to_bottom();
                                }
                                StreamMsg::Done(res, changed_files) => {
                                    let elapsed = view
                                        .running_started
                                        .map(|s| s.elapsed().as_secs())
                                        .unwrap_or(0);
                                    view.running_started = None;
                                    view.git_changed_files = changed_files;
                                    let changed_count = if view.git_changed_files.is_empty() {
                                        None
                                    } else {
                                        Some(view.git_changed_files.len())
                                    };
                                    let events = std::mem::take(&mut view.live_stream_lines);
                                    if let Some(t) = view.threads.iter_mut().find(|t| t.id == tid) {
                                        match res {
                                            Ok(reply) => {
                                                t.status = ThreadStatus::Done;
                                                t.messages.push(ChatMessage {
                                                    id: format!("msg-a-{}", t.messages.len() + 1),
                                                    role: ChatRole::Assistant,
                                                    author: provider_label(&provider).to_string(),
                                                    provider: Some(provider.clone()),
                                                    content: reply.trim().to_string(),
                                                    tool_events: events,
                                                    duration_secs: Some(elapsed),
                                                    changed_files_count: changed_count,
                                                });
                                            }
                                            Err(err) => {
                                                t.status = ThreadStatus::Error;
                                                t.messages.push(ChatMessage {
                                                    id: format!("msg-e-{}", t.messages.len() + 1),
                                                    role: ChatRole::Assistant,
                                                    author: provider_label(&provider).to_string(),
                                                    provider: Some(provider.clone()),
                                                    content: format!("Error: {err}"),
                                                    tool_events: events,
                                                    duration_secs: Some(elapsed),
                                                    changed_files_count: None,
                                                });
                                            }
                                        }
                                    }
                                    view.save_threads();
                                    view.scroll_handle.scroll_to_bottom();
                                    cx.emit(ChatEvent::ThreadsChanged);
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn render_overview_sidebar(
        &self,
        active_thread: Option<&ChatThread>,
        is_running: bool,
        elapsed_secs: u64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let running_count = self
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Running)
            .count();

        v_flex()
            .id("chat-overview-scroll")
            .w(px(252.0))
            .h_full()
            .flex_shrink_0()
            .p(px(12.0))
            .gap(px(12.0))
            .rounded(radius::PANEL)
            .bg(colors::bg_card())
            .border_1()
            .border_color(colors::border_subtle())
            .overflow_y_scroll()
            // Header
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors::text_primary())
                            .child("Overview"),
                    )
                    .child(
                        IconButton::new("ov-close", IconName::ChevronRight, "Hide Overview")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_overview = false;
                                cx.notify();
                            })),
                    ),
            )
            // Quick Links
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        Button::new("ov-review")
                            .ghost()
                            .compact()
                            .with_size(Size::Small)
                            .w_full()
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .child(Icon::new(IconName::GitBranch).size(px(13.0)))
                                            .child("Review"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if self.git_changed_files.is_empty() {
                                                colors::text_dim()
                                            } else {
                                                colors::signal_green()
                                            })
                                            .child(format!("{} files", self.git_changed_files.len())),
                                    ),
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ChatEvent::OpenIde);
                            })),
                    )
                    .child(
                        Button::new("ov-map")
                            .ghost()
                            .compact()
                            .with_size(Size::Small)
                            .w_full()
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .child(Icon::new(IconName::Globe).size(px(13.0)))
                                            .child("Command Map"),
                                    )
                                    .child(div().text_xs().text_color(colors::text_dim()).child(format!("{}", self.domains.len()))),
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ChatEvent::OpenMap);
                            })),
                    )
                    .child(
                        Button::new("ov-ide")
                            .ghost()
                            .compact()
                            .with_size(Size::Small)
                            .w_full()
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .child(Icon::new(IconName::Code).size(px(13.0)))
                                            .child("Files & IDE"),
                                    )
                                    .child(Icon::new(IconName::ChevronRight).size(px(12.0))),
                            )
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ChatEvent::OpenIde);
                            })),
                    ),
            )
            .child(Separator::horizontal())
            // Coordinators
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors::text_muted())
                                    .child("Coordinators"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::text_dim())
                                    .child(format!("{}", self.domains.len())),
                            ),
                    )
                    .when(self.domains.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(colors::text_dim())
                                .child("No domains scanned yet"),
                        )
                    })
                    .children(self.domains.iter().take(6).enumerate().map(|(i, dom)| {
                        let dom_name = dom.clone();
                        Button::new(("ov-dom", i))
                            .ghost()
                            .compact()
                            .with_size(Size::Small)
                            .w_full()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(colors::text_dim()).flex_shrink_0())
                                    .child(div().text_xs().text_color(colors::text_secondary()).truncate().child(dom.clone())),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.create_thread(Some(dom_name.clone()), cx);
                            }))
                    })),
            )
            .child(Separator::horizontal())
            // Background Tasks
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors::text_muted())
                                    .child("Background Tasks"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::text_dim())
                                    .child(format!("{running_count}")),
                            ),
                    )
                    .child(if is_running {
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::signal_amber())
                                    .child(format!("{} turn ({elapsed_secs}s)", provider_label(&self.selected_provider))),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(colors::text_dim())
                            .child("Idle")
                            .into_any_element()
                    }),
            )
            // Thread Details
            .when_some(active_thread, |el, thr| {
                el.child(Separator::horizontal()).child(
                    v_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors::text_muted())
                                .child("Active Thread"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors::text_secondary())
                                .child(format!(
                                    "{} messages · {} ({})",
                                    thr.messages.len(),
                                    thr.mode,
                                    self.selected_effort
                                )),
                        ),
                )
            })
    }

    fn render_completion_popup(
        &self,
        mode: Option<CompletionMode>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mode = mode?;
        match mode {
            CompletionMode::Slash(q) => {
                let q_low = q.to_ascii_lowercase();
                let matches: Vec<(&'static str, &'static str)> = SLASH_COMMANDS
                    .iter()
                    .copied()
                    .filter(|(cmd, desc)| {
                        q_low.is_empty()
                            || cmd.contains(&q_low)
                            || desc.to_ascii_lowercase().contains(&q_low)
                    })
                    .collect();
                if matches.is_empty() {
                    return None;
                }
                Some(
                    v_flex()
                        .w_full()
                        .max_w(px(740.0))
                        .p(px(6.0))
                        .gap(px(2.0))
                        .rounded(radius::CARD)
                        .bg(colors::bg_elevated())
                        .border_1()
                        .border_color(colors::border_card())
                        .shadow_lg()
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors::text_dim())
                                .child("COMMANDS"),
                        )
                        .children(matches.into_iter().enumerate().map(|(i, (cmd, desc))| {
                            Button::new(("slash-item", i))
                                .ghost()
                                .compact()
                                .with_size(Size::Small)
                                .w_full()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            h_flex()
                                                .gap(px(8.0))
                                                .items_center()
                                                .child(Icon::new(IconName::Terminal).size(px(12.0)))
                                                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(cmd)),
                                        )
                                        .child(div().text_xs().text_color(colors::text_muted()).child(desc)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.execute_slash_command(cmd, window, cx);
                                }))
                        }))
                        .into_any_element(),
                )
            }
            CompletionMode::Mention(q) => {
                let q_low = q.to_ascii_lowercase();
                let mut items: Vec<(String, &'static str, IconName)> = Vec::new();
                for f in &self.project_files {
                    if q_low.is_empty() || f.to_ascii_lowercase().contains(&q_low) {
                        items.push((f.clone(), "File", IconName::FileText));
                    }
                    if items.len() >= 6 {
                        break;
                    }
                }
                for p in &self.plugins_list {
                    if q_low.is_empty() || p.to_ascii_lowercase().contains(&q_low) {
                        items.push((p.clone(), "Plugin", IconName::Sparkles));
                    }
                    if items.len() >= 10 {
                        break;
                    }
                }
                for d in &self.domains {
                    if q_low.is_empty() || d.to_ascii_lowercase().contains(&q_low) {
                        items.push((d.clone(), "Domain", IconName::Globe));
                    }
                    if items.len() >= 12 {
                        break;
                    }
                }
                if items.is_empty() {
                    return None;
                }
                Some(
                    v_flex()
                        .w_full()
                        .max_w(px(740.0))
                        .p(px(6.0))
                        .gap(px(2.0))
                        .rounded(radius::CARD)
                        .bg(colors::bg_elevated())
                        .border_1()
                        .border_color(colors::border_card())
                        .shadow_lg()
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors::text_dim())
                                .child("FILES & PLUGINS"),
                        )
                        .children(items.into_iter().enumerate().map(|(i, (target, kind, icon))| {
                            let target_clone = target.clone();
                            Button::new(("mention-item", i))
                                .ghost()
                                .compact()
                                .with_size(Size::Small)
                                .w_full()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            h_flex()
                                                .gap(px(8.0))
                                                .items_center()
                                                .min_w_0()
                                                .child(Icon::new(icon).size(px(12.0)))
                                                .child(div().text_xs().text_color(colors::text_primary()).truncate().child(format!("@{target}"))),
                                        )
                                        .child(div().text_size(px(10.0)).text_color(colors::text_dim()).child(kind)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.apply_mention(&target_clone, window, cx);
                                }))
                        }))
                        .into_any_element(),
                )
            }
        }
    }
}

impl Render for ChatWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer_val = self.composer.read(cx).value().to_string();
        let composer_empty = composer_val.trim().is_empty();
        let live_completion = if self.completion_dismissed {
            None
        } else {
            detect_completion(&composer_val)
        };
        let active_thread = self
            .active_thread_id
            .as_deref()
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
            .cloned();
        let is_running = self.running_started.is_some();
        let elapsed_secs = self
            .running_started
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        let project_name = self
            .project_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "workspace".into());

        h_flex()
            .size_full()
            .p(px(12.0))
            .gap(px(12.0))
            .overflow_hidden()
            // Center Chat Column
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    // Subtle Top Action Strip
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .px(px(12.0))
                            .pb(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::text_muted())
                                    .child(match active_thread.as_ref().and_then(|t| t.domain.as_ref()) {
                                        Some(dom) => format!("{project_name} · {dom}"),
                                        None => format!("{project_name} · Root Orchestrator"),
                                    }),
                            )
                            .child(
                                h_flex()
                                    .gap(px(4.0))
                                    .items_center()
                                    .child(
                                        IconButton::new("chat-new-thread", IconName::Plus, "New Conversation")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_thread(None, cx);
                                            })),
                                    )
                                    .when(!self.show_overview, |row| {
                                        row.child(
                                            IconButton::new("ov-open", IconName::PanelLeft, "Show Overview Panel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_overview = true;
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            ),
                    )
                    // Borderless Editorial Message Stream
                    .child(
                        v_flex()
                            .id("chat-timeline-scroll")
                            .track_scroll(&self.scroll_handle)
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scroll()
                            .items_center()
                            .px(px(20.0))
                            .py(px(12.0))
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(740.0))
                                    .gap(px(20.0))
                                    .pb(px(16.0))
                                    .when(
                                        active_thread
                                            .as_ref()
                                            .map(|t| t.messages.is_empty())
                                            .unwrap_or(true)
                                            && !is_running,
                                        |el| {
                                            el.child(
                                                v_flex()
                                                    .w_full()
                                                    .items_center()
                                                    .justify_center()
                                                    .py(px(72.0))
                                                    .gap(px(8.0))
                                                    .child(
                                                        div()
                                                            .text_base()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(colors::text_primary())
                                                            .child(format!("Ready in {project_name}")),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(colors::text_muted())
                                                            .child("Type @ to mention a file or domain, / for actions, or ask your agent anything."),
                                                    ),
                                            )
                                        },
                                    )
                                    .children(
                                        active_thread
                                            .as_ref()
                                            .map(|t| t.messages.clone())
                                            .unwrap_or_default()
                                            .into_iter()
                                            .enumerate()
                                            .map(|(m_idx, msg)| {
                                                if msg.role == ChatRole::User {
                                                    h_flex()
                                                        .w_full()
                                                        .justify_end()
                                                        .child(
                                                            div()
                                                                .max_w(px(560.0))
                                                                .px(px(16.0))
                                                                .py(px(9.0))
                                                                .rounded(radius::ISLAND)
                                                                .bg(colors::bg_elevated())
                                                                .border_1()
                                                                .border_color(colors::border_subtle())
                                                                .text_sm()
                                                                .text_color(colors::text_primary())
                                                                .child(msg.content),
                                                        )
                                                        .into_any_element()
                                                } else {
                                                    let msg_id = msg.id.clone();
                                                    let trace_open = self.expanded_traces.contains(&msg_id);
                                                    let has_trace = !msg.tool_events.is_empty();
                                                    let worked_label = match msg.duration_secs {
                                                        Some(s) => format!("Worked for {s}s"),
                                                        None => format!("Worked via {}", msg.author),
                                                    };
                                                    let copy_text = msg.content.clone();
                                                    let is_copied = self.copied_msg_id.as_deref() == Some(msg_id.as_str());
                                                    let msg_id_trace = msg_id.clone();
                                                    let msg_id_copy = msg_id.clone();

                                                    v_flex()
                                                        .w_full()
                                                        .gap(px(10.0))
                                                        // Collapsible "Worked for Xs"
                                                        .when(has_trace || msg.duration_secs.is_some(), |col| {
                                                            col.child(
                                                                Button::new(("worked-toggle", m_idx))
                                                                    .ghost()
                                                                    .compact()
                                                                    .with_size(Size::Small)
                                                                    .child(
                                                                        h_flex()
                                                                            .gap(px(4.0))
                                                                            .items_center()
                                                                            .text_xs()
                                                                            .text_color(colors::text_muted())
                                                                            .child(worked_label)
                                                                            .when(has_trace, |r| {
                                                                                r.child(
                                                                                    Icon::new(if trace_open {
                                                                                        IconName::ChevronDown
                                                                                    } else {
                                                                                        IconName::ChevronRight
                                                                                    })
                                                                                    .size(px(12.0)),
                                                                                )
                                                                            }),
                                                                    )
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        if this.expanded_traces.contains(&msg_id_trace) {
                                                                            this.expanded_traces.remove(&msg_id_trace);
                                                                        } else {
                                                                            this.expanded_traces.insert(msg_id_trace.clone());
                                                                        }
                                                                        cx.notify();
                                                                    })),
                                                            )
                                                        })
                                                        .when(has_trace && trace_open, |col| {
                                                            col.child(
                                                                v_flex()
                                                                    .pl(px(12.0))
                                                                    .border_l_1()
                                                                    .border_color(colors::border_card())
                                                                    .gap(px(3.0))
                                                                    .children(msg.tool_events.iter().map(|ev| {
                                                                        div()
                                                                            .text_xs()
                                                                            .font_family("Menlo")
                                                                            .text_color(colors::text_dim())
                                                                            .child(ev.clone())
                                                                    })),
                                                            )
                                                        })
                                                        // Native gpui-kit Markdown rendering
                                                        .child(
                                                            TextView::markdown(("msg-md", m_idx), msg.content.clone())
                                                                .selectable(true),
                                                        )
                                                        // Changed Files Review Bar (like preview)
                                                        .when_some(msg.changed_files_count.filter(|&n| n > 0), |col, n| {
                                                            col.child(
                                                                h_flex()
                                                                    .w_full()
                                                                    .justify_between()
                                                                    .items_center()
                                                                    .px(px(12.0))
                                                                    .py(px(8.0))
                                                                    .rounded(radius::CARD)
                                                                    .bg(colors::bg_card())
                                                                    .border_1()
                                                                    .border_color(colors::border_subtle())
                                                                    .child(
                                                                        h_flex()
                                                                            .gap(px(6.0))
                                                                            .items_center()
                                                                            .text_xs()
                                                                            .text_color(colors::text_secondary())
                                                                            .child(format!("{n} files changed"))
                                                                            .child(Icon::new(IconName::ChevronRight).size(px(12.0))),
                                                                    )
                                                                    .child(
                                                                        Button::new(("review-files", m_idx))
                                                                            .outline()
                                                                            .compact()
                                                                            .with_size(Size::Small)
                                                                            .label("Review")
                                                                            .on_click(cx.listener(|_, _, _, cx| {
                                                                                cx.emit(ChatEvent::OpenIde);
                                                                            })),
                                                                    ),
                                                            )
                                                        })
                                                        // Action toolbar underneath
                                                        .child(
                                                            h_flex()
                                                                .gap(px(6.0))
                                                                .items_center()
                                                                .child(
                                                                    IconButton::new(
                                                                        ("copy-msg", m_idx),
                                                                        IconName::Copy,
                                                                        if is_copied { "Copied!" } else { "Copy Response" },
                                                                    )
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                                                                        this.copied_msg_id = Some(msg_id_copy.clone());
                                                                        cx.notify();
                                                                    })),
                                                                )
                                                                .child(
                                                                    IconButton::new(("retry-msg", m_idx), IconName::RefreshCw, "Retry Prompt")
                                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                                            this.retry_last_prompt(cx);
                                                                        })),
                                                                )
                                                                .when_some(msg.provider, |row, p| {
                                                                    row.child(
                                                                        div()
                                                                            .pl(px(4.0))
                                                                            .text_xs()
                                                                            .text_color(colors::text_dim())
                                                                            .child(provider_label(&p)),
                                                                    )
                                                                }),
                                                        )
                                                        .into_any_element()
                                                }
                                            }),
                                    )
                                    // Live running turn output
                                    .when(is_running, |el| {
                                        el.child(
                                            v_flex()
                                                .w_full()
                                                .gap(px(8.0))
                                                .child(
                                                    h_flex()
                                                        .gap(px(8.0))
                                                        .items_center()
                                                        .child(Spinner::new().small())
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(colors::signal_amber())
                                                                .child(format!(
                                                                    "Working via {} ({elapsed_secs}s)",
                                                                    provider_label(&self.selected_provider)
                                                                )),
                                                        ),
                                                )
                                                .when(!self.live_stream_lines.is_empty(), |col| {
                                                    col.child(
                                                        v_flex()
                                                            .pl(px(12.0))
                                                            .border_l_1()
                                                            .border_color(colors::border_card())
                                                            .gap(px(3.0))
                                                            .children(self.live_stream_lines.iter().rev().take(6).rev().map(|l| {
                                                                div()
                                                                    .text_xs()
                                                                    .font_family("Menlo")
                                                                    .text_color(colors::text_muted())
                                                                    .child(l.clone())
                                                            })),
                                                    )
                                                }),
                                        )
                                    }),
                            ),
                    )
                    // Floating Bottom Composer + Live @ / Completion Popup
                    .child(
                        v_flex()
                            .w_full()
                            .items_center()
                            .px(px(20.0))
                            .pb(px(6.0))
                            .pt(px(4.0))
                            .gap(px(6.0))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if ev.keystroke.modifiers.platform && ev.keystroke.key == "enter" {
                                    this.send_prompt(window, cx);
                                } else if ev.keystroke.key == "escape" && !this.completion_dismissed {
                                    this.completion_dismissed = true;
                                    cx.notify();
                                }
                            }))
                            .when_some(self.render_completion_popup(live_completion, cx), |col, popup| col.child(popup))
                            .child(
                                v_flex()
                                    .relative()
                                    .w_full()
                                    .max_w(px(740.0))
                                    .px(px(16.0))
                                    .pt(px(10.0))
                                    .pb(px(9.0))
                                    .gap(px(4.0))
                                    .rounded(px(22.0))
                                    .bg(colors::bg_card())
                                    .border_1()
                                    .border_color(colors::border_card())
                                    .shadow_lg()
                                    .child(
                                        Textarea::new(&self.composer)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(44.0)),
                                    )
                                    .when_some(self.dictation_hint.clone(), |c, hint| {
                                        c.child(div().text_size(px(10.5)).text_color(colors::text_dim()).child(hint))
                                    })
                                    .child({
                                        let chat_entity = cx.entity().clone();
                                        let domains_for_menu = self.domains.clone();
                                        let providers_for_menu = self.available_providers.clone();
                                        let cur_prov = self.selected_provider.clone();
                                        let cur_eff = self.selected_effort.clone();
                                        let cur_mode = self.selected_mode.clone();
                                        let chat_e1 = chat_entity.clone();
                                        let chat_e2 = chat_entity.clone();
                                        let chat_e3 = chat_entity.clone();

                                        h_flex()
                                            .w_full()
                                            .h(px(32.0))
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .gap(px(4.0))
                                                    .items_center()
                                                    .child(
                                                        Popover::new("cmp-attach-popover")
                                                            .anchor(Anchor::BottomLeft)
                                                            .trigger(
                                                                Button::new("cmp-attach")
                                                                    .ghost()
                                                                    .compact()
                                                                    .with_size(Size::Small)
                                                                    .rounded(ButtonRounded::Size(px(999.0)))
                                                                    .tooltip("Attach file, @domain, or /action")
                                                                    .icon(IconName::Plus),
                                                            )
                                                            .content(move |_, _, cx| {
                                                                let pop = cx.entity().clone();
                                                                let e_file = chat_e1.clone();
                                                                let e_new = chat_e1.clone();
                                                                let doms = domains_for_menu.clone();
                                                                let e_dom_base = chat_e1.clone();
                                                                let pop_f = pop.clone();
                                                                let pop_n = pop.clone();
                                                                v_flex()
                                                                    .w(px(230.0))
                                                                    .gap(px(2.0))
                                                                    .child(
                                                                        Button::new("att-file")
                                                                            .ghost()
                                                                            .compact()
                                                                            .with_size(Size::Small)
                                                                            .w_full()
                                                                            .label("Attach File (@path)...")
                                                                            .on_click(move |_, window, cx| {
                                                                                e_file.update(cx, |this, cx| this.attach_file_to_composer(window, cx));
                                                                                pop_f.update(cx, |s, cx| s.dismiss(window, cx));
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        Button::new("att-new-thr")
                                                                            .ghost()
                                                                            .compact()
                                                                            .with_size(Size::Small)
                                                                            .w_full()
                                                                            .label("New Conversation")
                                                                            .on_click(move |_, window, cx| {
                                                                                e_new.update(cx, |this, cx| {
                                                                                    this.create_thread(None, cx);
                                                                                });
                                                                                pop_n.update(cx, |s, cx| s.dismiss(window, cx));
                                                                            }),
                                                                    )
                                                                    .when(!doms.is_empty(), |col| {
                                                                        col.child(Separator::horizontal())
                                                                            .child(
                                                                                div()
                                                                                    .px(px(8.0))
                                                                                    .pt(px(2.0))
                                                                                    .text_size(px(10.0))
                                                                                    .text_color(colors::text_dim())
                                                                                    .child("MENTION DOMAIN"),
                                                                            )
                                                                            .children(doms.iter().take(4).enumerate().map(|(i, dom)| {
                                                                                let tag = format!("@{dom} ");
                                                                                let e_dom = e_dom_base.clone();
                                                                                let pop_d = pop.clone();
                                                                                Button::new(("att-dom", i))
                                                                                    .ghost()
                                                                                    .compact()
                                                                                    .with_size(Size::Small)
                                                                                    .w_full()
                                                                                    .label(format!("@{dom}"))
                                                                                    .on_click(move |_, window, cx| {
                                                                                        e_dom.update(cx, |this, cx| this.insert_into_composer(&tag, window, cx));
                                                                                        pop_d.update(cx, |s, cx| s.dismiss(window, cx));
                                                                                    })
                                                                            }))
                                                                    })
                                                            }),
                                                    )
                                                    .child(
                                                        Popover::new("cmp-provider-popover")
                                                            .anchor(Anchor::BottomLeft)
                                                            .trigger(
                                                                Button::new("chat-provider-pill")
                                                                    .ghost()
                                                                    .compact()
                                                                    .with_size(Size::Small)
                                                                    .rounded(ButtonRounded::Large)
                                                                    .tooltip("Select Model & Reasoning Effort")
                                                                    .child(
                                                                        h_flex()
                                                                            .h(px(20.0))
                                                                            .gap(px(5.0))
                                                                            .items_center()
                                                                            .child(
                                                                                h_flex()
                                                                                    .h(px(14.0))
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .text_color(colors::signal_amber())
                                                                                    .child(Icon::new(IconName::Sparkles).size(px(13.0))),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_xs()
                                                                                    .line_height(px(14.0))
                                                                                    .font_weight(FontWeight::MEDIUM)
                                                                                    .text_color(colors::text_primary())
                                                                                    .child(provider_label(&self.selected_provider)),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_xs()
                                                                                    .line_height(px(14.0))
                                                                                    .text_color(colors::text_muted())
                                                                                    .child(self.selected_effort.clone()),
                                                                            )
                                                                            .child(
                                                                                h_flex()
                                                                                    .h(px(14.0))
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .text_color(colors::text_muted())
                                                                                    .child(Icon::new(IconName::ChevronDown).size(px(11.0))),
                                                                            ),
                                                                    ),
                                                            )
                                                            .content(move |_, _, cx| {
                                                                let pop = cx.entity().clone();
                                                                let provs = providers_for_menu.clone();
                                                                let cp = cur_prov.clone();
                                                                let ce = cur_eff.clone();
                                                                let e_base = chat_e2.clone();
                                                                v_flex()
                                                                    .w(px(220.0))
                                                                    .gap(px(4.0))
                                                                    .child(
                                                                        div()
                                                                            .px(px(6.0))
                                                                            .text_size(px(10.0))
                                                                            .font_weight(FontWeight::SEMIBOLD)
                                                                            .text_color(colors::text_dim())
                                                                            .child("MODEL"),
                                                                    )
                                                                    .children(provs.into_iter().enumerate().map(|(i, p)| {
                                                                        let active = p == cp;
                                                                        let p_clone = p.clone();
                                                                        let e_p = e_base.clone();
                                                                        let pop_p = pop.clone();
                                                                        Button::new(("pick-prov", i))
                                                                            .ghost()
                                                                            .compact()
                                                                            .with_size(Size::Small)
                                                                            .w_full()
                                                                            .selected(active)
                                                                            .child(
                                                                                h_flex()
                                                                                    .w_full()
                                                                                    .justify_between()
                                                                                    .items_center()
                                                                                    .child(provider_label(&p))
                                                                                    .when(active, |r| r.child(Icon::new(IconName::Check).size(px(12.0)))),
                                                                            )
                                                                            .on_click(move |_, window, cx| {
                                                                                e_p.update(cx, |this, cx| this.set_provider(p_clone.clone(), cx));
                                                                                pop_p.update(cx, |s, cx| s.dismiss(window, cx));
                                                                            })
                                                                    }))
                                                                    .child(Separator::horizontal())
                                                                    .child(
                                                                        div()
                                                                            .px(px(6.0))
                                                                            .text_size(px(10.0))
                                                                            .font_weight(FontWeight::SEMIBOLD)
                                                                            .text_color(colors::text_dim())
                                                                            .child("EFFORT"),
                                                                    )
                                                                    .child(
                                                                        h_flex()
                                                                            .gap(px(4.0))
                                                                            .children(["Low", "Medium", "High"].into_iter().enumerate().map(|(i, ef)| {
                                                                                let active = ef == ce;
                                                                                let e_ef = e_base.clone();
                                                                                let pop_e = pop.clone();
                                                                                Button::new(("pick-eff", i))
                                                                                    .ghost()
                                                                                    .compact()
                                                                                    .with_size(Size::Small)
                                                                                    .selected(active)
                                                                                    .flex_1()
                                                                                    .label(ef)
                                                                                    .on_click(move |_, window, cx| {
                                                                                        e_ef.update(cx, |this, cx| this.set_effort(ef, cx));
                                                                                        pop_e.update(cx, |s, cx| s.dismiss(window, cx));
                                                                                    })
                                                                            })),
                                                                    )
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap(px(6.0))
                                                    .items_center()
                                                    .child(
                                                        Popover::new("cmp-mode-popover")
                                                            .anchor(Anchor::BottomRight)
                                                            .trigger(
                                                                Button::new("chat-mode-pill")
                                                                    .ghost()
                                                                    .compact()
                                                                    .with_size(Size::Small)
                                                                    .rounded(ButtonRounded::Large)
                                                                    .tooltip("Execution & Permission Mode")
                                                                    .child(
                                                                        h_flex()
                                                                            .h(px(20.0))
                                                                            .gap(px(5.0))
                                                                            .items_center()
                                                                            .child(
                                                                                h_flex()
                                                                                    .h(px(14.0))
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .text_color(colors::text_muted())
                                                                                    .child(Icon::new(IconName::ShieldCheck).size(px(13.0))),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_xs()
                                                                                    .line_height(px(14.0))
                                                                                    .text_color(colors::text_secondary())
                                                                                    .child(self.selected_mode.clone()),
                                                                            )
                                                                            .child(
                                                                                h_flex()
                                                                                    .h(px(14.0))
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .text_color(colors::text_muted())
                                                                                    .child(Icon::new(IconName::ChevronDown).size(px(11.0))),
                                                                            ),
                                                                    ),
                                                            )
                                                            .content(move |_, _, cx| {
                                                                let pop = cx.entity().clone();
                                                                let cm = cur_mode.clone();
                                                                let e_base = chat_e3.clone();
                                                                v_flex()
                                                                    .w(px(165.0))
                                                                    .gap(px(2.0))
                                                                    .children(["Turbo", "Scoped Auto", "Ask", "Plan"].into_iter().enumerate().map(|(i, m)| {
                                                                        let active = m == cm;
                                                                        let e_m = e_base.clone();
                                                                        let pop_m = pop.clone();
                                                                        Button::new(("pick-mode", i))
                                                                            .ghost()
                                                                            .compact()
                                                                            .with_size(Size::Small)
                                                                            .w_full()
                                                                            .selected(active)
                                                                            .child(
                                                                                h_flex()
                                                                                    .w_full()
                                                                                    .justify_between()
                                                                                    .items_center()
                                                                                    .child(m)
                                                                                    .when(active, |r| r.child(Icon::new(IconName::Check).size(px(12.0)))),
                                                                            )
                                                                            .on_click(move |_, window, cx| {
                                                                                e_m.update(cx, |this, cx| this.set_mode(m, cx));
                                                                                pop_m.update(cx, |s, cx| s.dismiss(window, cx));
                                                                            })
                                                                    }))
                                                            }),
                                                    )
                                                    .child(
                                                        IconButton::new("cmp-mic", IconName::Mic, "Voice Dictation")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.trigger_dictation(cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("chat-send-btn")
                                                            .primary()
                                                            .w(px(30.0))
                                                            .h(px(30.0))
                                                            .rounded(ButtonRounded::Size(px(999.0)))
                                                            .loading(is_running)
                                                            .tooltip("Send (Cmd+Enter)")
                                                            .icon(if composer_empty {
                                                                IconName::AudioLines
                                                            } else {
                                                                IconName::ArrowUp
                                                            })
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.send_prompt(window, cx);
                                                            })),
                                                    ),
                                            )
                                    }),
                            ),
                    ),
            )
            // Right Overview Inspector Sidebar
            .when(self.show_overview, |row| {
                row.child(self.render_overview_sidebar(
                    active_thread.as_ref(),
                    is_running,
                    elapsed_secs,
                    cx,
                ))
            })
    }
}

fn detect_completion(input: &str) -> Option<CompletionMode> {
    if let Some(last_char) = input.chars().last()
        && last_char.is_whitespace()
    {
        return None;
    }
    let token = input.split_whitespace().last().unwrap_or("");
    if let Some(rest) = token.strip_prefix('/') {
        return Some(CompletionMode::Slash(format!("/{rest}")));
    }
    if let Some(rest) = token.strip_prefix('@') {
        return Some(CompletionMode::Mention(rest.to_string()));
    }
    None
}

fn collect_plugins(root: &Path) -> Vec<String> {
    let mut plugins = Vec::new();
    // 1. Project-local .mcp.json servers
    if let Ok(raw) = std::fs::read_to_string(root.join(".mcp.json"))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(obj) = val.get("mcpServers").and_then(|v| v.as_object())
    {
        for k in obj.keys() {
            plugins.push(format!("mcp:{k}"));
        }
    }
    // 2. Project-local .bellona/skills or .claude/skills
    for rel in [".bellona/skills", ".claude/skills", ".agents/skills"] {
        if let Ok(entries) = std::fs::read_dir(root.join(rel)) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') {
                    plugins.push(name);
                }
            }
        }
    }
    // 3. User-level Antigravity plugins if present
    if let Ok(home) = std::env::var("HOME") {
        let p_dir = PathBuf::from(home).join(".gemini/config/plugins");
        if let Ok(entries) = std::fs::read_dir(p_dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') && !plugins.contains(&name) {
                    plugins.push(name);
                }
            }
        }
    }
    plugins.sort();
    plugins.dedup();
    plugins
}

fn collect_project_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
        if depth > 3 || out.len() >= 120 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if out.len() >= 120 {
                break;
            }
            let path = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if matches!(
                name_s.as_ref(),
                ".git" | "target" | "node_modules" | ".bellona" | ".DS_Store"
            ) {
                continue;
            }
            if path.is_dir() {
                walk(base, &path, depth + 1, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                out.push(rel.display().to_string());
            }
        }
    }
    walk(root, root, 0, &mut out);
    out.sort();
    out
}

fn collect_git_changed_files(root: &Path) -> Vec<String> {
    let Ok(out) = std::process::Command::new("git")
        .args(["status", "--short"])
        .current_dir(root)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect()
}

fn provider_label(id: &str) -> &'static str {
    match id {
        "anthropic" => "Claude",
        "openai" => "Codex",
        "gemini" => "Gemini",
        "coderabbit" => "CodeRabbit",
        "ollama" => "Ollama",
        _ => "Agent",
    }
}
