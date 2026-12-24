//! Settings ▸ Import: brings bookmarks, history and cookies over from Safari.
//!
//! Parsing runs on a background thread; merging into the library and writing cookies
//! happen back on the main thread. Results are reported as notifications.

use bellona_components::DesignButton as _;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use browser_core::import::{ImportData, ImportError, ImportSelection, safari};
use gpui_kit::component::{
    Disableable as _, IconName, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    setting::{SettingGroup, SettingItem, SettingPage},
    v_flex,
};
use gpui_kit::*;

use super::settings_page::muted;
use crate::{engine::cookies, state::AppState};

const FULL_DISK_ACCESS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

/// One import at a time, across all windows.
static IMPORTING: AtomicBool = AtomicBool::new(false);

enum Source {
    Installed(ImportSelection),
    Export(PathBuf),
}

pub fn import_page() -> SettingPage {
    SettingPage::new("Import")
        .icon(IconName::ArrowDown)
        .group(
            SettingGroup::new()
                .title("From Safari")
                .description("Reads Safari's own files. Existing bookmarks and history are kept; duplicates are skipped.")
                .item(SettingItem::render(|_, _, cx| {
                    let busy = IMPORTING.load(Ordering::Relaxed);
                    let button = |id: &'static str, label: &'static str, selection: ImportSelection| {
                        Button::new(id).sm()
                            .label(label)
                            .disabled(busy)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| start(Source::Installed(selection), window, cx))
                    };
                    v_flex()
                        .w_full()
                        .gap_3()
                        .child(access_status(cx))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new("import-all").sm().strong()
                                        .primary()
                                        .label(if busy { "Importing…" } else { "Import everything" })
                                        .loading(busy)
                                        .disabled(busy)
                                        .cursor_pointer()
                                        .on_click(|_, window, cx| start(Source::Installed(ImportSelection::ALL), window, cx)),
                                )
                                .child(button("import-bookmarks", "Bookmarks", ImportSelection { bookmarks: true, history: false, cookies: false }))
                                .child(button("import-history", "History", ImportSelection { bookmarks: false, history: true, cookies: false }))
                                .child(button("import-cookies", "Cookies", ImportSelection { bookmarks: false, history: false, cookies: true })),
                        )
                        .child(muted(
                            "Imported cookies keep you signed in to the sites you use in Safari. They are \
                             stored in this browser's WebKit cookie store, shared by all tabs.",
                            cx,
                        ))
                })),
        )
        .group(
            SettingGroup::new()
                .title("From a Safari export")
                .description("No special access needed. Bookmarks and history only: Safari doesn't export cookies.")
                .item(SettingItem::render(|_, _, cx| {
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(muted(
                            "In Safari choose File ▸ Export Browsing Data to File…, then pick the zip here. \
                             A Bookmarks.html from any browser works too.",
                            cx,
                        ))
                        .child(
                            h_flex().child(
                                Button::new("import-export-file").sm()
                                    .icon(IconName::FolderOpen)
                                    .label("Choose export file…")
                                    .disabled(IMPORTING.load(Ordering::Relaxed))
                                    .cursor_pointer()
                                    .on_click(|_, window, cx| choose_export_file(window, cx)),
                            ),
                        )
                })),
        )
}

fn access_status(cx: &App) -> impl IntoElement {
    if safari::has_full_disk_access() {
        return h_flex()
            .child(muted("✓ This app can read Safari's data.", cx))
            .into_any_element();
    }
    v_flex()
        .gap_2()
        .child(muted(
            "macOS protects Safari's data. Allow Full Disk Access for the app that launched this \
             browser (for example Terminal when run with cargo run), then quit and reopen the browser.",
            cx,
        ))
        .child(
            h_flex().child(
                Button::new("open-fda").sm()
                    .icon(IconName::Settings)
                    .label("Open Full Disk Access settings")
                    .cursor_pointer()
                    .on_click(|_, _, cx| cx.open_url(FULL_DISK_ACCESS_URL)),
            ),
        )
        .into_any_element()
}

