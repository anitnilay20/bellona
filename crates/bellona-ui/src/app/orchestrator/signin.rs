//! Signing an agent in on another computer, over SSH, when the user asks.
//!
//! Bellona never copies a sign-in. It runs the agent's own sign-in for a computer without
//! a browser there (`login_args` in the provider registry: `codex login --device-auth`,
//! `claude auth login`), reads the link and the code it prints, opens the link in the
//! user's browser here, and shows the code (or takes the code the page gives back, for an
//! agent that asks for it to be pasted). The user approves in their own browser; the
//! sign-in stays on that computer.
//!
//! [`check`] asks the agent there whether it's signed in, with its own status command, so
//! a worker isn't sent to a computer it can't run on.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use chat_ui::chat_core::environment::shell_quote;
use onboarding_core::model::SignIn;
use onboarding_core::providers::{self, ProviderInfo};

use super::remote::RemoteRun;

/// How long a sign-in may wait for the user to approve it.
const GIVE_UP_AFTER: Duration = Duration::from_secs(15 * 60);

/// Who asked for a sign-in: the worker that couldn't run, to try again once it's done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ask {
    pub project: String,
    pub coordinator: String,
    pub quest: String,
    /// The worker's name and task id.
    pub worker: String,
    pub task: String,
    /// When the question it answers was asked, so its item keeps that place in the Inbox.
    pub since: i64,
    /// That question's Inbox item, which follows the sign-in in its place.
    pub need: String,
}

/// Where a sign-in is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    /// The page to approve it on.
    pub url: Option<String>,
    /// The code to enter on that page.
    pub code: Option<String>,
    /// The agent waits for the code the page shows to be pasted back.
    pub paste: bool,
    /// A code was pasted.
    pub pasted: bool,
    /// How it ended: signed in, or why not.
    pub done: Option<Result<(), String>>,
}

struct Session {
    ask: Ask,
    progress: Progress,
    /// What the sign-in printed, with terminal codes taken out.
    text: String,
    stdin: Option<ChildStdin>,
    child: Arc<Mutex<Option<Child>>>,
    opened: bool,
    /// Prompts its `enter_on` answered so far.
    entered: usize,
}

/// The machine's name and the agent's program name.
type Key = (String, String);

/// What each agent's status command last said on each computer.
fn checked() -> &'static Mutex<HashMap<Key, SignIn>> {
    static CHECKED: OnceLock<Mutex<HashMap<Key, SignIn>>> = OnceLock::new();
    CHECKED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What `agent`'s status command last said on `machine`, if it was asked.
pub(crate) fn known(machine: &str, agent: &str) -> Option<SignIn> {
    checked()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(machine.to_string(), binary(agent)))
        .copied()
}

/// How to reach the environment `name` (`target`: what `ssh` connects to), to check or
/// sign in its agents.
pub(crate) fn reach(name: &str, target: &str) -> RemoteRun {
    RemoteRun::new(name, target, "")
}

fn sessions() -> &'static Mutex<HashMap<Key, Session>> {
    static SESSIONS: OnceLock<Mutex<HashMap<Key, Session>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The program's own name (`/opt/homebrew/bin/codex` → `codex`): over SSH it's found on
/// the login shell's `PATH` there.
pub(crate) fn binary(program: &str) -> String {
    Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_string())
}

fn provider(program: &str) -> Option<&'static ProviderInfo> {
    providers::any_for_binary(&binary(program))
}

/// Whether Bellona can sign `program` in on another computer with one click.
pub(crate) fn can_sign_in(program: &str) -> bool {
    provider(program).is_some_and(|p| !p.login_args.is_empty())
}

/// `program args…` run by the login shell there (so it's on its `PATH`).
fn login_shell(program: &str, args: &[String]) -> String {
    let mut line = shell_quote(&binary(program));
    for a in args {
        line.push(' ');
        line.push_str(&shell_quote(a));
    }
    format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", shell_quote(&line))
}

/// Whether `program` is signed in on `r`'s computer, by its own status command. Unknown
/// when it has none, the computer can't be reached, or the answer says neither.
pub(crate) fn check(r: &RemoteRun, program: &str) -> SignIn {
    let state = ask_status(r, program);
    checked()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((r.name.clone(), binary(program)), state);
    state
}

