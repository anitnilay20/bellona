//! Carries out agent commands against browser windows and tabs.
//!
//! Commands that act on a page run `engine/scripts/agent.js` in an isolated script
//! world, then wait briefly to see whether they started a page load, and if so for it
//! to finish, so the agent's next step sees the new page.

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use base64::Engine as _;
use browser_core::{
    agent::{Command, ToolOutput, tools::ScrollDirection},
    omnibox,
};
use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::json;

use super::{browser::BrowserWindow, tab::SETTINGS_URL};
use crate::{
    agent::{self, ACTIVITY_GLOW, Agent, AgentUse, Job},
    engine::{
        TabId,
        agent::{AGENT_JS, World, evaluate_body, looks_like_expression, snapshot},
    },
    state::AppState,
};

type Reply = mpsc::Sender<ToolOutput>;

/// Longest wait for a page load an action started.
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// How long after an action a page load may still start and count as caused by it.
const NAV_GRACE: Duration = Duration::from_millis(600);
const POLL: Duration = Duration::from_millis(50);
const SCREENSHOT_WIDTH: f64 = 1280.;
const MAX_RESULT_CHARS: usize = 50_000;

#[derive(Clone)]
struct Target {
    window: AnyWindowHandle,
    browser: Entity<BrowserWindow>,
    tab: TabId,
}

enum Settled {
    /// A page load started and finished.
    Loaded,
    /// No page load started.
    Unchanged,
    StillLoading,
}

pub fn run(job: Job, cx: &mut App) {
    let Job { command, reply } = job;
    match command {
        Command::ListTabs => answer(&reply, list_tabs(cx)),
        Command::NewTab {
            url,
            background,
            reason,
            by,
        } => new_tab(url, background, AgentUse { by, why: reason }, reply, cx),
        command => {
            let target = match resolve(command.tab(), cx) {
                Ok(target) => target,
                Err(message) => return answer(&reply, ToolOutput::error(message)),
            };
            let (by, why) = match &command {
                Command::Navigate { by, reason, .. } => (by.clone(), reason.clone()),
                _ => (None, None),
            };
            agent::note_use(target.tab, by, why, cx);
            show_activity(&target, cx);
            on_tab(command, target, reply, cx);
        }
    }
}

fn answer(reply: &Reply, output: ToolOutput) {
    let _ = reply.send(output);
}

// ------------------------------------------------------------------ targets

fn find_tab(tab: TabId, cx: &App) -> Option<(AnyWindowHandle, Entity<BrowserWindow>)> {
    Agent::windows(cx)
        .into_iter()
        .find(|(_, b)| b.read(cx).tab_ix(tab).is_some())
}

fn resolve(tab: Option<u64>, cx: &App) -> Result<Target, String> {
    match tab {
        Some(id) => {
            let tab = id as TabId;
            let (window, browser) = find_tab(tab, cx)
                .ok_or_else(|| format!("No tab {id}. Call list_tabs to see the open tabs."))?;
            Ok(Target {
                window,
                browser,
                tab,
            })
        }
        None => {
            let (window, browser) = Agent::windows(cx)
                .into_iter()
                .next()
                .ok_or("No browser window is open. Use new_tab to open one.")?;
            let tab = browser.read(cx).active_tab().id;
            Ok(Target {
                window,
                browser,
                tab,
            })
        }
    }
}

/// "Title — address", plus "(loading)" when it is.
fn page_line(tab: TabId, cx: &App) -> String {
    let Some((_, browser)) = find_tab(tab, cx) else {
        return "(the tab was closed)".into();
    };
    let browser = browser.read(cx);
    let Some(ix) = browser.tab_ix(tab) else {
        return String::new();
    };
    let t = &browser.tabs[ix];
    let title = if t.title.trim().is_empty() {
        "(untitled)"
    } else {
        t.title.trim()
    };
    format!(
        "{title} — {}{}",
        t.url,
        if t.loading { " (loading)" } else { "" }
    )
}

fn tab_loading(tab: TabId, cx: &App) -> Option<bool> {
    let (_, browser) = find_tab(tab, cx)?;
    let browser = browser.read(cx);
    browser.tab_ix(tab).map(|ix| browser.tabs[ix].loading)
}

