//! Knowing where commands start and end, so a host (or an agent) can run one and get its
//! exit code and output.
//!
//! zsh gets hooks, like other modern terminals do: the session points `ZDOTDIR` at a
//! directory holding a `.zshenv` that puts the user's `ZDOTDIR` back, sources their own
//! `.zshenv` and adds `precmd`/`preexec` hooks. The hooks print FinalTerm/OSC 133 marks:
//! `A` before each prompt, `C` when a command starts, `D;<exit code>` when it ends. The
//! user's own files run as usual, and the terminal ignores the marks on screen.
//!
//! Other shells get the command wrapped instead (`printf` a start mark, the command,
//! `printf` an end mark with `$?`), which works anywhere but shows in the terminal.

use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// The variable the zsh `.zshenv` reads the user's own `ZDOTDIR` from.
pub const SAVED_ZDOTDIR: &str = "GPUI_TERMINAL_ZDOTDIR";

const ZSHENV: &str = r#"# gpui-terminal shell integration. Puts your ZDOTDIR back, runs your .zshenv, then
# marks prompts and commands (OSC 133) so the terminal knows when commands end.
if [[ -n "${GPUI_TERMINAL_ZDOTDIR+x}" ]]; then
  ZDOTDIR="$GPUI_TERMINAL_ZDOTDIR"
  unset GPUI_TERMINAL_ZDOTDIR
else
  unset ZDOTDIR
fi
if [[ -r "${ZDOTDIR-$HOME}/.zshenv" ]]; then
  source "${ZDOTDIR-$HOME}/.zshenv"
fi
if [[ -o interactive ]]; then
  typeset -gi _gpui_term_ran=0
  _gpui_term_precmd() {
    local ret=$?
    if (( _gpui_term_ran )); then
      builtin printf '\e]133;D;%s\a' "$ret"
      _gpui_term_ran=0
    fi
    builtin printf '\e]133;A\a'
  }
  _gpui_term_preexec() {
    _gpui_term_ran=1
    builtin printf '\e]133;C\a'
  }
  typeset -ga precmd_functions preexec_functions
  precmd_functions=(_gpui_term_precmd ${precmd_functions:#_gpui_term_precmd})
  preexec_functions=(${preexec_functions:#_gpui_term_preexec} _gpui_term_preexec)
fi
"#;

/// The shells the session knows how to mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Zsh,
    Fish,
    /// bash, sh, dash, ksh…: anything that understands `$?`.
    Posix,
}

impl ShellKind {
    pub fn from_program(program: &str) -> Self {
        let name = Path::new(program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(program);
        let name = name.trim_start_matches('-');
        if name.starts_with("zsh") {
            Self::Zsh
        } else if name.starts_with("fish") {
            Self::Fish
        } else {
            Self::Posix
        }
    }

    /// `command` wrapped in start and end marks, for shells without hooks. The leading
    /// space keeps it out of history where the shell supports that.
    pub fn wrap(self, command: &str) -> String {
        let status = if self == Self::Fish { "$status" } else { "$?" };
        format!(
            " printf '\\033]6973;start\\007'; {command}; printf '\\033]6973;done;%s\\007' {status}"
        )
    }
}

/// The directory holding the zsh `.zshenv`, written once per process. `None` if it can't
/// be made private to this user (the integration is then skipped).
pub fn zsh_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| write_zsh_dir().ok()).as_deref()
}

fn write_zsh_dir() -> io::Result<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let dir = std::env::temp_dir()
        .join(format!("gpui-terminal-{uid}"))
        .join("zsh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        // The temp directory may be shared: refuse a directory someone else made.
        for path in [dir.parent().unwrap(), &dir] {
            let meta = std::fs::symlink_metadata(path)?;
            if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
                return Err(io::Error::other(
                    "the shell integration directory isn't private",
                ));
            }
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(".zshenv");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(ZSHENV) {
        let tmp = dir.join(format!(".zshenv.{}", std::process::id()));
        std::fs::write(&tmp, ZSHENV)?;
        std::fs::rename(&tmp, &file)?;
    }
    Ok(dir)
}

/// A mark in the shell's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A prompt is about to be drawn (OSC 133;A).
    Prompt,
    /// The command started (OSC 133;C).
    CommandStart,
    /// The command ended (OSC 133;D), with its exit code.
    CommandEnd(Option<i32>),
    /// The wrapped command started ([`ShellKind::wrap`]).
    WrapperStart,
    /// The wrapped command ended, with its exit code.
    WrapperEnd(Option<i32>),
}

/// Finds marks in output as it arrives, across reads.
#[derive(Default)]
pub struct MarkScanner {
    state: ScanState,
    osc: Vec<u8>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

/// OSC strings longer than this can't be ours, so they aren't kept.
const MAX_MARK: usize = 32;

impl MarkScanner {
    /// The marks in `bytes`, each with the offset just past its last byte.
    pub fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, Mark)> {
        let mut marks = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            self.state = match (self.state, b) {
                (ScanState::Ground, 0x1b) => ScanState::Escape,
                (ScanState::Ground, _) => ScanState::Ground,
                (ScanState::Escape, b']') => {
                    self.osc.clear();
                    ScanState::Osc
                }
                (ScanState::Escape, 0x1b) => ScanState::Escape,
                (ScanState::Escape, _) => ScanState::Ground,
                (ScanState::Osc | ScanState::OscEscape, 0x07) | (ScanState::OscEscape, b'\\') => {
                    if let Some(mark) = parse_mark(&self.osc) {
                        marks.push((i + 1, mark));
                    }
                    ScanState::Ground
                }
                (ScanState::Osc | ScanState::OscEscape, 0x18 | 0x1a) => ScanState::Ground,
                (ScanState::Osc, 0x1b) => ScanState::OscEscape,
                (ScanState::OscEscape, b']') => {
                    self.osc.clear();
                    ScanState::Osc
                }
                (ScanState::OscEscape, _) => ScanState::Escape,
                (ScanState::Osc, _) => {
                    if self.osc.len() <= MAX_MARK {
                        self.osc.push(b);
                    }
                    ScanState::Osc
                }
            };
        }
        marks
    }
}