fn ask_status(r: &RemoteRun, program: &str) -> SignIn {
    let Some(p) = provider(program).filter(|p| !p.status_args.is_empty()) else {
        return SignIn::Unknown;
    };
    let out = Command::new(&r.ssh)
        .args(chat_ui::chat_core::environment::ssh_args(
            &r.target,
            login_shell(program, &p.status_args),
        ))
        .stdin(Stdio::null())
        .output();
    let Ok(out) = out else {
        return SignIn::Unknown;
    };
    // `ssh` itself failed (can't connect): the run says why, not this.
    if out.status.code() == Some(255) {
        return SignIn::Unknown;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    onboarding_core::verify::sign_in_from(&text, p, out.status.success())
}

/// Every sign-in under way or just ended, with who asked.
pub(crate) fn all() -> Vec<(String, String, Ask, Progress)> {
    let mut all: Vec<_> = sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|((m, a), s)| (m.clone(), a.clone(), s.ask.clone(), s.progress.clone()))
        .collect();
    all.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    all
}

/// Where the sign-in of `agent` on `machine` is, if one was started.
pub(crate) fn progress(machine: &str, agent: &str) -> Option<Progress> {
    sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(machine.to_string(), binary(agent)))
        .map(|s| s.progress.clone())
}

/// What the sign-in of `agent` on `machine` was asked for.
pub(crate) fn ask(machine: &str, agent: &str) -> Option<Ask> {
    sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(machine.to_string(), binary(agent)))
        .map(|s| s.ask.clone())
}

/// Starts signing `program` in on `r`'s computer, for `ask`. `changed` runs (on another
/// thread) whenever there's more to show: the link and code, and the end. A sign-in
/// already under way there is kept, and its page opened again.
pub(crate) fn start(
    r: &RemoteRun,
    program: &str,
    ask: Ask,
    changed: Arc<dyn Fn(Progress) + Send + Sync>,
) -> anyhow::Result<()> {
    let p = provider(program)
        .filter(|p| !p.login_args.is_empty())
        .ok_or_else(|| anyhow!("Bellona can't sign {} in by itself.", binary(program)))?;
    let key = (r.name.clone(), binary(program));
    {
        let mut all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(s) = all.get_mut(&key)
            && s.progress.done.is_none()
        {
            s.ask = ask;
            if let Some(url) = &s.progress.url {
                open_in_browser(url);
            }
            return Ok(());
        }
    }
    // A terminal there: sign-ins print their prompts and read the pasted code from one.
    let mut child = Command::new(&r.ssh)
        .args([
            "-tt",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            &r.target,
            "--",
            &login_shell(program, &p.login_args),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("couldn't run {}: {e}", r.ssh.display()))?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let child = Arc::new(Mutex::new(Some(child)));
    let stdin = child
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|c| c.stdin.take());
    sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            key.clone(),
            Session {
                ask,
                progress: Progress::default(),
                text: String::new(),
                stdin,
                child: child.clone(),
                opened: false,
                entered: 0,
            },
        );
    changed(Progress::default());
    for stream in [
        stdout.map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        stderr.map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let (key, changed, enter_on) = (key.clone(), changed.clone(), p.enter_on.clone());
        std::thread::spawn(move || read(stream, &key, &enter_on, changed.as_ref()));
    }
    let (r, program) = (r.clone(), program.to_string());
    std::thread::spawn(move || wait(child, &key, &r, &program, changed.as_ref()));
    Ok(())
}

