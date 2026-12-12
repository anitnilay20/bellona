use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bellona_core::{ProjectConfig, run_provider_cli_in_dir_streaming};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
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

pub struct ChatWorkspace {
    project_path: PathBuf,
    available_providers: Vec<String>,
    threads: Vec<ChatThread>,
    active_thread_id: Option<String>,
    composer: Entity<TextareaState>,
    scroll_handle: ScrollHandle,
    selected_provider: String,
    selected_mode: String,
    running_started: Option<Instant>,
    live_stream_lines: Vec<String>,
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
                .placeholder("Ask anything, @mention a domain, or dispatch an agent task...")
        });
        let available_providers = Self::extract_providers(config);
        let selected_provider = available_providers
            .first()
            .cloned()
            .unwrap_or_else(|| "anthropic".to_string());
        let threads = Self::load_threads(&project_path);
        let active_thread_id = threads.first().map(|t| t.id.clone());

        Self {
            project_path,
            available_providers,
            threads,
            active_thread_id,
            composer,
            scroll_handle: ScrollHandle::new(),
            selected_provider,
            selected_mode: "Agent".to_string(),
            running_started: None,
            live_stream_lines: Vec::new(),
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

    fn cycle_provider(&mut self, cx: &mut Context<Self>) {
        if self.available_providers.is_empty() {
            return;
        }
        let idx = self
            .available_providers
            .iter()
            .position(|p| p == &self.selected_provider)
            .unwrap_or(0);
        let next = self.available_providers[(idx + 1) % self.available_providers.len()].clone();
        self.selected_provider = next.clone();
        if let Some(id) = self.active_thread_id.clone()
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
        {
            t.provider = next;
            self.save_threads();
        }
        cx.notify();
    }

    fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        self.selected_mode = match self.selected_mode.as_str() {
            "Agent" => "Plan".to_string(),
            "Plan" => "Ask".to_string(),
            _ => "Agent".to_string(),
        };
        if let Some(id) = self.active_thread_id.clone()
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == id)
        {
            t.mode = self.selected_mode.clone();
            self.save_threads();
        }
        cx.notify();
    }

    fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.composer.read(cx).value().trim().to_string();
        if prompt.is_empty() || self.running_started.is_some() {
            return;
        }

        let thread_id = match self.active_thread_id.clone() {
            Some(id) if self.threads.iter().any(|t| t.id == id) => id,
            _ => self.create_thread(None, cx),
        };

        // Clear composer
        self.composer.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });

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
            });
        }
        self.save_threads();
        self.running_started = Some(Instant::now());
        self.live_stream_lines.clear();
        self.scroll_handle.scroll_to_bottom();
        cx.emit(ChatEvent::ThreadsChanged);
        cx.notify();

        let full_prompt = match (&domain_scope, mode.as_str()) {
            (Some(dom), "Plan") => format!(
                "[Mode: Read-Only Plan | Domain: {dom}]\nProvide a concise, actionable plan without editing files.\n\nUser request:\n{prompt}"
            ),
            (Some(dom), _) => format!("[Domain: {dom} | Mode: {mode}]\n\n{prompt}"),
            (None, "Plan") => format!(
                "[Mode: Read-Only Plan]\nProvide a concise, actionable plan without editing files.\n\nUser request:\n{prompt}"
            ),
            (None, _) => prompt,
        };

        enum StreamMsg {
            Line(String),
            Done(Result<String, String>),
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
            let _ = tx.send(StreamMsg::Done(res));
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
                                    if view.live_stream_lines.len() > 40 {
                                        view.live_stream_lines.remove(0);
                                    }
                                    view.scroll_handle.scroll_to_bottom();
                                }
                                StreamMsg::Done(res) => {
                                    view.running_started = None;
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
}

