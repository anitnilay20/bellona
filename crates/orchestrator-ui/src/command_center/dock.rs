//! Talking to the orchestrator: the dock (`+` attach · input · status pill · send), the
//! same row as a ⌘K bar, or at the foot of the side panel (§5, input placement).

use chat_core::markdown_edit;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Textarea,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive,
    model::{Snapshot, SourceKind},
    runtime::DispatchRequest,
};

use super::CommandCenter;
use crate::actions::{
    COMPOSER_CONTEXT, FormatBold, FormatCode, FormatItalic, FormatLink, FormatStrike,
};
use crate::components::{pill, tip};
use orchestrator_core::derive::Token;

impl CommandCenter {
    /// Sends the input's text to the orchestrator as a new quest.
    pub(super) fn send_dispatch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.dock.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let request = DispatchRequest {
            text,
            attachments: self
                .dock_files
                .iter()
                .map(|p| format!("Attached file: {}", p.display()))
                .chain(
                    self.dock_images
                        .iter()
                        .map(|i| format!("Attached image ({}): {}", i.name, i.path.display())),
                )
                .collect(),
            source_kind: SourceKind::Text,
            // What the pickers say, for the orchestrator and the worker.
            picks: self.picks.clone(),
        };
        let ids = |cx: &Context<Self>| -> Vec<String> {
            Self::store(cx)
                .map(|s| s.read().coordinators.iter().map(|c| c.id.clone()).collect())
                .unwrap_or_default()
        };
        let before = ids(cx);
        // A question gets an answer in the conversation; it starts no work.
        if orchestrator_core::talk::is_question(&request.text) {
            if self.run(cx, |rt| rt.ask(request)) {
                self.dock
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.dock_files.clear();
                self.dock_images.clear();
                self.cmdk_open = false;
                self.talk_open = true;
                self.talk_scroll.scroll_to_bottom();
            }
            return;
        }
        if self.run(cx, |rt| rt.dispatch(request)) {
            self.dock
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.dock_files.clear();
            self.dock_images.clear();
            self.cmdk_open = false;
            // A new coordinator: the one asked for, or one for a folder nobody owned.
            let created: Vec<String> = ids(cx)
                .into_iter()
                .filter(|id| !before.contains(id))
                .collect();
            let toast = match created.first() {
                Some(id) => {
                    self.map.selected = Some(id.clone());
                    format!("Created coordinator {id}")
                }
                None => "Sent to the orchestrator".to_string(),
            };
            self.show_toast(toast, cx);
        }
    }

    /// Styles the markdown in the input as it's typed.
    pub(super) fn highlight_dock(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        let text = self.dock.read(cx).value().to_string();
        let decorations = super::markdown_input::decorations(&text, theme);
        self.dock
            .update(cx, |d, cx| d.set_decorations(decorations, cx));
    }

    /// Asks for files to send with the next task; the agent gets their paths.
    fn attach_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    for p in paths {
                        if !this.dock_files.contains(&p) {
                            this.dock_files.push(p);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The files attached to the next task, each with an ✕.
    fn attached_files(&self, id: &'static str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(self.dock_images.iter().enumerate().map(|(i, a)| {
                h_flex()
                    .id(SharedString::from(format!("{id}-image-{i}")))
                    .gap_1()
                    .items_center()
                    .p_1()
                    .pr_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .tooltip(tip(a.path.display().to_string()))
                    .child(img(a.image.clone()).size_8().rounded_sm())
                    .child(div().max_w(px(140.)).truncate().child(a.name.clone()))
                    .child(
                        Button::new(SharedString::from(format!("{id}-image-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.dock_images.len() {
                                    this.dock_images.remove(i);
                                    cx.notify();
                                }
                            })),
                    )
            }))
            .children(self.dock_files.iter().enumerate().map(|(i, path)| {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                h_flex()
                    .id(SharedString::from(format!("{id}-file-{i}")))
                    .gap_1()
                    .items_center()
                    .pl_2()
                    .pr_0p5()
                    .rounded(px(6.))
                    .bg(theme.secondary)
                    .text_xs()
                    .tooltip(tip(path.display().to_string()))
                    .child(name)
                    .child(
                        Button::new(SharedString::from(format!("{id}-file-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.dock_files.len() {
                                    this.dock_files.remove(i);
                                    cx.notify();
                                }
                            })),
                    )
            }))
    }

    /// The orchestrator's message box, like the chat's: images and files above, the
    /// markdown text, then `+` · status · send in one row. `id` keeps the dock, the ⌘K
    /// bar and the side panel apart.
    pub(super) fn input_row(
        &self,
        id: &'static str,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let routing = derive::dispatcher_routing(s);
        let status = if routing > 0 {
            format!("routing {routing}")
        } else {
            "free".to_string()
        };
        let can_send = !self.dock.read(cx).value().trim().is_empty();
        let weak = cx.entity().downgrade();
        let toolbar = h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new(SharedString::from(format!("{id}-attach-button")))
                    .small()
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip("Attach files, folders or images (or paste and drop them)")
                    .on_click(cx.listener(|this, _, _, cx| this.attach_files(cx))),
            )
            .child(div().flex_1())
            .child(pill(status, Token::MutedForeground, theme))
            .child(
                Button::new(SharedString::from(format!("{id}-send")))
                    .small()
                    .primary()
                    .icon(IconName::ArrowUp)
                    .disabled(!can_send)
                    .tooltip("Send to the orchestrator (Enter)")
                    .on_click(cx.listener(|this, _, window, cx| this.send_dispatch(window, cx))),
            );
        let text = div()
            .key_context(COMPOSER_CONTEXT)
            .px_1()
            .on_action(cx.listener(|this, _: &FormatBold, w, cx| this.format_dock("**", w, cx)))
            .on_action(cx.listener(|this, _: &FormatItalic, w, cx| this.format_dock("_", w, cx)))
            .on_action(cx.listener(|this, _: &FormatCode, w, cx| this.format_dock("`", w, cx)))
            .on_action(cx.listener(|this, _: &FormatStrike, w, cx| this.format_dock("~~", w, cx)))
            .on_action(cx.listener(|this, _: &FormatLink, window, cx| {
                let d = this.dock.read(cx);
                let edit = markdown_edit::link(d.value().as_ref(), d.selected_range());
                this.apply_dock_edit(edit, window, cx);
            }))
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<DockResize>, window, cx| {
                    this.drag_dock(e.bounds, e.event.position.y, window, cx)
                }),
            )
            .child(
                Textarea::new(&self.dock)
                    .appearance(false)
                    .aria_label("Ask the orchestrator")
                    .on_paste(move |item: &ClipboardItem, _, cx| {
                        let images: Vec<Image> = item
                            .entries()
                            .iter()
                            .filter_map(|e| match e {
                                ClipboardEntry::Image(image) => Some(image.clone()),
                                _ => None,
                            })
                            .collect();
                        if images.is_empty() {
                            return false;
                        }
                        let _ = weak.update(cx, |this, cx| {
                            for image in images {
                                this.attach_image(image, cx);
                            }
                        });
                        true
                    }),
            );
        // The dock grows upward from its top border: drag it, double-click to reset.
        let handle = (id == "dock").then(|| {
            div()
                .id(SharedString::from(format!("{id}-resize")))
                .absolute()
                .top(px(-4.))
                .left_0()
                .right_0()
                .h(px(8.))
                .flex()
                .justify_center()
                .cursor(CursorStyle::ResizeUpDown)
                .group("dock-resize")
                .tooltip(tip("Drag to resize · double-click to reset"))
                .on_drag(DockResize, |drag, _, _, cx| cx.new(|_| drag.clone()))
                .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                    if e.click_count() == 2 {
                        this.set_dock_rows(None, cx);
                    }
                }))
                .child(
                    div()
                        .mt(px(2.))
                        .w(px(36.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(theme.border)
                        .opacity(if self.dock_rows.is_some() { 0.6 } else { 0. })
                        .group_hover("dock-resize", |s| s.opacity(1.)),
                )
        });
        let attached = !self.dock_files.is_empty() || !self.dock_images.is_empty();
        if id == "dock" {
            // The dock's input row: `+` · the text · Send, inside the dock's own surface
            // (no box of its own). The orchestrator's state is the dock's dot.
            let send = Button::new("dock-send")
                .primary()
                .icon(IconName::ArrowUp)
                .with_size(px(30.))
                .disabled(!can_send)
                .tooltip("Send to the orchestrator (Enter)")
                .on_click(cx.listener(|this, _, window, cx| this.send_dispatch(window, cx)));
            return v_flex()
                .id("dock-composer")
                .relative()
                .w_full()
                .p(px(10.))
                .gap_1()
                .drag_over::<ExternalPaths>(|s, _, _, cx| s.bg(cx.theme().drag_border.opacity(0.1)))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.attach_paths(paths.paths().to_vec(), cx)
                }))
                .children(handle)
                .when(attached, |el| el.child(self.attached_files(id, theme, cx)))
                // As in the chat box: the text across, then + · mode · agent · effort ·
                // Send under it.
                .child(div().w_full().px_1().child(text))
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            Button::new("dock-attach-button")
                                .small()
                                .ghost()
                                .icon(IconName::Plus)
                                .tooltip("Attach files, folders or images (or paste and drop them)")
                                .on_click(cx.listener(|this, _, _, cx| this.attach_files(cx))),
                        )
                        .child(self.composer_pickers(cx))
                        .child(div().flex_1())
                        .child(send),
                );
        }
        v_flex()
            .id(SharedString::from(format!("{id}-composer")))
            .relative()
            .w_full()
            .p_2()
            .gap_1()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_sm()
            .drag_over::<ExternalPaths>(|s, _, _, cx| s.border_color(cx.theme().drag_border))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach_paths(paths.paths().to_vec(), cx)
            }))
            .children(handle)
            .when(attached, |el| el.child(self.attached_files(id, theme, cx)))
            .child(text)
            .child(toolbar)
    }

    /// The dock, floating over the bottom of the canvas: the orchestrator's last reply in
    /// one line (the conversation above it when open), then the input row, on one
    /// surface. `right` leaves room for the decision card.
    pub(super) fn dock_bar(
        &self,
        s: &Snapshot,
        right: Pixels,
        motion: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let conversation = self
            .dock_conversation(s, theme, cx)
            .map(|c| super::chrome::fade_in(c, "talk-fade", motion));
        // The reply fades in again with each new line.
        let reply = self.reply_line(s, theme, cx).map(|r| {
            let seen = self.talk_seen.get();
            super::chrome::fade_in(r, ("reply-fade", seen), motion)
        });
        div()
            .absolute()
            .left(px(super::FLOAT_INSET))
            .right(right)
            .bottom(px(super::FLOAT_INSET))
            .child(
                v_flex()
                    .id("orchestrator-dock")
                    .w_full()
                    .rounded(px(14.))
                    .bg(theme.sidebar)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .overflow_hidden()
                    .children(conversation)
                    .children(reply)
                    // Why the last message didn't go, until it's dismissed or you type.
                    .when_some(self.error.clone(), |el, err| {
                        el.child(
                            h_flex()
                                .px_3()
                                .py_1()
                                .gap_2()
                                .items_center()
                                .border_t_1()
                                .border_color(theme.border)
                                .text_xs()
                                .text_color(theme.danger)
                                .child(div().flex_1().min_w_0().child(err))
                                .child(
                                    Button::new("dock-error-close")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Close)
                                        .tooltip("Dismiss")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.error = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(self.input_row("dock", s, theme, cx)),
            )
            // Where it runs, under the input (as in the chat).
            .child(h_flex().pt(px(4.)).child(self.environment_picker(s, cx)))
    }

    /// The ⌘K bar: 560 px, top centre of the content area.
    pub(super) fn cmdk_bar(&self, s: &Snapshot, theme: &Theme, cx: &mut Context<Self>) -> Div {
        h_flex()
            .absolute()
            .top(px(12.))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                div()
                    .w(px(560.))
                    .rounded_xl()
                    .shadow_lg()
                    .child(self.talk_and_input("cmdk", s, theme, cx)),
            )
    }

    // ------------------------------------------------------------ markdown and size

    /// Replaces part of the input and restyles it.
    fn apply_dock_edit(
        &mut self,
        edit: markdown_edit::Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dock.update(cx, |d, cx| {
            d.set_selected_range(edit.range, cx);
            d.replace(edit.text, window, cx);
            d.set_selected_range(edit.select, cx);
        });
        let theme = cx.theme().clone();
        self.highlight_dock(&theme, cx);
        cx.notify();
    }

    fn format_dock(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.dock.read(cx);
        let edit = markdown_edit::toggle_wrap(d.value().as_ref(), d.selected_range(), mark);
        self.apply_dock_edit(edit, window, cx);
    }

    /// ⇧Enter, after the input added the line break: carries a list or quote on.
    pub(super) fn dock_new_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.dock.read(cx);
        if let Some(edit) = markdown_edit::continue_list(d.value().as_ref(), d.cursor()) {
            self.apply_dock_edit(edit, window, cx);
        }
    }

    /// The size the dock was dragged to, in rows (`None`: it grows with what's typed).
    fn set_dock_rows(&mut self, rows: Option<usize>, cx: &mut Context<Self>) {
        if self.dock_rows == rows {
            return;
        }
        self.dock_rows = rows;
        self.dock.update(cx, |d, cx| match rows {
            Some(rows) => d.set_auto_grow(rows, rows.max(super::markdown_input::ROWS), cx),
            None => d.set_auto_grow(1, super::markdown_input::ROWS, cx),
        });
        cx.notify();
    }

    /// Follows the handle while it's dragged; the text's bottom stays put.
    fn drag_dock(
        &mut self,
        area: Bounds<Pixels>,
        y: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // What sits between the handle and the last line besides the lines.
        const CHROME: Pixels = px(25.);
        const MIN_ROWS: f32 = 2.;
        let line = self.dock.read(cx).line_height().unwrap_or(px(20.));
        let most = ((window.viewport_size().height * 0.66) / line)
            .floor()
            .max(MIN_ROWS);
        let rows = ((area.bottom() - y - CHROME) / line)
            .round()
            .clamp(MIN_ROWS, most) as usize;
        self.set_dock_rows(Some(rows), cx);
    }

    // ------------------------------------------------------------------- images

    /// Where pasted images are kept: the host's folder, else a temporary one. Workers get
    /// their paths, so any agent that reads files can look at them.
    fn attachments_dir(&self) -> std::path::PathBuf {
        self.attachments_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("bellona-attachments"))
    }

    /// A pasted image: saved to a file and shown above the text.
    fn attach_image(&mut self, image: Image, cx: &mut Context<Self>) {
        let ext = match image.format {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Gif => "gif",
            ImageFormat::Webp => "webp",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Tiff => "tiff",
            _ => {
                self.show_toast(
                    "Only PNG, JPEG, GIF, WebP, BMP and TIFF images can be attached",
                    cx,
                );
                return;
            }
        };
        let dir = self.attachments_dir();
        let path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
        let saved =
            std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, image.bytes()));
        if let Err(e) = saved {
            self.show_toast(format!("Couldn't keep the pasted image: {e}"), cx);
            return;
        }
        let name = format!("Pasted image {}", self.dock_images.len() + 1);
        self.dock_images.push(DockImage {
            name,
            image: std::sync::Arc::new(image),
            path,
        });
        cx.notify();
    }

    /// Dropped files: images show as pictures, the rest as files.
    fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            let format = match path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("png") => Some(ImageFormat::Png),
                Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
                Some("gif") => Some(ImageFormat::Gif),
                Some("webp") => Some(ImageFormat::Webp),
                _ => None,
            };
            match format.and_then(|f| Some((f, std::fs::read(&path).ok()?))) {
                Some((format, bytes)) if !self.dock_images.iter().any(|i| i.path == path) => {
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into(),
                    );
                    self.dock_images.push(DockImage {
                        name,
                        image: std::sync::Arc::new(Image::from_bytes(format, bytes)),
                        path,
                    });
                }
                Some(_) => {}
                None if !self.dock_files.contains(&path) => self.dock_files.push(path),
                None => {}
            }
        }
        cx.notify();
    }
}

/// An image attached to the next task.
pub(super) struct DockImage {
    pub name: String,
    pub image: std::sync::Arc<Image>,
    /// Where it's saved; the agent gets this path.
    pub path: std::path::PathBuf,
}

/// Dragged by the handle on the dock's top border.
#[derive(Clone)]
pub(super) struct DockResize;

impl Render for DockResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}