/// Reads what the sign-in prints, and shows the link and code as they come.
fn read(
    mut stream: Box<dyn std::io::Read + Send>,
    key: &Key,
    enter_on: &[String],
    changed: &(dyn Fn(Progress) + Send + Sync),
) {
    let mut buf = [0u8; 4096];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let (update, open) = {
            let mut all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
            let Some(s) = all.get_mut(key) else {
                return;
            };
            s.text
                .push_str(&strip_terminal_codes(&String::from_utf8_lossy(&buf[..n])));
            let before = s.progress.clone();
            s.progress.url = s.progress.url.take().or_else(|| find_url(&s.text));
            s.progress.code = s.progress.code.take().or_else(|| find_code(&s.text));
            s.progress.paste = s.progress.paste || wants_paste(&s.text);
            // "Press Enter to open the browser…": its default, so it goes on.
            let asked = prompts(&s.text, enter_on);
            if asked > s.entered {
                s.entered = asked;
                if let Some(stdin) = s.stdin.as_mut() {
                    let _ = stdin.write_all(b"\r").and_then(|()| stdin.flush());
                }
            }
            let open = match (&s.progress.url, s.opened) {
                (Some(url), false) => {
                    s.opened = true;
                    Some(url.clone())
                }
                _ => None,
            };
            ((s.progress != before).then(|| s.progress.clone()), open)
        };
        if let Some(url) = open {
            open_in_browser(&url);
        }
        if let Some(p) = update {
            changed(p);
        }
    }
}

/// Waits for the sign-in to end (or gives up), then asks the agent whether it worked.
fn wait(
    child: Arc<Mutex<Option<Child>>>,
    key: &Key,
    r: &RemoteRun,
    program: &str,
    changed: &(dyn Fn(Progress) + Send + Sync),
) {
    let started = Instant::now();
    let status = loop {
        std::thread::sleep(Duration::from_millis(300));
        let mut guard = child.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(c) = guard.as_mut() else {
            // Stopped by the user.
            return;
        };
        match c.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() > GIVE_UP_AFTER => {
                let _ = c.kill();
                let _ = c.wait();
                break None;
            }
            Ok(None) => {}
            Err(_) => break None,
        }
    };
    let done = match (status, check(r, program)) {
        (_, SignIn::SignedIn) => Ok(()),
        (Some(s), SignIn::Unknown) if s.success() => Ok(()),
        (None, _) => Err("it waited 15 minutes and wasn't approved".to_string()),
        _ => Err(reason(key)),
    };
    let update = {
        let mut all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
        let Some(s) = all.get_mut(key) else {
            return;
        };
        s.stdin = None;
        s.progress.done = Some(done);
        s.progress.clone()
    };
    changed(update);
}

/// Why a sign-in didn't work, in its own words: the last line it printed that isn't the
/// link or a prompt.
fn reason(key: &Key) -> String {
    let all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
    let text = all.get(key).map(|s| s.text.clone()).unwrap_or_default();
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.contains("https://") && !l.to_lowercase().contains("paste"))
        .map(|l| {
            l.chars()
                .take(200)
                .collect::<String>()
                .trim_end_matches('.')
                .to_string()
        })
        .unwrap_or_else(|| "it ended before it was approved".into())
}

/// Sends the code the sign-in page gave back to the sign-in waiting for it.
pub(crate) fn paste(machine: &str, agent: &str, code: &str) -> anyhow::Result<()> {
    let code = code.trim();
    if code.is_empty() {
        bail!("Paste the code the sign-in page shows.");
    }
    let mut all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
    let s = all
        .get_mut(&(machine.to_string(), binary(agent)))
        .filter(|s| s.progress.done.is_none())
        .ok_or_else(|| anyhow!("That sign-in isn't waiting any more."))?;
    let stdin = s
        .stdin
        .as_mut()
        .ok_or_else(|| anyhow!("That sign-in isn't waiting any more."))?;
    // A terminal's Enter.
    stdin.write_all(format!("{code}\r").as_bytes())?;
    stdin.flush()?;
    s.progress.pasted = true;
    Ok(())
}

/// Opens the page of a sign-in under way again.
pub(crate) fn reopen(machine: &str, agent: &str) {
    if let Some(url) = progress(machine, agent).and_then(|p| p.url) {
        open_in_browser(&url);
    }
}

/// Stops a sign-in under way; its item says the user stopped it, with what to do next.
pub(crate) fn cancel(machine: &str, agent: &str) {
    let mut all = sessions().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(s) = all.get_mut(&(machine.to_string(), binary(agent))) else {
        return;
    };
    if let Some(mut c) = s
        .child
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
    s.stdin = None;
    if s.progress.done.is_none() {
        s.progress.done = Some(Err("you stopped it".into()));
    }
}