/// The page glows while an agent uses it.
fn show_activity(target: &Target, cx: &mut App) {
    agent::mark_activity(target.tab, cx);
    target.browser.update(cx, |_, cx| cx.notify());
    let browser = target.browser.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(ACTIVITY_GLOW + Duration::from_millis(50))
            .await;
        let _ = browser.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// Waits for a page load that started at or after `since` to finish. With no load
/// started within `grace`, returns [`Settled::Unchanged`].
async fn settle(tab: TabId, since: Instant, grace: Duration, cx: &mut AsyncApp) -> Settled {
    loop {
        let state = cx.update(|cx| {
            let started = agent::last_load_start(tab, cx).is_some_and(|at| at >= since);
            (started, tab_loading(tab, cx))
        });
        let (started, Some(loading)) = state else {
            return Settled::Unchanged;
        };
        let now = Instant::now();
        if started || (loading && grace.is_zero()) {
            if !loading {
                return Settled::Loaded;
            }
            if now >= since + LOAD_TIMEOUT {
                return Settled::StillLoading;
            }
        } else if now >= since + grace {
            return Settled::Unchanged;
        }
        cx.background_executor().timer(POLL).await;
    }
}

fn settled_note(settled: &Settled, tab: TabId, cx: &App) -> String {
    match settled {
        Settled::Loaded => format!("\nA new page loaded: {}", page_line(tab, cx)),
        Settled::StillLoading => format!(
            "\nA page is still loading after {} s: {}",
            LOAD_TIMEOUT.as_secs(),
            page_line(tab, cx)
        ),
        Settled::Unchanged => String::new(),
    }
}

/// Runs an agent.js operation in the tab's page.
fn page_op(
    target: &Target,
    op: &str,
    args: serde_json::Value,
    cx: &App,
) -> oneshot::Receiver<Result<String, String>> {
    run_script(
        target,
        AGENT_JS,
        &[("op", op), ("argsJson", &args.to_string())],
        World::Agent,
        cx,
    )
}

fn run_script(
    target: &Target,
    body: &str,
    args: &[(&str, &str)],
    world: World,
    cx: &App,
) -> oneshot::Receiver<Result<String, String>> {
    let (tx, rx) = oneshot::channel();
    let browser = target.browser.read(cx);
    let webview = browser
        .tab_ix(target.tab)
        .and_then(|ix| browser.tabs[ix].webview().cloned());
    match webview {
        Some(webview) => {
            crate::engine::agent::call(webview.read(cx).raw(), body, args, world, move |result| {
                let _ = tx.send(result);
            })
        }
        None => {
            let _ = tx.send(Err(
                "This tab shows the browser's settings, not a web page.".into(),
            ));
        }
    }
    rx
}

fn clip(mut text: String) -> String {
    if text.len() > MAX_RESULT_CHARS {
        let mut end = MAX_RESULT_CHARS;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n… (cut)");
    }
    text
}

fn resolve_url(input: &str, cx: &App) -> Result<String, String> {
    let engine = AppState::settings(cx).search_engine;
    let url = omnibox::resolve(input, engine)
        .ok_or_else(|| format!("Not an address or search: {input}"))?;
    if url == SETTINGS_URL || url.starts_with("gpui:") {
        return Err("The browser's own pages (like settings) are off limits to agents.".into());
    }
    Ok(url)
}

// ------------------------------------------------------------------ commands

fn list_tabs(cx: &App) -> ToolOutput {
    let windows = Agent::windows(cx);
    if windows.is_empty() {
        return ToolOutput::text("No browser windows are open. new_tab opens one.");
    }
    let mut out = String::new();
    for (n, (_, browser)) in windows.iter().enumerate() {
        let browser = browser.read(cx);
        let kind = if browser.mode() == super::browser::BrowserMode::Panel {
            "Browser panel"
        } else {
            "Window"
        };
        out.push_str(&format!(
            "{kind} {}{}:\n",
            n + 1,
            if n == 0 { " (front)" } else { "" }
        ));
        for (ix, tab) in browser.tabs.iter().enumerate() {
            let marker = if ix == browser.active { "*" } else { " " };
            let title = if tab.is_settings() {
                "Settings".to_string()
            } else {
                tab.label().to_string()
            };
            out.push_str(&format!(
                "{marker} tab_id {}: {title} — {}{}\n",
                tab.id,
                tab.url,
                if tab.loading { " (loading)" } else { "" }
            ));
        }
    }
    out.push_str(
        "\n* marks each window's active tab. Commands without tab_id use the front window's.",
    );
    ToolOutput::text(out)
}

fn new_tab(url: Option<String>, background: bool, used: AgentUse, reply: Reply, cx: &mut App) {
    let url = match url {
        Some(input) => match resolve_url(&input, cx) {
            Ok(url) => url,
            Err(message) => return answer(&reply, ToolOutput::error(message)),
        },
        None => AppState::settings(cx).homepage_url(),
    };
    let since = Instant::now();
    let windows = Agent::windows(cx);
    let mut place = "";
    let before: Vec<TabId> = windows
        .iter()
        .flat_map(|(_, b)| b.read(cx).tabs.iter().map(|t| t.id).collect::<Vec<_>>())
        .collect();
    if let Some((window, browser)) = windows.first().cloned() {
        let _ = window.update(cx, |_, window, cx| {
            browser.update(cx, |b, cx| {
                b.open_url_in_new_tab(url.clone(), !background, window, cx)
            });
        });
    } else if agent::open_in_host_panel(url.clone(), cx) {
        place = "in the browser panel";
    } else {
        // No browser, and no panel in the host to show it in: a window of its own.
        crate::open_window(vec![url.clone()], 0, cx);
        place = "in a new window";
    }
    cx.spawn(async move |cx| {
        // A new window appears asynchronously; find the tab that wasn't there before.
        let mut tab = None;
        for _ in 0..100 {
            tab = cx.update(|cx| {
                Agent::windows(cx)
                    .iter()
                    .flat_map(|(_, b)| b.read(cx).tabs.iter().map(|t| t.id).collect::<Vec<_>>())
                    .find(|id| !before.contains(id))
            });

            if tab.is_some() {
                break;
            }
            cx.background_executor().timer(POLL).await;
        }
        let Some(tab) = tab else {
            return answer(&reply, ToolOutput::error("The new tab did not open"));
        };
        cx.update(|cx| {
            agent::note_use(tab, used.by, used.why, cx);
            if let Ok(target) = resolve(Some(tab as u64), cx) {
                show_activity(&target, cx);
                // Brought into view where the host hides its panel.
                if !background {
                    target
                        .browser
                        .update(cx, |_, cx| cx.emit(super::BrowserEvent::AgentOpened));
                }
            }
        });
        let settled = settle(tab, since, Duration::ZERO, cx).await;
        let text = cx.update(|cx| {
            let place = if place.is_empty() && background {
                "in the background"
            } else {
                place
            };
            let mut text = format!("Opened tab_id {tab} {place}: {}", page_line(tab, cx));
            if matches!(settled, Settled::StillLoading) {
                text.push_str(&format!(
                    "\nStill loading after {} s.",
                    LOAD_TIMEOUT.as_secs()
                ));
            }
            text
        });
        answer(&reply, ToolOutput::text(text));
    })
    .detach();
}

fn on_tab(command: Command, target: Target, reply: Reply, cx: &mut App) {
    let tab = target.tab;
    match command {
        Command::ListTabs | Command::NewTab { .. } => unreachable!("handled in run"),
        Command::CloseTab { .. } => {
            let line = page_line(tab, cx);
            let browser = target.browser.clone();
            let _ = target.window.update(cx, |_, window, cx| {
                browser.update(cx, |b, cx| {
                    if let Some(ix) = b.tab_ix(tab) {
                        b.close_tab_at(ix, window, cx);
                    }
                })
            });
            answer(
                &reply,
                ToolOutput::text(format!("Closed tab_id {tab}: {line}")),
            );
        }
        Command::SelectTab { .. } => {
            let browser = target.browser.clone();
            let _ = target.window.update(cx, |_, window, cx| {
                browser.update(cx, |b, cx| {
                    if let Some(ix) = b.tab_ix(tab) {
                        b.activate(ix, window, cx);
                    }
                })
            });
            answer(
                &reply,
                ToolOutput::text(format!("Switched to tab_id {tab}: {}", page_line(tab, cx))),
            );
        }
        Command::Navigate { url, .. } => navigate(target, url, reply, cx),
        Command::ReadPage { max_chars, .. } => {
            let rx = page_op(&target, "read_page", json!({ "max_chars": max_chars }), cx);
            reply_with_script(rx, reply, cx);
        }
        Command::GetText { max_chars, .. } => {
            let rx = page_op(&target, "get_text", json!({ "max_chars": max_chars }), cx);
            reply_with_script(rx, reply, cx);
        }
        Command::Click { element, .. } => {
            let rx = page_op(&target, "click", json!({ "ref": element }), cx);
            act_and_settle(tab, rx, reply, cx);
        }
        Command::Type {
            element,
            text,
            submit,
            clear,
            ..
        } => {
            let rx = page_op(
                &target,
                "type",
                json!({ "ref": element, "text": text, "submit": submit, "clear": clear }),
                cx,
            );
            if submit {
                act_and_settle(tab, rx, reply, cx);
            } else {
                reply_with_script(rx, reply, cx);
            }
        }
        Command::PressKey { key, element, .. } => {
            let enter = matches!(key.as_str(), "Enter" | "Return");
            let rx = page_op(
                &target,
                "press_key",
                json!({ "key": key, "ref": element }),
                cx,
            );
            if enter {
                act_and_settle(tab, rx, reply, cx);
            } else {
                reply_with_script(rx, reply, cx);
            }
        }
        Command::Scroll {
            direction,
            amount,
            element,
            ..
        } => {
            let rx = page_op(
                &target,
                "scroll",
                json!({ "direction": ScrollDirection::as_str(direction), "amount": amount, "ref": element }),
                cx,
            );
            reply_with_script(rx, reply, cx);
        }
        Command::WaitFor {
            text, timeout_ms, ..
        } => wait_for(target, text, timeout_ms, reply, cx),
        Command::Screenshot { .. } => screenshot(target, reply, cx),
        Command::Evaluate { script, .. } => evaluate(target, script, reply, cx),
    }
}

fn reply_with_script(rx: oneshot::Receiver<Result<String, String>>, reply: Reply, cx: &mut App) {
    cx.spawn(async move |_| {
        let output = match rx.await {
            Ok(Ok(text)) => ToolOutput::text(clip(text)),
            Ok(Err(message)) => ToolOutput::error(message),
            Err(_) => ToolOutput::error("The tab closed before answering"),
        };
        answer(&reply, output);
    })
    .detach();
}

/// Runs an action, then reports any page load it caused.
fn act_and_settle(
    tab: TabId,
    rx: oneshot::Receiver<Result<String, String>>,
    reply: Reply,
    cx: &mut App,
) {
    let since = Instant::now();
    cx.spawn(async move |cx| {
        let result = rx.await;
        let text = match result {
            Ok(Ok(text)) => text,
            Ok(Err(message)) => {
                // A script cut off by the page it started unloading still did its job.
                if !message.contains("unloaded") && !message.contains("navigat") {
                    return answer(&reply, ToolOutput::error(message));
                }
                "Done".to_string()
            }
            Err(_) => return answer(&reply, ToolOutput::error("The tab closed before answering")),
        };
        let settled = settle(tab, since, NAV_GRACE, cx).await;
        let note = cx.update(|cx| settled_note(&settled, tab, cx));
        answer(&reply, ToolOutput::text(format!("{text}{note}")));
    })
    .detach();
}

fn navigate(target: Target, input: String, reply: Reply, cx: &mut App) {
    let tab = target.tab;
    let since = Instant::now();
    let browser = target.browser.clone();
    let history = matches!(
        input.trim().to_ascii_lowercase().as_str(),
        "back" | "forward" | "reload"
    );
    if history {
        let ix = browser.read(cx).tab_ix(tab);
        let webview = ix.and_then(|ix| browser.read(cx).tabs[ix].webview().cloned());
        let Some(webview) = webview else {
            return answer(
                &reply,
                ToolOutput::error("This tab shows the browser's settings, not a web page."),
            );
        };
        webview.update(cx, |w, _| {
            let _ = match input.trim().to_ascii_lowercase().as_str() {
                "back" => w.back(),
                "forward" => w.forward(),
                _ => w.raw().reload().map_err(Into::into),
            };
        });
    } else {
        let url = match resolve_url(&input, cx) {
            Ok(url) => url,
            Err(message) => return answer(&reply, ToolOutput::error(message)),
        };
        let mut started = false;
        let _ = target.window.update(cx, |_, window, cx| {
            browser.update(cx, |b, cx| {
                if let Some(ix) = b.tab_ix(tab) {
                    started = b.load_in_tab(ix, url, window, cx);
                }
            })
        });
        if !started {
            return answer(
                &reply,
                ToolOutput::error(
                    "This tab shows the browser's settings. Use new_tab to open a page.",
                ),
            );
        }
    }
    cx.spawn(async move |cx| {
        let grace = if history { NAV_GRACE } else { Duration::ZERO };
        let settled = settle(tab, since, grace, cx).await;
        let text = cx.update(|cx| match settled {
            Settled::Loaded => format!("Loaded {}", page_line(tab, cx)),
            Settled::StillLoading => {
                format!(
                    "Still loading after {} s: {}",
                    LOAD_TIMEOUT.as_secs(),
                    page_line(tab, cx)
                )
            }
            Settled::Unchanged => format!("Now at {}", page_line(tab, cx)),
        });
        answer(&reply, ToolOutput::text(text));
    })
    .detach();
}

fn wait_for(target: Target, text: Option<String>, timeout_ms: u64, reply: Reply, cx: &mut App) {
    let tab = target.tab;
    let since = Instant::now();
    let deadline = since + Duration::from_millis(timeout_ms);
    cx.spawn(async move |cx| {
        let Some(text) = text else {
            let settled = settle(tab, since, Duration::ZERO, cx).await;
            let line = cx.update(|cx| page_line(tab, cx));
            let output = match settled {
                Settled::StillLoading => ToolOutput::error(format!("Still loading: {line}")),
                _ => ToolOutput::text(format!("Loaded: {line}")),
            };
            return answer(&reply, output);
        };
        // Poll in short slices so a page load in between doesn't end the wait.
        loop {
            let slice = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(1));
            let rx = cx.update(|cx| {
                page_op(
                    &target,
                    "wait_for",
                    json!({ "text": text, "timeout_ms": slice.as_millis() as u64 }),
                    cx,
                )
            });
            if let Ok(Ok(found)) = rx.await {
                return answer(&reply, ToolOutput::text(found));
            }
            if Instant::now() >= deadline {
                return answer(
                    &reply,
                    ToolOutput::error(format!("\"{text}\" did not appear within {timeout_ms} ms")),
                );
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
    })
    .detach();
}

fn screenshot(target: Target, reply: Reply, cx: &mut App) {
    let browser = target.browser.read(cx);
    let webview = browser
        .tab_ix(target.tab)
        .and_then(|ix| browser.tabs[ix].webview().cloned());
    let Some(webview) = webview else {
        return answer(
            &reply,
            ToolOutput::error("This tab shows the browser's settings, not a web page."),
        );
    };
    let line = page_line(target.tab, cx);
    snapshot(webview.read(cx).raw(), SCREENSHOT_WIDTH, move |result| {
        let output = match result {
            Ok(shot) => ToolOutput::image(
                base64::engine::general_purpose::STANDARD.encode(&shot.jpeg),
                "image/jpeg",
                format!("{}×{} screenshot of {line}", shot.width, shot.height),
            ),
            Err(message) => ToolOutput::error(format!("Could not capture the tab: {message}")),
        };
        answer(&reply, output);
    });
}

fn evaluate(target: Target, script: String, reply: Reply, cx: &mut App) {
    let tab = target.tab;
    let since = Instant::now();
    cx.spawn(async move |cx| {
        let mut forms = vec![false];
        if looks_like_expression(&script) {
            forms.insert(0, true);
        }
        let mut result = Err(String::new());
        for (n, as_expression) in forms.iter().enumerate() {
            let body = evaluate_body(&script, *as_expression);
            let rx = cx.update(|cx| run_script(&target, &body, &[], World::Page, cx));
            result = rx
                .await
                .unwrap_or_else(|_| Err("The tab closed before answering".into()));
            // Not an expression after all: run it as statements.
            let retry =
                n + 1 < forms.len() && matches!(&result, Err(m) if m.contains("SyntaxError"));
            if !retry {
                break;
            }
        }
        let output = match result {
            Ok(value) => {
                let settled = settle(tab, since, Duration::from_millis(300), cx).await;
                let note = cx.update(|cx| settled_note(&settled, tab, cx));
                ToolOutput::text(clip(format!("{value}{note}")))
            }
            Err(message) => ToolOutput::error(message),
        };
        answer(&reply, output);
    })
    .detach();
}