fn choose_export_file(window: &mut Window, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: true,
        multiple: false,
        prompt: Some("Import".into()),
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = cx.update(|window, cx| start(Source::Export(path), window, cx));
        })
        .detach();
}

fn start(source: Source, window: &mut Window, cx: &mut App) {
    if IMPORTING.swap(true, Ordering::Relaxed) {
        return;
    }
    window.refresh();
    let read = cx.background_spawn(async move {
        match source {
            Source::Installed(selection) => Ok(safari::read_installed(selection)),
            Source::Export(path) => safari::read_export(&path),
        }
    });
    window
        .spawn(cx, async move |cx| {
            let data = read.await;
            let report = match data {
                Err(err) => Report::failed(err),
                Ok(data) => {
                    let mut report = Report::default();
                    let cookie_task = cx
                        .update(|_, cx| apply(data, &mut report, cx))
                        .ok()
                        .flatten();
                    if let Some(task) = cookie_task {
                        match task.await {
                            Ok(Ok(n)) => report.done.push(format!("{n} cookies")),
                            Ok(Err(err)) => report.errors.push(format!("cookies: {err}")),
                            Err(_) => report.errors.push("cookies: import was cancelled".into()),
                        }
                    }
                    report
                }
            };
            IMPORTING.store(false, Ordering::Relaxed);
            let _ = cx.update(|window, cx| {
                report.notify(window, cx);
                window.refresh();
            });
        })
        .detach();
}

/// Merges bookmarks and history now and starts writing cookies, returning the pending
/// cookie write if there is one.
fn apply(
    data: ImportData,
    report: &mut Report,
    cx: &mut App,
) -> Option<futures::channel::oneshot::Receiver<Result<usize, String>>> {
    report.needs_full_disk_access = data.needs_full_disk_access();
    let library = &mut cx.global_mut::<AppState>().library;
    match data.bookmarks {
        Some(Ok(entries)) => {
            let found = entries.len();
            let added = library.import_bookmarks(entries);
            report.done.push(counted(added, found, "bookmarks"));
        }
        Some(Err(err)) => report.error("bookmarks", err),
        None => {}
    }
    match data.history {
        Some(Ok(entries)) => {
            let found = entries.len();
            let added = library.import_history(entries);
            report.done.push(counted(added, found, "history items"));
        }
        Some(Err(err)) => report.error("history", err),
        None => {}
    }
    match data.cookies {
        Some(Ok(list)) => Some(cookies::import(list)),
        Some(Err(err)) => {
            report.error("cookies", err);
            None
        }
        None => None,
    }
}

fn counted(added: usize, found: usize, what: &str) -> String {
    if added == found {
        format!("{added} {what}")
    } else {
        format!("{added} new {what} ({} already here)", found - added)
    }
}

#[derive(Default)]
struct Report {
    done: Vec<String>,
    errors: Vec<String>,
    needs_full_disk_access: bool,
}

impl Report {
    fn failed(err: ImportError) -> Self {
        let mut report = Self {
            needs_full_disk_access: err.needs_full_disk_access(),
            ..Default::default()
        };
        if !report.needs_full_disk_access {
            report.errors.push(err.to_string());
        }
        report
    }

    fn error(&mut self, what: &str, err: ImportError) {
        if !err.needs_full_disk_access() {
            self.errors.push(format!("{what}: {err}"));
        }
    }

    fn notify(self, window: &mut Window, cx: &mut App) {
        if !self.done.is_empty() {
            window.push_notification(
                Notification::success(format!("Imported {}.", self.done.join(", "))),
                cx,
            );
        }
        if self.needs_full_disk_access {
            window.push_notification(
                Notification::warning(
                    "macOS blocked access to Safari's data. Allow Full Disk Access in Settings ▸ Import, \
                     then reopen the browser.",
                ),
                cx,
            );
        }
        for error in self.errors {
            window.push_notification(Notification::error(error), cx);
        }
    }
}
