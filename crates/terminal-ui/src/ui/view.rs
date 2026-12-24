//! One terminal: a shell session drawn by [`TerminalElement`], with keyboard and text
//! input, mouse selection and reporting, smooth scrollback, find and the clipboard.

use bellona_components::DesignButton as _;
use std::{
    collections::VecDeque,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

use alacritty_terminal::{
    grid::{Dimensions as _, Scroll},
    index::{Column, Direction, Line, Point as GridPoint, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, search::Match},
};
use futures::{StreamExt as _, channel::oneshot};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::*;

use super::{
    element::TerminalElement,
    island::{IslandColors, RADIUS_CONTROL, squircle},
    theme,
};
use crate::{
    TerminalSettings,
    actions::*,
    terminal_core::{
        Palette, RunError, RunResult, Session, SessionEvent, SessionOptions,
        input::{self, Mods, MouseButton as ReportButton},
        search::Search,
    },
};

/// Space between the island's edge and the text.
pub const PADDING: f32 = 10.;

/// What a terminal tells its host (subscribe with `cx.subscribe`).
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    /// The title changed (the program set it, or another program came to the front).
    TitleChanged,
    Bell,
    /// A command started at the prompt (zsh, or [`TerminalView::run`]).
    CommandStarted,
    /// A command ended, with its exit code when the shell reported it.
    CommandFinished(Option<i32>),
    /// An agent started or stopped waiting for the user to allow something here.
    ApprovalChanged,
    /// The shell exited.
    Exited,
}

/// Where the grid was last drawn, for turning mouse positions into cells.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GridLayout {
    pub bounds: Bounds<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

/// The user's answer to an agent asking to act in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allow this and everything else the agent asks in this terminal.
    AllowAlways,
    Deny,
}

