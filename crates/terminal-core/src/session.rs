//! A shell in a pseudo-terminal, with its screen and scrollback.
//!
//! A reader thread feeds the shell's output to an alacritty `Term` behind a mutex and
//! signals the UI; the UI locks the term to draw it and writes keys to the PTY.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line},
    sync::FairMutex,
    term::{self, Config, cell::Flags},
    vte::ansi::{Processor, Rgb},
};
use futures::channel::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    oneshot,
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{
    palette::Palette,
    shell_integration::{self, Mark, MarkScanner, ShellKind},
};

/// What a session tells the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    /// New output to draw.
    Wakeup,
    /// The program set the title (OSC 0/2).
    Title(String),
    ResetTitle,
    Bell,
    /// The program asked to put text on the clipboard (OSC 52).
    Clipboard(String),
    /// A command started (needs shell integration, or [`Session::run`]).
    CommandStarted,
    /// A command ended, with its exit code when the shell reported it.
    CommandFinished(Option<i32>),
    /// The shell exited.
    Exited,
}

/// The grid size in cells, plus the cell size in pixels (programs may ask for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for GridSize {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.columns as usize
    }
}

impl GridSize {
    fn pty_size(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.columns,
            pixel_width: self.columns.saturating_mul(self.cell_width),
            pixel_height: self.rows.saturating_mul(self.cell_height),
        }
    }
}

/// How to start a session.
#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub cwd: PathBuf,
    /// The program to run. `None`: the user's login shell (`$SHELL`, else `/bin/zsh`).
    pub program: Option<String>,
    pub args: Vec<String>,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
    /// Lines of scrollback to keep.
    pub scrollback: usize,
    pub size: GridSize,
    /// Mark prompts and commands (zsh), so [`Session::run`] knows when commands end
    /// without echoing a wrapper. On by default.
    pub shell_integration: bool,
}

impl SessionOptions {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            program: None,
            args: Vec::new(),
            env: Vec::new(),
            scrollback: 10_000,
            size: GridSize::default(),
            shell_integration: true,
        }
    }
}

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// Answers the terminal's requests (cursor reports, size and color queries) and
/// forwards the rest to the UI.
#[derive(Clone)]
pub struct Listener {
    events: UnboundedSender<SessionEvent>,
    writer: Writer,
    size: Arc<Mutex<GridSize>>,
    palette: Arc<Mutex<Palette>>,
}

impl Listener {
    fn write(&self, text: &str) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(text.as_bytes());
            let _ = writer.flush();
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let forward = |e| {
            let _ = self.events.unbounded_send(e);
        };
        match event {
            Event::PtyWrite(text) => self.write(&text),
            Event::Title(title) => forward(SessionEvent::Title(title)),
            Event::ResetTitle => forward(SessionEvent::ResetTitle),
            Event::Bell => forward(SessionEvent::Bell),
            Event::ClipboardStore(_, text) => forward(SessionEvent::Clipboard(text)),
            Event::TextAreaSizeRequest(format) => {
                let size = *self.size.lock().unwrap();
                self.write(&format(WindowSize {
                    num_lines: size.rows,
                    num_cols: size.columns,
                    cell_width: size.cell_width,
                    cell_height: size.cell_height,
                }));
            }
            Event::ColorRequest(index, format) => {
                let palette = self.palette.lock().unwrap();
                if let Some(rgb) = palette.indexed(index) {
                    self.write(&format(rgb));
                }
            }
            // Reading the clipboard from a program (OSC 52 query) is refused: any program
            // in the terminal could read it silently.
            _ => {}
        }
    }
}

/// What [`Session::run`] returns once the command ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult {
    /// `None` if the shell didn't report one (the line didn't parse, say).
    pub exit_code: Option<i32>,
    /// The output, as plain text.
    pub output: String,
    /// The output was longer than [`MAX_OUTPUT`] bytes; this is its end.
    pub truncated: bool,
}

/// Output kept for a [`Session::run`] command, in bytes; earlier output is dropped.
pub const MAX_OUTPUT: usize = 1 << 20;

/// Why [`Session::run`] couldn't send a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunError {
    /// A program is running, or the line isn't at a prompt.
    Busy,
    /// The shell hasn't drawn its first prompt yet.
    Starting,
    Exited,
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "a command is already running in this terminal",
            Self::Starting => "the shell is still starting",
            Self::Exited => "the shell has exited",
        })
    }
}