fn parse_mark(osc: &[u8]) -> Option<Mark> {
    let text = std::str::from_utf8(osc).ok()?;
    let exit = |code: Option<&str>| code.and_then(|c| c.split(';').next()?.trim().parse().ok());
    if let Some(rest) = text.strip_prefix("133;") {
        let mut parts = rest.splitn(2, ';');
        match parts.next()? {
            "A" => Some(Mark::Prompt),
            "C" => Some(Mark::CommandStart),
            "D" => Some(Mark::CommandEnd(exit(parts.next()))),
            _ => None,
        }
    } else if let Some(rest) = text.strip_prefix("6973;") {
        match rest {
            "start" => Some(Mark::WrapperStart),
            _ => rest
                .strip_prefix("done")
                .map(|code| Mark::WrapperEnd(exit(code.strip_prefix(';')))),
        }
    } else {
        None
    }
}

/// Terminal output as plain text: escape sequences removed, carriage returns and
/// backspaces applied (so progress bars leave only their last state), lines trimmed.
pub fn plain_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<String> = Vec::new();
    let mut line: Vec<char> = Vec::new();
    let mut cursor = 0usize;
    let mut chars = text.chars().peekable();
    let put = |line: &mut Vec<char>, cursor: &mut usize, c: char| {
        if *cursor < line.len() {
            line[*cursor] = c;
        } else {
            line.push(c);
        }
        *cursor += 1;
    };
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: parameters, then a final byte. Erase-in-line is applied.
                Some('[') => {
                    let mut params = String::new();
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            if c == 'K' {
                                match params.as_str() {
                                    "" | "0" => line.truncate(cursor),
                                    "2" => {
                                        line.clear();
                                        cursor = 0;
                                    }
                                    _ => {}
                                }
                            }
                            break;
                        }
                        params.push(c);
                    }
                }
                // OSC, DCS, SOS, PM, APC: up to BEL or ST.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                // Intermediates, then a final byte (`ESC ( B`).
                Some(c) if ('\x20'..='\x2f').contains(&c) => {
                    while chars.next_if(|c| ('\x20'..='\x2f').contains(c)).is_some() {}
                    chars.next();
                }
                _ => {}
            },
            '\n' => {
                lines.push(line.drain(..).collect::<String>().trim_end().to_string());
                cursor = 0;
            }
            '\r' => cursor = 0,
            '\x08' => cursor = cursor.saturating_sub(1),
            '\t' => put(&mut line, &mut cursor, '\t'),
            c if c.is_control() => {}
            c => put(&mut line, &mut cursor, c),
        }
    }
    if !line.is_empty() {
        lines.push(line.into_iter().collect::<String>().trim_end().to_string());
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_marks_across_reads() {
        let mut scanner = MarkScanner::default();
        assert_eq!(scanner.scan(b"$ \x1b]133;"), vec![]);
        assert_eq!(
            scanner.scan(b"C\x07out\n\x1b]133;D;1"),
            vec![(2, Mark::CommandStart)]
        );
        assert_eq!(
            scanner.scan(b"7\x1b\\\x1b]133;A\x07"),
            vec![(3, Mark::CommandEnd(Some(17))), (11, Mark::Prompt)]
        );
        assert_eq!(
            scanner.scan(b"\x1b]6973;start\x07x\x1b]6973;done;0\x07"),
            vec![(13, Mark::WrapperStart), (28, Mark::WrapperEnd(Some(0)))]
        );
        // Other OSC strings (titles) aren't marks, however long.
        let title = format!("\x1b]0;{}\x07", "t".repeat(200));
        assert_eq!(scanner.scan(title.as_bytes()), vec![]);
        assert_eq!(
            scanner.scan(b"\x1b]133;D\x07"),
            vec![(8, Mark::CommandEnd(None))]
        );
    }

    #[test]
    fn plain_text_applies_carriage_returns_and_drops_escapes() {
        let raw = b"\x1b[32mok\x1b[0m\r\n 10%\r 50%\r100%\r\ndone\x1b]0;title\x07\r\nab\x08c\r\n\x1b(Bx\x1b[K\r\nlong line\rhi\x1b[K\n\n";
        assert_eq!(plain_text(raw), "ok\n100%\ndone\nac\nx\nhi");
    }

    #[test]
    fn shell_kinds() {
        assert_eq!(ShellKind::from_program("/bin/zsh"), ShellKind::Zsh);
        assert_eq!(ShellKind::from_program("-zsh"), ShellKind::Zsh);
        assert_eq!(
            ShellKind::from_program("/opt/homebrew/bin/fish"),
            ShellKind::Fish
        );
        assert_eq!(ShellKind::from_program("bash"), ShellKind::Posix);
        assert!(ShellKind::Fish.wrap("ls").ends_with("$status"));
    }
}