/// Stops a sign-in, and forgets it.
pub(crate) fn stop(machine: &str, agent: &str) {
    let removed = sessions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(machine.to_string(), binary(agent)));
    if let Some(s) = removed
        && let Some(mut c) = s
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Where sign-in pages go once the app asks for them: `links::open`, which sends them to
/// the system's browser (providers turn embedded browsers away).
static PAGES: Mutex<Option<futures::channel::mpsc::UnboundedSender<String>>> = Mutex::new(None);

/// The sign-in pages to open, as they come; the app opens them in its browser panel.
pub(crate) fn pages() -> futures::channel::mpsc::UnboundedReceiver<String> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    *PAGES.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    rx
}

/// Opens an `https` page in the user's browser. `BELLONA_NO_BROWSER` keeps it shut (tests).
fn open_in_browser(url: &str) {
    if !url.starts_with("https://") || std::env::var_os("BELLONA_NO_BROWSER").is_some() {
        return;
    }
    // Through the app when it is running; else straight to the system's browser.
    let sent = PAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|tx| tx.unbounded_send(url.to_string()).is_ok());
    if sent {
        return;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// `text` without terminal colors, cursor moves and titles.
fn strip_terminal_codes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            // CSI: parameters, then a final letter.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The first `https://` link in `text`.
fn find_url(text: &str) -> Option<String> {
    let at = text.find("https://")?;
    let url: String = text[at..]
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect();
    let url = url.trim_end_matches(|c: char| ".,;:)]}>'\"".contains(c));
    (url.len() > "https://".len() + 3).then(|| url.to_string())
}

/// A one-time code on a line of its own, such as `ABCD-1234`.
fn find_code(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|w| {
            let parts: Vec<&str> = w.split('-').collect();
            parts.len() >= 2
                && parts.iter().all(|p| {
                    (3..=8).contains(&p.len())
                        && p.chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
                && w.chars().any(|c| c.is_ascii_uppercase())
        })
        .map(String::from)
}

/// How many of `enter_on`'s prompts `text` shows.
fn prompts(text: &str, enter_on: &[String]) -> usize {
    let lower = text.to_lowercase();
    enter_on
        .iter()
        .map(|p| lower.matches(&p.to_lowercase()).count())
        .sum()
}

/// The sign-in asks for the code the page shows to be pasted back.
fn wants_paste(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("paste") && lower.contains("code")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_device_code_sign_in() {
        let text = strip_terminal_codes(
            "\u{1b}[1mFollow these steps to sign in with ChatGPT:\u{1b}[0m\r\n\
             1. Open this link in your browser\r\n   \u{1b}[94mhttps://auth.example.com/codex/device\u{1b}[0m\r\n\
             2. Enter this one-time code (expires in 15 minutes)\r\n   \u{1b}[94mWXYZ-12AB\u{1b}[0m\r\n",
        );
        assert_eq!(
            find_url(&text).as_deref(),
            Some("https://auth.example.com/codex/device")
        );
        assert_eq!(find_code(&text).as_deref(), Some("WXYZ-12AB"));
        assert!(!wants_paste(&text));
    }

    #[test]
    fn reads_a_git_host_sign_in_and_answers_its_enter_prompt() {
        let text = strip_terminal_codes(
            "\u{1b}[0;33m!\u{1b}[0m First copy your one-time code: \u{1b}[0;1m1A2B-3C4D\u{1b}[0m\r\n\
             Press Enter to open https://github.com/login/device in your browser... ",
        );
        assert_eq!(
            find_url(&text).as_deref(),
            Some("https://github.com/login/device")
        );
        assert_eq!(find_code(&text).as_deref(), Some("1A2B-3C4D"));
        assert!(!wants_paste(&text));
        let gh = providers::any_for_binary("gh").expect("gh");
        assert_eq!(prompts(&text, &gh.enter_on), 1);
        assert_eq!(prompts("all done", &gh.enter_on), 0);
    }

    #[test]
    fn reads_a_paste_back_sign_in() {
        let text = strip_terminal_codes(
            "Browser didn't open? Use the url below to sign in:\n\n\
             https://login.example.com/oauth/authorize?code=true&state=x1.\n\n\
             \u{1b}]0;title\u{7}Paste code here if prompted > ",
        );
        assert_eq!(
            find_url(&text).as_deref(),
            Some("https://login.example.com/oauth/authorize?code=true&state=x1")
        );
        assert_eq!(find_code(&text), None);
        assert!(wants_paste(&text));
    }

    #[test]
    fn the_program_is_found_by_name_there() {
        assert_eq!(binary("/opt/homebrew/bin/codex"), "codex");
        assert!(can_sign_in("/usr/local/bin/codex"));
        assert!(can_sign_in("claude"));
        assert!(!can_sign_in("aider"));
        assert_eq!(
            login_shell(
                "/opt/homebrew/bin/codex",
                &["login".into(), "--device-auth".into()]
            ),
            "exec \"${SHELL:-/bin/sh}\" -lc 'codex login --device-auth'"
        );
    }

    /// The computer is a folder here: a fake `ssh` runs the command, and a fake `codex`
    /// signs in once a code is pasted.
    #[cfg(unix)]
    #[test]
    fn a_sign_in_shows_its_link_takes_the_code_and_checks_it_worked() {
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: set before any thread of this test reads it; tests don't open browsers.
        unsafe { std::env::set_var("BELLONA_NO_BROWSER", "1") };
        let root = std::env::temp_dir().join(format!("bellona-signin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exec = |path: &Path, body: &str| {
            std::fs::write(path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        exec(
            &root.join("ssh"),
            &format!(
                "#!/bin/sh\n\
                 while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2;; --) shift; break;; -*) shift;; *) shift;; esac; done\n\
                 export HOME='{root}' SHELL=/bin/sh PATH='{bin}':/usr/bin:/bin\n\
                 exec /bin/sh -c \"$*\"\n",
                root = root.display(),
                bin = bin.display()
            ),
        );
        exec(
            &bin.join("claude"),
            "#!/bin/sh\n\
             case \"$1 $2\" in\n\
             'auth status') if [ -f \"$HOME/signed-in\" ]; then echo '{\"loggedIn\": true}'; else echo '{\"loggedIn\": false}'; exit 1; fi;;\n\
             'auth login') echo 'Use the url below to sign in:'; echo 'https://login.example.com/oauth?x=1'; printf 'Paste code here if prompted > '; code=$(dd bs=1 count=10 2>/dev/null | tr -d '\\r'); [ \"$code\" = 'good-code' ] && touch \"$HOME/signed-in\" && echo 'Login successful.';;\n\
             esac\n",
        );
        let mut r = RemoteRun::new("devbox", "me@devbox", "~/shop");
        r.ssh = root.join("ssh");
        assert_eq!(check(&r, "/usr/local/bin/claude"), SignIn::NeedsSignIn);

        let seen = Arc::new(Mutex::new(Vec::<Progress>::new()));
        let log = seen.clone();
        start(
            &r,
            "claude",
            Ask::default(),
            Arc::new(move |p| log.lock().unwrap().push(p)),
        )
        .unwrap();
        let until = |what: &dyn Fn(&Progress) -> bool| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(10) {
                if progress("devbox", "claude").is_some_and(|p| what(&p)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out: {:?}", progress("devbox", "claude"));
        };
        until(&|p| p.url.is_some() && p.paste);
        assert_eq!(
            progress("devbox", "claude").unwrap().url.as_deref(),
            Some("https://login.example.com/oauth?x=1")
        );
        paste("devbox", "claude", "good-code").unwrap();
        until(&|p| p.done.is_some());
        assert_eq!(progress("devbox", "claude").unwrap().done, Some(Ok(())));
        assert_eq!(check(&r, "claude"), SignIn::SignedIn);
        assert!(seen.lock().unwrap().last().unwrap().done.is_some());
        stop("devbox", "claude");
        assert!(progress("devbox", "claude").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