impl std::error::Error for RunError {}

/// What the marks say about the shell, shared with the reader thread.
#[derive(Default)]
struct ShellState {
    /// A mark was seen, so the hooks work.
    integrated: bool,
    /// The last mark was a prompt: the shell waits for a command.
    at_prompt: bool,
    last_exit: Option<i32>,
    exited: bool,
    run: Option<PendingRun>,
}

struct PendingRun {
    capturing: bool,
    output: Vec<u8>,
    truncated: bool,
    reply: oneshot::Sender<RunResult>,
}

impl PendingRun {
    fn push(&mut self, bytes: &[u8]) {
        // Before the command starts, only the echoed line and any error are kept.
        if !self.capturing && self.output.len() > 64 * 1024 {
            return;
        }
        self.output.extend_from_slice(bytes);
        if self.output.len() > MAX_OUTPUT {
            let excess = self.output.len() - MAX_OUTPUT;
            self.output.drain(..excess);
            self.truncated = true;
        }
    }

    fn finish(self, exit_code: Option<i32>) {
        let mut output = shell_integration::plain_text(&self.output);
        if !self.capturing {
            // The line didn't run: drop its echo and keep the shell's complaint.
            output = output
                .split_once('\n')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or_default();
        }
        let _ = self.reply.send(RunResult {
            exit_code,
            output,
            truncated: self.truncated,
        });
    }
}

impl ShellState {
    /// Updates the state for one read of output and its marks.
    fn advance(
        &mut self,
        bytes: &[u8],
        marks: &[(usize, Mark)],
        events: &UnboundedSender<SessionEvent>,
    ) {
        let mut from = 0;
        for &(at, mark) in marks {
            if let Some(run) = self.run.as_mut() {
                run.push(&bytes[from..at]);
            }
            from = at;
            match mark {
                Mark::Prompt => {
                    self.integrated = true;
                    self.at_prompt = true;
                    // A new prompt without the command starting: it didn't parse.
                    if let Some(run) = self.run.take() {
                        run.finish(None);
                    }
                }
                Mark::CommandStart | Mark::WrapperStart => {
                    if mark == Mark::CommandStart {
                        self.integrated = true;
                        self.at_prompt = false;
                    }
                    if let Some(run) = self.run.as_mut() {
                        run.capturing = true;
                        run.output.clear();
                    }
                    let _ = events.unbounded_send(SessionEvent::CommandStarted);
                }
                Mark::CommandEnd(code) | Mark::WrapperEnd(code) => {
                    self.integrated |= matches!(mark, Mark::CommandEnd(_));
                    self.last_exit = code;
                    if let Some(run) = self.run.take() {
                        run.finish(code);
                    }
                    let _ = events.unbounded_send(SessionEvent::CommandFinished(code));
                }
            }
        }
        if let Some(run) = self.run.as_mut() {
            run.push(&bytes[from..]);
        }
    }
}

/// A running shell.
pub struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    writer: Writer,
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    size: Arc<Mutex<GridSize>>,
    palette: Arc<Mutex<Palette>>,
    /// Set when output arrived that the UI hasn't drawn yet.
    dirty: Arc<AtomicBool>,
    events: UnboundedSender<SessionEvent>,
    local_parser: Mutex<Processor>,
    shell_name: String,
    /// The shell's process id: when it leads the terminal's foreground process group,
    /// nothing else is running.
    shell_pid: Option<u32>,
    kind: ShellKind,
    shell: Arc<Mutex<ShellState>>,
    /// The zsh hooks were installed, so marks should arrive.
    expects_marks: bool,
    started: Instant,
}