impl Render for ChatWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
            [(elapsed_secs as usize) % 10];
        let project_name = self
            .project_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "workspace".into());

        v_flex()
            .size_full()
            .p(px(16.0))
            .gap(px(12.0))
            // Thread Header
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(radius::CARD)
                    .bg(colors::bg_card())
                    .border_1()
                    .border_color(colors::border_subtle())
                    .child(
                        h_flex()
                            .gap(px(10.0))
                            .items_center()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(match active_thread.as_ref().map(|t| t.status) {
                                        Some(ThreadStatus::Running) => colors::signal_amber(),
                                        Some(ThreadStatus::Done) => colors::signal_green(),
                                        Some(ThreadStatus::Error) => colors::signal_crimson_fg(),
                                        _ => colors::text_dim(),
                                    }),
                            )
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors::text_primary())
                                            .child(
                                                active_thread
                                                    .as_ref()
                                                    .map(|t| t.title.clone())
                                                    .unwrap_or_else(|| "New Agent Thread".to_string()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(colors::text_muted())
                                            .child(match active_thread.as_ref().and_then(|t| t.domain.as_ref()) {
                                                Some(dom) => format!("{project_name} · Coordinator: {dom}"),
                                                None => format!("{project_name} · Root Orchestrator"),
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .child(
                                div()
                                    .id("chat-open-map")
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .text_xs()
                                    .text_color(colors::text_secondary())
                                    .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                    .child("Command Map")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ChatEvent::OpenMap);
                                    })),
                            )
                            .child(
                                div()
                                    .id("chat-open-ide")
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .text_xs()
                                    .text_color(colors::text_secondary())
                                    .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                    .child("IDE")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ChatEvent::OpenIde);
                                    })),
                            )
                            .child(
                                IconButton::new("chat-new-thread", IconName::Plus, "New Thread")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_thread(None, cx);
                                    })),
                            ),
                    ),
            )
            // Message Timeline
            .child(
                v_flex()
                    .id("chat-timeline-scroll")
                    .track_scroll(&self.scroll_handle)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .gap(px(12.0))
                    .pr(px(4.0))
                    .when(
                        active_thread
                            .as_ref()
                            .map(|t| t.messages.is_empty())
                            .unwrap_or(true)
                            && !is_running,
                        |el| {
                            el.child(
                                v_flex()
                                    .flex_1()
                                    .items_center()
                                    .justify_center()
                                    .py(px(48.0))
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors::text_primary())
                                            .child(format!("Start a conversation in {project_name}")),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(colors::text_muted())
                                            .child("Ask a question, plan architecture, or dispatch a task using your connected AI provider."),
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
                            .map(|msg| {
                                let is_user = msg.role == ChatRole::User;
                                v_flex()
                                    .w_full()
                                    .items_end()
                                    .when(!is_user, |d| d.items_start())
                                    .child(
                                        v_flex()
                                            .max_w(px(760.0))
                                            .when(!is_user, |d| d.w_full())
                                            .p(px(12.0))
                                            .gap(px(6.0))
                                            .rounded(radius::CARD)
                                            .bg(if is_user {
                                                colors::bg_elevated()
                                            } else {
                                                colors::bg_card()
                                            })
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .child(
                                                h_flex()
                                                    .gap(px(8.0))
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(colors::text_primary())
                                                            .child(msg.author),
                                                    )
                                                    .when_some(msg.provider, |row, p| {
                                                        row.child(
                                                            div()
                                                                .px(px(6.0))
                                                                .py(px(1.0))
                                                                .rounded(radius::BADGE)
                                                                .bg(colors::bg_base())
                                                                .border_1()
                                                                .border_color(colors::border_subtle())
                                                                .text_size(px(10.0))
                                                                .text_color(colors::text_muted())
                                                                .child(provider_label(&p)),
                                                        )
                                                    }),
                                            )
                                            .when(!msg.tool_events.is_empty(), |card| {
                                                card.child(
                                                    v_flex()
                                                        .p(px(8.0))
                                                        .gap(px(2.0))
                                                        .rounded(radius::CONTROL)
                                                        .bg(colors::bg_base())
                                                        .border_1()
                                                        .border_color(colors::border_subtle())
                                                        .children(msg.tool_events.iter().take(6).map(|ev| {
                                                            div()
                                                                .text_size(px(11.0))
                                                                .font_family("Menlo")
                                                                .text_color(colors::text_dim())
                                                                .child(ev.clone())
                                                        })),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(colors::text_secondary())
                                                    .child(msg.content),
                                            ),
                                    )
                            }),
                    )
                    .when(is_running, |el| {
                        el.child(
                            v_flex()
                                .w_full()
                                .p(px(12.0))
                                .gap(px(6.0))
                                .rounded(radius::CARD)
                                .bg(colors::bg_card())
                                .border_1()
                                .border_color(colors::border_card())
                                .child(
                                    h_flex()
                                        .gap(px(8.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors::signal_amber())
                                                .child(format!(
                                                    "{spinner} {} running ({elapsed_secs}s)",
                                                    provider_label(&self.selected_provider)
                                                )),
                                        ),
                                )
                                .when(!self.live_stream_lines.is_empty(), |card| {
                                    card.child(
                                        v_flex()
                                            .p(px(8.0))
                                            .gap(px(2.0))
                                            .rounded(radius::CONTROL)
                                            .bg(colors::bg_base())
                                            .children(self.live_stream_lines.iter().rev().take(8).rev().map(|l| {
                                                div()
                                                    .text_size(px(11.0))
                                                    .font_family("Menlo")
                                                    .text_color(colors::text_muted())
                                                    .child(l.clone())
                                            })),
                                    )
                                }),
                        )
                    }),
            )
            // Composer Card
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(8.0))
                    .rounded(radius::CARD)
                    .bg(colors::bg_card())
                    .border_1()
                    .border_color(colors::border_card())
                    .child(Textarea::new(&self.composer).h(px(72.0)))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(
                                        div()
                                            .id("chat-provider-pill")
                                            .cursor_pointer()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(colors::bg_base())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_xs()
                                            .text_color(colors::text_primary())
                                            .hover(|s| s.bg(colors::bg_hover()))
                                            .child(format!("Model: {}", provider_label(&self.selected_provider)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_provider(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("chat-mode-pill")
                                            .cursor_pointer()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(colors::bg_base())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_xs()
                                            .text_color(colors::text_secondary())
                                            .hover(|s| s.bg(colors::bg_hover()))
                                            .child(format!("Mode: {}", self.selected_mode))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_mode(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .id("chat-send-btn")
                                    .cursor_pointer()
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(radius::CONTROL)
                                    .bg(if is_running {
                                        colors::bg_elevated()
                                    } else {
                                        colors::text_primary()
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_running {
                                        colors::text_muted()
                                    } else {
                                        colors::bg_frame()
                                    })
                                    .child(if is_running { "Running..." } else { "Send" })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_prompt(window, cx);
                                    })),
                            ),
                    ),
            )
    }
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