/// Something an agent asked to do here, waiting for the user.
struct Approval {
    /// "run", "type"…
    action: &'static str,
    detail: String,
    reply: oneshot::Sender<Decision>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub struct TerminalView {
    id: u64,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) session: Result<Session, String>,
    title: Option<String>,
    /// The foreground program, refreshed while the terminal is drawn.
    process: String,
    exited: bool,
    pub(crate) palette: Palette,
    palette_dark: Option<bool>,
    pub(crate) layout: Option<GridLayout>,
    /// Smooth scrolling: how far past the current history line the view is scrolled,
    /// from 0 up to one line.
    pub(crate) scroll_px: Pixels,
    selecting: bool,
    /// Text being composed in an input method, not yet sent.
    marked_text: String,
    pub(crate) search: Search,
    search_open: bool,
    search_input: Entity<InputState>,
    search_failed: bool,
    /// Drawn inside a host's island, which paints the background (with rounded corners).
    pub(crate) framed: bool,
    approvals: VecDeque<Approval>,
    /// The user allowed everything agents ask in this terminal.
    agent_trusted: bool,
    /// When true, keyboard/paste input to the PTY is ignored (for log-streaming tabs).
    read_only: bool,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    /// Starts a shell (or `options.program`) and shows it.
    pub fn new(mut options: SessionOptions, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let palette = theme::palette(cx);
            let settings = TerminalSettings::get(cx);
            if options.program.is_none() {
                options.program = settings.shell.clone();
            }
            options.scrollback = settings.scrollback;
            options.shell_integration &= settings.shell_integration;
            let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
            let subscriptions = vec![cx.subscribe_in(&search_input, window, Self::on_search_event)];
            let mut tasks = Vec::new();
            let options_program = options.program.clone();
            let session = match Session::spawn(options, palette) {
                Ok((session, mut events)) => {
                    tasks.push(cx.spawn(async move |this, cx| {
                        while let Some(event) = events.next().await {
                            if this
                                .update(cx, |this, cx| this.on_session_event(event, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }));
                    Ok(session)
                }
                Err(err) => Err(format!("Could not start the shell: {err}")),
            };
            // The child may not have started the shell yet (it would read as this app).
            let process = shell_name(options_program.as_deref());
            Self {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                focus_handle: cx.focus_handle(),
                session,
                title: None,
                process,
                exited: false,
                palette,
                palette_dark: None,
                layout: None,
                scroll_px: px(0.),
                selecting: false,
                marked_text: String::new(),
                search: Search::default(),
                search_open: false,
                search_input,
                search_failed: false,
                framed: false,
                approvals: VecDeque::new(),
                agent_trusted: false,
                read_only: false,
                _tasks: tasks,
                _subscriptions: subscriptions,
            }
        })
    }

    /// Creates a read-only log-streaming terminal tab without spawning a PTY shell.
    pub fn new_read_only(
        title: impl Into<String>,
        cwd: std::path::PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let title = title.into();
        cx.new(|cx| {
            let palette = theme::palette(cx);
            let settings = TerminalSettings::get(cx);
            let mut options = SessionOptions::new(cwd);
            options.scrollback = settings.scrollback;
            let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
            let subscriptions = vec![cx.subscribe_in(&search_input, window, Self::on_search_event)];
            let (session, mut events) = Session::log_viewer(options, palette);
            let task = cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    if this
                        .update(cx, |this, cx| this.on_session_event(event, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            Self {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                focus_handle: cx.focus_handle(),
                session: Ok(session),
                title: Some(title.clone()),
                process: title,
                exited: false,
                palette,
                palette_dark: None,
                layout: None,
                scroll_px: px(0.),
                selecting: false,
                marked_text: String::new(),
                search: Search::default(),
                search_open: false,
                search_input,
                search_failed: false,
                framed: false,
                approvals: VecDeque::new(),
                agent_trusted: false,
                read_only: true,
                _tasks: vec![task],
                _subscriptions: subscriptions,
            }
        })
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        cx.notify();
    }

    /// Appends a line of output directly to the terminal screen (useful for read-only log tabs).
    pub fn append_log(&mut self, line: &str, cx: &mut Context<Self>) {
        let Ok(session) = &self.session else { return };
        let clean = line.replace('\n', "\r\n");
        session.feed_bytes(format!("{clean}\r\n").as_bytes());
        session.scroll(Scroll::Bottom);
        self.scroll_px = px(0.);
        cx.notify();
    }

    /// The program's title if it set one, else the program in the foreground.
    pub fn title(&self) -> String {
        match &self.title {
            Some(title) if !title.trim().is_empty() => title.clone(),
            _ => self.process.clone(),
        }
    }

    pub fn has_exited(&self) -> bool {
        self.exited
    }

    /// Whether a program other than the shell is running (closing the tab would stop it).
    pub fn is_busy(&self) -> bool {
        !self.exited && self.session.as_ref().is_ok_and(|s| s.is_busy())
    }

    /// Types `text` into the terminal, as if pasted without bracketing.
    pub fn send_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.write(text.as_bytes(), cx);
    }

    /// Sends raw bytes (keys, control characters) to the program.
    pub fn send_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.write(bytes, cx);
    }

    /// This terminal's id, unique in the app (agents name terminals by it).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the user allowed everything agents ask in this terminal.
    pub fn agent_trusted(&self) -> bool {
        self.agent_trusted
    }

    /// Whether an agent is waiting for the user to allow something here.
    pub fn has_pending_approval(&self) -> bool {
        !self.approvals.is_empty()
    }

    /// Asks the user, in a bar over the terminal, to allow an agent's action.
    pub(crate) fn request_approval(
        &mut self,
        action: &'static str,
        detail: String,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Decision> {
        let (reply, receiver) = oneshot::channel();
        self.approvals.push_back(Approval {
            action,
            detail,
            reply,
        });
        cx.emit(TerminalEvent::ApprovalChanged);
        cx.notify();
        receiver
    }

    /// Drops questions nobody answers any more (the agent gave up).
    pub(crate) fn cancel_approvals(&mut self, cx: &mut Context<Self>) {
        self.approvals.retain(|a| !a.reply.is_canceled());
        cx.emit(TerminalEvent::ApprovalChanged);
        cx.notify();
    }

    /// Answers the oldest thing an agent asked to do here, as the bar's buttons do (for
    /// hosts that ask in their own UI).
    pub fn answer_approval(
        &mut self,
        decision: Decision,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(approval) = self.approvals.pop_front() {
            let _ = approval.reply.send(decision);
        }
        if decision == Decision::AllowAlways {
            self.agent_trusted = true;
            for approval in self.approvals.drain(..) {
                let _ = approval.reply.send(Decision::Allow);
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.emit(TerminalEvent::ApprovalChanged);
        cx.notify();
    }

    fn render_approval_bar(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.approvals.retain(|a| !a.reply.is_canceled());
        let approval = self.approvals.front()?;
        let colors = IslandColors::get(cx);
        let theme = cx.theme();
        let (muted, accent) = (theme.muted_foreground, theme.blue);
        let font = TerminalSettings::get(cx).font_family.clone();
        let more = self.approvals.len() - 1;
        let title = match approval.action {
            "run" => "An agent wants to run".to_string(),
            "type" => "An agent wants to type".to_string(),
            other => format!("An agent wants to {other}"),
        };
        Some(
            v_flex()
                .absolute()
                .left_3()
                .right_3()
                .bottom_3()
                .p_3()
                .gap_2()
                .rounded(px(RADIUS_CONTROL))
                .shadow(colors.shadow(2.))
                .occlude()
                .cursor(CursorStyle::Arrow)
                .child(squircle(
                    RADIUS_CONTROL,
                    colors.surface,
                    Some(accent.opacity(0.6)),
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .child(
                            div()
                                .size_4()
                                .text_color(accent)
                                .child(gpui_kit::assets::IconName::Bot),
                        )
                        .child(title)
                        .when(more > 0, |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("+{more} more")),
                            )
                        }),
                )
                .child(
                    div()
                        .id("approval-detail")
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .bg(muted.opacity(0.12))
                        .font_family(font)
                        .text_sm()
                        .child(approval.detail.clone()),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("approval-deny")
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Deny")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_approval(Decision::Deny, window, cx)
                                })),
                        )
                        .child(
                            Button::new("approval-always")
                                .sm()
                                .label("Allow all in this tab")
                                .tooltip("Allow everything agents ask in this tab without asking")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_approval(Decision::AllowAlways, window, cx)
                                })),
                        )
                        .child(
                            Button::new("approval-allow")
                                .sm()
                                .strong()
                                .primary()
                                .label("Allow")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_approval(Decision::Allow, window, cx)
                                })),
                        ),
                ),
        )
    }

    /// Opens the find bar, searching for `query` when given.
    pub fn open_find(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.find(&Find, window, cx);
        if let Some(query) = query {
            self.search_input.update(cx, |input, cx| {
                input.set_value(query.to_string(), window, cx)
            });
            self.run_search(None, cx);
        }
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref().ok()
    }

    fn on_session_event(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Wakeup => {
                if let Ok(session) = &self.session {
                    session.take_dirty();
                    let process = session.foreground_process();
                    if process != self.process {
                        self.process = process;
                        cx.emit(TerminalEvent::TitleChanged);
                    }
                }
                cx.notify();
            }
            SessionEvent::Title(title) => {
                self.title = Some(title);
                cx.emit(TerminalEvent::TitleChanged);
            }
            SessionEvent::ResetTitle => {
                self.title = None;
                cx.emit(TerminalEvent::TitleChanged);
            }
            SessionEvent::Bell => cx.emit(TerminalEvent::Bell),
            SessionEvent::CommandStarted => cx.emit(TerminalEvent::CommandStarted),
            SessionEvent::CommandFinished(code) => cx.emit(TerminalEvent::CommandFinished(code)),
            SessionEvent::Clipboard(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            SessionEvent::Exited => {
                self.exited = true;
                cx.emit(TerminalEvent::Exited);
                cx.notify();
            }
        }
    }

    /// Runs `command` at the prompt, as if typed, and resolves with its exit code and
    /// output when it ends. See [`Session::run`].
    pub fn run(
        &mut self,
        command: &str,
        cx: &mut Context<Self>,
    ) -> Result<futures::channel::oneshot::Receiver<RunResult>, RunError> {
        let Ok(session) = &self.session else {
            return Err(RunError::Exited);
        };
        let receiver = session.run(command)?;
        if session.term().grid().display_offset() != 0 || self.scroll_px > px(0.) {
            session.scroll(Scroll::Bottom);
            self.scroll_px = px(0.);
        }
        cx.notify();
        Ok(receiver)
    }

    /// Sends bytes to the program and shows the bottom, where they'll appear.
    fn write(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Ok(session) = &self.session else { return };
        if self.read_only || self.exited {
            return;
        }
        if session.term().grid().display_offset() != 0 || self.scroll_px > px(0.) {
            session.scroll(Scroll::Bottom);
            self.scroll_px = px(0.);
        }
        session.write(bytes);
        cx.notify();
    }

    fn mode(&self) -> TermMode {
        self.session
            .as_ref()
            .map(|s| s.mode())
            .unwrap_or(TermMode::empty())
    }

    /// Keeps the palette in step with the app's theme.
    pub(crate) fn sync_palette(&mut self, cx: &App) {
        let dark = cx.theme_is_dark();
        if self.palette_dark != Some(dark) {
            self.palette_dark = Some(dark);
            self.palette = theme::palette(cx);
            if let Ok(session) = &self.session {
                session.set_palette(self.palette);
            }
        }
    }

    // ------------------------------------------------------------------ keys

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let mods = Mods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.control,
            cmd: m.platform,
        };
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        let option_as_meta = TerminalSettings::get(cx).option_as_meta;
        // Everything else (plain text) arrives through the input handler.
        if let Some(bytes) = input::encode_key(&keystroke.key, mods, app_cursor, option_as_meta) {
            self.clear_selection();
            self.write(&bytes, cx);
            cx.stop_propagation();
        }
    }

    // ----------------------------------------------------------------- mouse

    /// The cell under a window position, and which half of it.
    fn grid_point(&self, position: Point<Pixels>) -> Option<(GridPoint, Side, usize, usize)> {
        let layout = self.layout?;
        let session = self.session.as_ref().ok()?;
        let term = session.term();
        let x = position.x - layout.bounds.left() - px(PADDING);
        let y = position.y - layout.bounds.top() - px(PADDING) - self.scroll_px;
        let columns = term.columns();
        let col_f = (x / layout.cell_width).max(0.);
        let column = (col_f as usize).min(columns - 1);
        let row =
            ((y / layout.line_height).floor() as i32).clamp(0, term.screen_lines() as i32 - 1);
        let side = if col_f.fract() > 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        let line = Line(row - term.grid().display_offset() as i32);
        Some((
            GridPoint::new(line, Column(column)),
            side,
            column,
            row as usize,
        ))
    }

    /// Whether mouse events go to the program instead of selecting (Shift overrides).
    fn reports_mouse(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report_mouse(
        &mut self,
        button: ReportButton,
        pressed: bool,
        motion: bool,
        position: Point<Pixels>,
        m: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some((_, _, column, row)) = self.grid_point(position) else {
            return;
        };
        let mods = Mods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.control,
            cmd: false,
        };
        let sgr = self.mode().contains(TermMode::SGR_MOUSE);
        if let Some(bytes) = input::encode_mouse(button, pressed, motion, column, row, mods, sgr)
            && let Ok(session) = &self.session
        {
            session.write(&bytes);
            cx.notify();
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if self.reports_mouse(event.modifiers.shift) {
            let button = match event.button {
                MouseButton::Left => ReportButton::Left,
                MouseButton::Middle => ReportButton::Middle,
                MouseButton::Right => ReportButton::Right,
                _ => return,
            };
            return self.report_mouse(button, true, false, event.position, event.modifiers, cx);
        }
        if event.button != MouseButton::Left {
            return;
        }
        let Some((point, side, ..)) = self.grid_point(event.position) else {
            return;
        };
        let kind = match event.click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        if let Ok(session) = &self.session {
            let mut term = session.term();
            match (&mut term.selection, event.modifiers.shift) {
                // Shift-click extends the selection.
                (Some(selection), true) => selection.update(point, side),
                _ => term.selection = Some(Selection::new(kind, point, side)),
            }
        }
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.reports_mouse(event.modifiers.shift) {
            let mode = self.mode();
            let button = match event.pressed_button {
                Some(MouseButton::Left) => ReportButton::Left,
                Some(MouseButton::Middle) => ReportButton::Middle,
                Some(MouseButton::Right) => ReportButton::Right,
                _ if mode.contains(TermMode::MOUSE_MOTION) => ReportButton::None,
                _ => return,
            };
            if event.pressed_button.is_some() || mode.contains(TermMode::MOUSE_MOTION) {
                self.report_mouse(button, true, true, event.position, event.modifiers, cx);
            }
            return;
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        // Dragging past the top or bottom scrolls.
        if let Some(layout) = self.layout
            && let Ok(session) = &self.session
        {
            if event.position.y < layout.bounds.top() {
                session.scroll(Scroll::Delta(1));
            } else if event.position.y > layout.bounds.bottom() {
                session.scroll(Scroll::Delta(-1));
            }
        }
        let Some((point, side, ..)) = self.grid_point(event.position) else {
            return;
        };
        if let Ok(session) = &self.session
            && let Some(selection) = session.term().selection.as_mut()
        {
            selection.update(point, side);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.reports_mouse(event.modifiers.shift) {
            let button = match event.button {
                MouseButton::Left => ReportButton::Left,
                MouseButton::Middle => ReportButton::Middle,
                MouseButton::Right => ReportButton::Right,
                _ => return,
            };
            return self.report_mouse(button, false, false, event.position, event.modifiers, cx);
        }
        self.selecting = false;
        if let Ok(session) = &self.session {
            let mut term = session.term();
            if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                term.selection = None;
            }
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let dy = event.delta.pixel_delta(layout.line_height).y;
        let mode = self.mode();
        // Programs that take the mouse, or full-screen ones (less, vim) that take arrows.
        if self.reports_mouse(event.modifiers.shift)
            || mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        {
            self.scroll_px += dy;
            let lines = (self.scroll_px / layout.line_height).trunc() as i32;
            if lines == 0 {
                return;
            }
            self.scroll_px -= layout.line_height * lines as f32;
            let up = lines > 0;
            for _ in 0..lines.unsigned_abs().min(20) {
                if self.reports_mouse(event.modifiers.shift) {
                    let button = if up {
                        ReportButton::WheelUp
                    } else {
                        ReportButton::WheelDown
                    };
                    self.report_mouse(button, true, false, event.position, event.modifiers, cx);
                } else if let Ok(session) = &self.session {
                    let app_cursor = mode.contains(TermMode::APP_CURSOR);
                    let key = if up { "up" } else { "down" };
                    if let Some(bytes) = input::encode_key(key, Mods::default(), app_cursor, false)
                    {
                        session.write(&bytes);
                    }
                }
            }
            self.scroll_px = px(0.);
            return;
        }
        self.scroll_history(dy, layout.line_height, cx);
    }

    /// Scrolls the history by `dy` pixels (positive: up, to older lines), smoothly: whole
    /// lines move the grid's display offset, the rest is drawn as an offset.
    fn scroll_history(&mut self, dy: Pixels, line_height: Pixels, cx: &mut Context<Self>) {
        let Ok(session) = &self.session else { return };
        let mut term = session.term();
        let history = term.grid().history_size();
        let mut offset = term.grid().display_offset();
        let mut px_left = self.scroll_px + dy;
        let mut delta = 0i32;
        while px_left >= line_height && offset < history {
            px_left -= line_height;
            offset += 1;
            delta += 1;
        }
        while px_left < px(0.) && offset > 0 {
            px_left += line_height;
            offset -= 1;
            delta -= 1;
        }
        if offset >= history || px_left < px(0.) {
            px_left = px_left.clamp(
                px(0.),
                if offset >= history {
                    px(0.)
                } else {
                    line_height
                },
            );
        }
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
        }
        self.scroll_px = px_left;
        cx.notify();
    }

    fn clear_selection(&mut self) {
        if let Ok(session) = &self.session {
            session.term().selection = None;
        }
    }

    // --------------------------------------------------------------- actions

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.session.as_ref().ok().and_then(|s| s.selection_text()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.clear_selection();
        self.write(&input::encode_paste(&text, bracketed), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(session) = &self.session {
            let mut term = session.term();
            let top = GridPoint::new(term.topmost_line(), Column(0));
            let bottom = GridPoint::new(term.bottommost_line(), term.last_column());
            let mut selection = Selection::new(SelectionType::Simple, top, Side::Left);
            selection.update(bottom, Side::Right);
            term.selection = Some(selection);
        }
        cx.notify();
    }

    /// Clears the scrollback and asks the shell to redraw its prompt at the top (⌘K).
    fn clear(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(session) = &self.session {
            let mut term = session.term();
            term.selection = None;
            term.grid_mut().clear_history();
            drop(term);
            self.scroll_px = px(0.);
        }
        self.write(b"\x0c", cx);
    }

    fn scroll_page_up(&mut self, _: &ScrollPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(Scroll::PageUp, cx);
    }

    fn scroll_page_down(&mut self, _: &ScrollPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(Scroll::PageDown, cx);
    }

    fn scroll_to_top(&mut self, _: &ScrollToTop, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(Scroll::Top, cx);
    }

    fn scroll_to_bottom(&mut self, _: &ScrollToBottom, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(Scroll::Bottom, cx);
    }

    fn scroll_to(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Ok(session) = &self.session {
            session.scroll(scroll);
            self.scroll_px = px(0.);
            cx.notify();
        }
    }

    fn change_font_size(&mut self, delta: Option<f32>, cx: &mut Context<Self>) {
        let settings = cx.global_mut::<TerminalSettings>();
        settings.font_size = match delta {
            Some(delta) => (settings.font_size + delta).clamp(8., 36.),
            None => settings.default_font_size,
        };
        cx.refresh_windows();
    }

    // ------------------------------------------------------------------ find

    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        // Start from the selected text, like other macOS apps.
        if let Some(text) = self
            .session
            .as_ref()
            .ok()
            .and_then(|s| s.selection_text())
            .filter(|t| !t.contains('\n'))
        {
            self.search_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.search_input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.run_search(None, cx);
        cx.notify();
    }

    fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step_search(Direction::Left, window, cx);
    }

    fn find_previous(&mut self, _: &FindPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.step_search(Direction::Right, window, cx);
    }

    fn step_search(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            return self.find(&Find, window, cx);
        }
        self.run_search(Some(direction), cx);
    }

    fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search.clear();
        self.search_failed = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_search_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let query = input.read(cx).value().to_string();
                self.search.set_query(&query);
                self.run_search(None, cx);
            }
            // Enter goes up to older output, Shift-Enter back down.
            InputEvent::PressEnter { shift, .. } => self.run_search(
                Some(if *shift {
                    Direction::Right
                } else {
                    Direction::Left
                }),
                cx,
            ),
            _ => {}
        }
    }

    /// Finds the next match (`None`: the first one, from the bottom) and scrolls to it.
    fn run_search(&mut self, direction: Option<Direction>, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.search.set_query(&query);
        let Ok(session) = &self.session else { return };
        if query.is_empty() {
            self.search_failed = false;
            cx.notify();
            return;
        }
        let mut term = session.term();
        if direction.is_none() {
            self.search.current = None;
        }
        let found: Option<Match> = self
            .search
            .find(&term, direction.unwrap_or(Direction::Left));
        self.search_failed = found.is_none();
        if let Some(found) = found {
            term.scroll_to_point(*found.start());
            self.scroll_px = px(0.);
        }
        cx.notify();
    }

    fn render_search_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.search_open {
            return None;
        }
        let colors = IslandColors::get(cx);
        let muted = cx.theme_muted_foreground();
        Some(
            h_flex()
                .key_context(SEARCH_CONTEXT)
                .absolute()
                .top_2()
                .right_3()
                .w(px(320.))
                .h(px(38.))
                .pl_3()
                .pr_1()
                .gap_0p5()
                .items_center()
                .rounded(px(RADIUS_CONTROL))
                .shadow(colors.shadow(2.))
                .occlude()
                .on_action(cx.listener(Self::close_find))
                .child(squircle(
                    RADIUS_CONTROL,
                    colors.surface,
                    Some(colors.border),
                ))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&self.search_input).small().appearance(false)),
                )
                .when(self.search_failed, |el| {
                    el.child(div().text_xs().text_color(muted).child("No results"))
                })
                .child(
                    Button::new("find-up")
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(IconName::ChevronUp)
                        .tooltip("Older match (Enter)")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(|this, _, _, cx| {
                                this.run_search(Some(Direction::Left), cx)
                            }),
                        ),
                )
                .child(
                    Button::new("find-down")
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(IconName::ChevronDown)
                        .tooltip("Newer match (Shift-Enter)")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_search(Some(Direction::Right), cx)
                        })),
                )
                .child(
                    Button::new("find-close")
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Close")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, w, cx| this.close_find(&CloseFind, w, cx))),
                ),
        )
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_palette(cx);
        let bg = theme::hsla(self.palette.background);
        let fg = theme::hsla(self.palette.foreground);
        let message = match &self.session {
            Err(err) => Some(err.clone()),
            Ok(_) if self.exited => Some("Process exited".into()),
            Ok(_) => None,
        };
        div()
            .id("terminal")
            .key_context(TERMINAL_CONTEXT)
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .when(!self.framed, |el| el.bg(bg))
            .text_color(fg)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(Self::scroll_page_up))
            .on_action(cx.listener(Self::scroll_page_down))
            .on_action(cx.listener(Self::scroll_to_top))
            .on_action(cx.listener(Self::scroll_to_bottom))
            .on_action(
                cx.listener(|this, _: &IncreaseFontSize, _, cx| {
                    this.change_font_size(Some(1.), cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &DecreaseFontSize, _, cx| {
                    this.change_font_size(Some(-1.), cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ResetFontSize, _, cx| this.change_font_size(None, cx)),
            )
            .child(TerminalElement::new(cx.entity()))
            .children(message.map(|text| {
                div()
                    .absolute()
                    .bottom_3()
                    .left_3()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(fg.opacity(0.1))
                    .text_xs()
                    .child(text)
            }))
            .children(self.render_search_bar(cx))
            .children(self.render_approval_bar(cx))
    }
}

// Text from the keyboard (after input methods and dead keys) goes to the program.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked_text.is_empty()).then(|| 0..self.marked_text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_text.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text.clear();
        self.clear_selection();
        self.write(text.as_bytes(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = new_text.to_string();
        cx.notify();
    }

    /// Input method windows open at the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout?;
        let session = self.session.as_ref().ok()?;
        let term = session.term();
        let cursor = term.grid().cursor.point;
        let row = cursor.line.0 + term.grid().display_offset() as i32;
        let origin = point(
            layout.bounds.left() + px(PADDING) + layout.cell_width * cursor.column.0 as f32,
            layout.bounds.top() + px(PADDING) + layout.line_height * row as f32,
        );
        Some(Bounds::new(
            origin,
            size(layout.cell_width, layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

use gpui_kit::prelude::FluentBuilder as _;

/// Theme lookups the view uses, so the rest of the file doesn't import the theme trait.
trait ThemeExt {
    fn theme_is_dark(&self) -> bool;
    fn theme_muted_foreground(&self) -> Hsla;
}

impl ThemeExt for App {
    fn theme_is_dark(&self) -> bool {
        use gpui_kit::component::ActiveTheme as _;
        self.theme().is_dark()
    }

    fn theme_muted_foreground(&self) -> Hsla {
        use gpui_kit::component::ActiveTheme as _;
        self.theme().muted_foreground
    }
}

/// The shell's file name, as a first title until the shell reports what's running.
fn shell_name(program: Option<&str>) -> String {
    let shell = program
        .map(str::to_string)
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "zsh".into());
    std::path::Path::new(&shell)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or(shell)
}