impl Session {
    /// Starts the shell. Events arrive on the returned channel until it exits.
    pub fn spawn(
        options: SessionOptions,
        palette: Palette,
    ) -> anyhow::Result<(Self, UnboundedReceiver<SessionEvent>)> {
        let pair = native_pty_system().openpty(options.size.pty_size())?;
        let program = options
            .program
            .clone()
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/zsh".into());
        let shell_name = program.rsplit('/').next().unwrap_or(&program).to_string();
        let mut command = CommandBuilder::new(&program);
        if options.program.is_none() && options.args.is_empty() {
            // A login shell, like Terminal.app, so profiles and PATH are set up.
            command.arg("-l");
        }
        command.args(&options.args);
        command.cwd(&options.cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "gpui-terminal");
        command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        for (key, value) in &options.env {
            command.env(key, value);
        }
        let kind = ShellKind::from_program(&program);
        let mut expects_marks = false;
        if options.shell_integration
            && kind == ShellKind::Zsh
            && let Some(dir) = shell_integration::zsh_dir()
        {
            let saved = options
                .env
                .iter()
                .rev()
                .find(|(k, _)| k == "ZDOTDIR")
                .map(|(_, v)| v.clone().into())
                .or_else(|| std::env::var_os("ZDOTDIR"))
                .filter(|d| *d != dir);
            match saved {
                Some(saved) => command.env(shell_integration::SAVED_ZDOTDIR, saved),
                None => command.env_remove(shell_integration::SAVED_ZDOTDIR),
            }
            command.env("ZDOTDIR", dir);
            expects_marks = true;
        }
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer: Writer = Arc::new(Mutex::new(pair.master.take_writer()?));
        let (events, receiver) = unbounded();
        let size = Arc::new(Mutex::new(options.size));
        let palette = Arc::new(Mutex::new(palette));
        let listener = Listener {
            events: events.clone(),
            writer: writer.clone(),
            size: size.clone(),
            palette: palette.clone(),
        };
        let config = Config {
            scrolling_history: options.scrollback,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &options.size, listener)));
        let dirty = Arc::new(AtomicBool::new(false));

        let shell = Arc::new(Mutex::new(ShellState::default()));

        let (thread_term, thread_dirty, thread_shell, thread_events) =
            (term.clone(), dirty.clone(), shell.clone(), events.clone());
        thread::Builder::new()
            .name("terminal-reader".into())
            .spawn(move || {
                let mut parser: Processor = Processor::new();
                let mut scanner = MarkScanner::default();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let bytes = &buf[..n];
                            let marks = scanner.scan(bytes);
                            {
                                let mut shell = thread_shell.lock().unwrap();
                                if marks.is_empty() && shell.run.is_none() {
                                    // Nothing to track (the common case).
                                } else {
                                    shell.advance(bytes, &marks, &thread_events);
                                }
                            }
                            parser.advance(&mut *thread_term.lock(), bytes);
                            // One wakeup until the UI draws, however much output arrives.
                            if !thread_dirty.swap(true, Ordering::AcqRel) {
                                let _ = thread_events.unbounded_send(SessionEvent::Wakeup);
                            }
                        }
                    }
                }
                {
                    let mut shell = thread_shell.lock().unwrap();
                    shell.exited = true;
                    shell.at_prompt = false;
                    if let Some(run) = shell.run.take() {
                        run.finish(None);
                    }
                }
                let _ = thread_events.unbounded_send(SessionEvent::Exited);
            })?;

        let shell_pid = child.process_id();
        let session = Self {
            term,
            writer,
            master: Some(pair.master),
            child: Some(child),
            size,
            palette,
            dirty,
            events,
            local_parser: Mutex::new(Processor::new()),
            shell_name,
            shell_pid,
            kind,
            shell,
            expects_marks,
            started: Instant::now(),
        };
        Ok((session, receiver))
    }

    /// Creates a lightweight read-only log-viewer session without spawning a PTY shell.
    pub fn log_viewer(
        options: SessionOptions,
        palette: Palette,
    ) -> (Self, UnboundedReceiver<SessionEvent>) {
        let writer: Writer = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let (events, receiver) = unbounded();
        let size = Arc::new(Mutex::new(options.size));
        let palette = Arc::new(Mutex::new(palette));
        let listener = Listener {
            events: events.clone(),
            writer: writer.clone(),
            size: size.clone(),
            palette: palette.clone(),
        };
        let config = Config {
            scrolling_history: options.scrollback,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &options.size, listener)));
        let dirty = Arc::new(AtomicBool::new(false));
        let session = Self {
            term,
            writer,
            master: None,
            child: None,
            size,
            palette,
            dirty,
            events,
            local_parser: Mutex::new(Processor::new()),
            shell_name: "log".into(),
            shell_pid: None,
            kind: ShellKind::from_program("log"),
            shell: Arc::new(Mutex::new(ShellState::default())),
            expects_marks: false,
            started: Instant::now(),
        };
        (session, receiver)
    }

    /// Feeds ANSI/UTF-8 bytes directly into the terminal screen (for read-only log tabs).
    pub fn feed_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut parser = self.local_parser.lock().unwrap();
            let mut term = self.term.lock();
            parser.advance(&mut *term, bytes);
        }
        if !self.dirty.swap(true, Ordering::AcqRel) {
            let _ = self.events.unbounded_send(SessionEvent::Wakeup);
        }
    }

    /// Runs `command` in the shell as if typed, and resolves with its exit code and
    /// output once it ends. Fails if something is already running.
    ///
    /// With zsh the command line shows as typed. Other shells show it wrapped in two
    /// `printf`s that mark where it starts and ends. Any text typed at the prompt is
    /// cleared first. If the receiver is dropped the command keeps running; call
    /// [`Session::forget_run`] to stop waiting for it.
    pub fn run(&self, command: &str) -> Result<oneshot::Receiver<RunResult>, RunError> {
        let command = command.trim_end_matches(['\r', '\n']);
        let mut shell = self.shell.lock().unwrap();
        self.check_ready(&shell)?;
        let (reply, receiver) = oneshot::channel();
        shell.run = Some(PendingRun {
            capturing: false,
            output: Vec::new(),
            truncated: false,
            reply,
        });
        let line = if shell.integrated {
            command.to_string()
        } else {
            self.kind.wrap(command)
        };
        drop(shell);

        let mut bytes = b"\x15".to_vec();
        if line.contains('\n') && self.mode().contains(term::TermMode::BRACKETED_PASTE) {
            bytes.extend_from_slice(b"\x1b[200~");
            bytes.extend_from_slice(line.replace('\x1b', "").as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
        } else {
            bytes.extend_from_slice(line.as_bytes());
        }
        bytes.push(b'\r');
        self.write(&bytes);
        Ok(receiver)
    }

    /// The output so far of the command [`Session::run`] is waiting for.
    pub fn pending_output(&self) -> Option<String> {
        let shell = self.shell.lock().unwrap();
        let run = shell.run.as_ref().filter(|r| r.capturing)?;
        Some(shell_integration::plain_text(&run.output))
    }

    /// Whether [`Session::run`] would take a command now, and why not.
    pub fn can_run(&self) -> Result<(), RunError> {
        self.check_ready(&self.shell.lock().unwrap())
    }

    fn check_ready(&self, shell: &ShellState) -> Result<(), RunError> {
        if shell.exited {
            return Err(RunError::Exited);
        }
        if shell.run.is_some() || self.is_busy() || (shell.integrated && !shell.at_prompt) {
            return Err(RunError::Busy);
        }
        // Give the hooks time to load before falling back to the wrapper (a
        // configuration may remove them).
        if self.expects_marks
            && !shell.integrated
            && self.started.elapsed() < Duration::from_secs(5)
        {
            return Err(RunError::Starting);
        }
        Ok(())
    }

    /// Stops waiting for the command [`Session::run`] started (it keeps running).
    pub fn forget_run(&self) {
        self.shell.lock().unwrap().run = None;
    }

    /// Whether the shell is ready for [`Session::run`]: at a prompt with nothing running.
    pub fn is_ready(&self) -> bool {
        self.can_run().is_ok()
    }

    /// Whether the shell marks its prompts and commands (zsh with the integration).
    pub fn has_shell_integration(&self) -> bool {
        self.shell.lock().unwrap().integrated
    }

    /// The exit code of the last command the shell reported.
    pub fn last_exit_code(&self) -> Option<i32> {
        self.shell.lock().unwrap().last_exit
    }

    /// The last `max_lines` lines of scrollback and screen as plain text (all of them if
    /// `None`), with wrapped lines joined and trailing blank lines dropped.
    pub fn text(&self, max_lines: Option<usize>) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let columns = grid.columns();
        let mut lines = Vec::new();
        let mut line = String::new();
        for l in -(grid.history_size() as i32)..grid.screen_lines() as i32 {
            let row = &grid[Line(l)];
            for c in 0..columns {
                let cell = &row[Column(c)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                line.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    line.extend(extra);
                }
            }
            if !row[Column(columns - 1)].flags.contains(Flags::WRAPLINE) {
                lines.push(line.trim_end().to_string());
                line.clear();
            }
        }
        if !line.is_empty() {
            lines.push(line.trim_end().to_string());
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let skip = max_lines.map_or(0, |max| lines.len().saturating_sub(max));
        lines[skip..].join("\n")
    }

    /// The shell's working directory.
    pub fn cwd(&self) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let pid = self.shell_pid? as libc::c_int;
            let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
            let n = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDVNODEPATHINFO,
                    0,
                    (&raw mut info).cast(),
                    size,
                )
            };
            if n != size {
                return None;
            }
            let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
            Some(PathBuf::from(path.to_string_lossy().into_owned()))
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::read_link(format!("/proc/{}/cwd", self.shell_pid?)).ok()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        None
    }

    /// The terminal state, locked. Keep the guard short: output waits while it's held.
    pub fn term(&self) -> parking_lot::MutexGuard<'_, Term<Listener>> {
        self.term.lock()
    }

    /// Marks the output as drawn, so the next output sends a new wakeup.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Sends bytes to the program, as if typed.
    pub fn write(&self, bytes: &[u8]) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    pub fn size(&self) -> GridSize {
        *self.size.lock().unwrap()
    }

    /// Resizes the grid and tells the program (SIGWINCH).
    pub fn resize(&self, size: GridSize) {
        if size.columns == 0 || size.rows == 0 || *self.size.lock().unwrap() == size {
            return;
        }
        *self.size.lock().unwrap() = size;
        if let Some(master) = &self.master {
            let _ = master.resize(size.pty_size());
        }
        self.term.lock().resize(size);
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.term.lock().scroll_display(scroll);
    }

    /// The colors used to answer programs that ask (OSC 4/10/11), e.g. to pick a dark or
    /// light scheme.
    pub fn set_palette(&self, palette: Palette) {
        *self.palette.lock().unwrap() = palette;
    }

    /// The program in the foreground (`vim`, `cargo`), or the shell.
    pub fn foreground_process(&self) -> String {
        #[cfg(target_os = "macos")]
        if let Some(pid) = self.master.as_ref().and_then(|m| m.process_group_leader()) {
            let mut buf = [0u8; 256];
            let len = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if len > 0 {
                return String::from_utf8_lossy(&buf[..len as usize]).into_owned();
            }
        }
        self.shell_name.clone()
    }

    /// Whether a program other than the shell is running (closing would stop it).
    pub fn is_busy(&self) -> bool {
        // By process id: names can differ (macOS runs /bin/sh as bash).
        match (
            self.master.as_ref().and_then(|m| m.process_group_leader()),
            self.shell_pid,
        ) {
            (Some(leader), Some(shell)) => leader as u32 != shell,
            _ => self.foreground_process() != self.shell_name,
        }
    }

    pub fn has_exited(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
    }

    pub fn mode(&self) -> term::TermMode {
        *self.term.lock().mode()
    }

    /// The selected text, if any.
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|s| !s.is_empty())
    }

    /// The palette color for `index`, as answered to programs.
    pub fn palette_color(&self, index: usize) -> Option<Rgb> {
        self.palette.lock().unwrap().indexed(index)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use alacritty_terminal::index::{Column, Line};

    use super::*;

    fn screen_text(session: &Session) -> String {
        let term = session.term();
        let grid = term.grid();
        (0..grid.screen_lines() as i32)
            .map(|l| {
                (0..grid.columns())
                    .map(|c| grid[Line(l)][Column(c)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn runs_a_program_and_reads_its_output() {
        let mut options = SessionOptions::new(std::env::temp_dir());
        options.program = Some("/bin/sh".into());
        options.args = vec![
            "-c".into(),
            "printf 'hello \\033[31mred\\033[0m'; sleep 0.2".into(),
        ];
        let (mut session, _events) = Session::spawn(options, Palette::dark()).unwrap();
        let start = Instant::now();
        while !screen_text(&session).contains("hello red")
            && start.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            screen_text(&session).contains("hello red"),
            "{}",
            screen_text(&session)
        );
        // "red" is drawn in ANSI red.
        let term = session.term();
        let cell = &term.grid()[Line(0)][Column(6)];
        assert_eq!(cell.c, 'r');
        assert_eq!(
            cell.fg,
            alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Red
            )
        );
        drop(term);
        let start = Instant::now();
        while !session.has_exited() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(session.has_exited());
    }

    #[test]
    fn resizes_the_grid_and_the_pty() {
        let mut options = SessionOptions::new(std::env::temp_dir());
        options.program = Some("/bin/sh".into());
        options.args = vec!["-c".into(), "sleep 0.3; stty size".into()];
        let (session, _events) = Session::spawn(options, Palette::dark()).unwrap();
        session.resize(GridSize {
            columns: 100,
            rows: 30,
            cell_width: 8,
            cell_height: 16,
        });
        let start = Instant::now();
        while !screen_text(&session).contains("30 100") && start.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            screen_text(&session).contains("30 100"),
            "{}",
            screen_text(&session)
        );
        assert_eq!(session.term().grid().columns(), 100);
    }

    fn wait_ready(session: &Session) {
        let start = Instant::now();
        while !session.is_ready() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(session.is_ready(), "not ready:\n{}", session.text(None));
    }

    fn run(session: &Session, command: &str) -> RunResult {
        wait_ready(session);
        let mut receiver = session.run(command).unwrap();
        let start = Instant::now();
        loop {
            if let Some(result) = receiver.try_recv().unwrap() {
                return result;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out:\n{}",
                session.text(None)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn check_runs(session: &Session) {
        let result = run(session, "echo hello; printf ' 10%%\\r100%%\\n'; (exit 3)");
        assert_eq!(
            result,
            RunResult {
                exit_code: Some(3),
                output: "hello\n100%".into(),
                truncated: false
            }
        );
        assert_eq!(run(session, "true").exit_code, Some(0));
        assert_eq!(
            run(session, "cd /usr && pwd"),
            RunResult {
                exit_code: Some(0),
                output: "/usr".into(),
                truncated: false
            }
        );
        assert_eq!(session.cwd().as_deref(), Some(std::path::Path::new("/usr")));
        // Typed-ahead text at the prompt is cleared first.
        wait_ready(session);
        session.write(b"garbage");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(run(session, "echo ok").output, "ok");
        assert!(session.text(Some(40)).contains("hello"));
    }

    #[test]
    fn runs_commands_in_zsh_with_marks() {
        // An empty ZDOTDIR, so the user's own configuration doesn't matter here.
        let home =
            std::env::temp_dir().join(format!("gpui-terminal-test-zdot-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut options = SessionOptions::new(std::env::temp_dir());
        options.program = Some("/bin/zsh".into());
        options.env = vec![("ZDOTDIR".into(), home.to_string_lossy().into_owned())];
        let (session, _events) = Session::spawn(options, Palette::dark()).unwrap();
        check_runs(&session);
        assert!(session.has_shell_integration());
        assert_eq!(session.last_exit_code(), Some(0));
        // The command line shows as typed, not wrapped.
        assert!(!session.text(None).contains("6973"));
        // While a command runs, another is refused.
        let receiver = session.run("sleep 0.5").unwrap();
        assert_eq!(session.run("echo no").unwrap_err(), RunError::Busy);
        assert_eq!(
            futures::executor::block_on(receiver).unwrap().exit_code,
            Some(0)
        );
        // A line that doesn't parse ends without an exit code.
        let result = run(&session, "echo )");
        assert_eq!(result.exit_code, None);
        assert!(result.output.contains("parse error"), "{}", result.output);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn runs_commands_in_other_shells_with_a_wrapper() {
        let mut options = SessionOptions::new(std::env::temp_dir());
        options.program = Some("/bin/sh".into());
        let (session, _events) = Session::spawn(options, Palette::dark()).unwrap();
        check_runs(&session);
        assert!(!session.has_shell_integration());
        assert_eq!(session.last_exit_code(), Some(0));
    }

    /// With the user's own zsh configuration (prompt themes, plugins). Not run by
    /// default: it depends on this machine.
    #[test]
    #[ignore]
    fn runs_commands_in_the_users_zsh() {
        let (session, _events) =
            Session::spawn(SessionOptions::new(std::env::temp_dir()), Palette::dark()).unwrap();
        check_runs(&session);
        assert!(session.has_shell_integration());
    }
}
