//! Workers on another computer, over SSH.
//!
//! The worker's worktree stays on this computer: review, merge and the guards read it as
//! they do for any worker. Around the run:
//! - [`git_access`] checks, before anything else, that the host reaches the project's git
//!   host (`origin`) by itself: with its own keys, or with the git host's CLI signed in
//!   there (`git_hosts.toml`). If neither, the user is asked to sign that CLI in there.
//! - [`send`] clones the project there if it isn't yet, fetches it from the git host, then
//!   commits the worktree as it is (untracked files too, ignored ones not) without
//!   touching its branch or index and pushes only what the git host doesn't have (commits
//!   still only on this computer, uncommitted changes) into that clone. It checks it out
//!   there in a worktree of that clone. The agent runs in it.
//! - [`fetch`] commits what the agent changed there, fetches it, and applies the
//!   difference to the worktree here, as uncommitted changes like any worker's.
//! - [`clean`] removes the copy there.
//!
//! It needs key sign-in to the host (nothing can type a password), git there, and the
//! agent installed there. The clone there is at the same place under the home folder
//! (`~/code/shop` here is `~/code/shop` there). Bellona's MCP tools stay on this
//! computer, so the worker runs without them.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, anyhow, bail};
use chat_ui::chat_core::environment::{quote_dir, shell_quote, ssh_args};
use orchestrator_ui::orchestrator_core::model::{RunEnvironment, RunEnvironmentKind};

/// Who commits the snapshots (they never reach the project's history).
const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Bellona"),
    ("GIT_AUTHOR_EMAIL", "bellona@localhost"),
    ("GIT_COMMITTER_NAME", "Bellona"),
    ("GIT_COMMITTER_EMAIL", "bellona@localhost"),
];

/// Where a worker runs when it isn't on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteRun {
    /// The environment's name, as the user calls it.
    pub name: String,
    /// What `ssh` connects to (`user@host`, or a `Host` from `~/.ssh/config`).
    pub target: String,
    /// The project's clone there (`~/…` is under the home folder there).
    pub repo: String,
    /// The `ssh` program.
    pub ssh: PathBuf,
}

/// An environment from Bellona's settings, as the orchestrator sees it, and how to reach
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub env: RunEnvironment,
    /// For SSH, what `ssh` connects to (`user@host`, or a `Host` from `~/.ssh/config`).
    pub target: String,
}

/// The environments set up in Bellona's settings: names and kinds, and the SSH target.
pub(crate) fn places(settings: &bellona_core::settings::BellonaSettings) -> Vec<Place> {
    use bellona_core::settings::EnvironmentKind;
    settings
        .environments
        .iter()
        .filter_map(|e| {
            let (kind, target) = match &e.kind {
                EnvironmentKind::Local => (RunEnvironmentKind::Local, String::new()),
                EnvironmentKind::Ssh { host, user, .. } => {
                    let host = host.trim();
                    if host.is_empty() {
                        return None;
                    }
                    let target = match user.trim() {
                        "" => host.to_string(),
                        user => format!("{user}@{host}"),
                    };
                    (RunEnvironmentKind::Ssh, target)
                }
                EnvironmentKind::Cloud { .. } => (RunEnvironmentKind::Cloud, String::new()),
            };
            Some(Place {
                env: RunEnvironment {
                    id: e.id.to_string(),
                    name: e.name.trim().to_string(),
                    kind,
                },
                target,
            })
        })
        .collect()
}

/// The copy on the host, for one run.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    /// The worktree there, as an absolute path.
    pub dir: String,
    /// The commit it started from (the worktree here as it was).
    snapshot: String,
    /// The ref the commits travel on.
    refname: String,
}

impl RemoteRun {
    pub fn new(name: &str, target: &str, repo: &str) -> Self {
        Self {
            name: name.to_string(),
            target: target.to_string(),
            repo: repo.to_string(),
            ssh: chat_ui::chat_core::env::find_program("ssh").unwrap_or_else(|| "ssh".into()),
        }
    }

    /// Runs `script` there in the login shell; its stdout.
    pub(crate) fn run(&self, script: &str) -> anyhow::Result<String> {
        let remote = format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", shell_quote(script));
        let out = Command::new(&self.ssh)
            .args(ssh_args(&self.target, remote))
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("couldn't run {}", self.ssh.display()))?;
        if !out.status.success() {
            bail!("{}", last_line(&out.stderr, "it stopped"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The clone there as a git URL.
    fn url(&self) -> String {
        let path = match self.repo.strip_prefix('~') {
            Some(rest) => format!("/~{rest}"),
            None => self.repo.clone(),
        };
        format!("ssh://{}{path}", self.target)
    }

    /// Runs git here, in `dir`, talking to the host through the same `ssh`.
    fn git(&self, dir: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env(
                "GIT_SSH_COMMAND",
                format!(
                    "{} -o BatchMode=yes -o ConnectTimeout=15",
                    shell_quote(&self.ssh.to_string_lossy())
                ),
            )
            .envs(IDENTITY)
            .stdin(Stdio::null())
            .output()
            .context("couldn't run git")?;
        if !out.status.success() {
            bail!("{}", last_line(&out.stderr, "git stopped"));
        }
        Ok(out.stdout)
    }
}

fn last_line(bytes: &[u8], or: &str) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or(or)
        .to_string()
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// Whether the host reaches the project's git host by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// It does, with these `git -c …` settings (none, or the git host CLI's credentials).
    Ok(Vec<String>),
    /// It would once this CLI (`gh`) is signed in there.
    SignIn(String),
    /// It doesn't, and why, said for the user.
    Fail(String),
}

/// The project's `origin` here, if it has one.
pub(crate) fn origin(worktree: &Path) -> Option<String> {
    let out = Command::new("git")
        .current_dir(worktree)
        .args(["remote", "get-url", "origin"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let url = text(out.stdout);
    (out.status.success() && !url.is_empty()).then_some(url)
}

/// The host of a git URL: `https://github.com/a/b`, `ssh://git@github.com/a/b` and
/// `git@github.com:a/b` are all `github.com`. `None` for a path.
pub(crate) fn host_of(url: &str) -> Option<String> {
    let rest = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest,
        None if url.contains(':') && !url.starts_with('/') => url,
        None => return None,
    };
    let host = rest.split(['/', ':']).next()?;
    let host = host.rsplit('@').next()?.to_lowercase();
    (!host.is_empty()).then_some(host)
}

/// `git -c …` settings that fetch `host` over HTTPS with `helper`'s credentials, SSH
/// URLs included.
fn https_with(host: &str, helper: &str) -> Vec<String> {
    let https = format!("https://{host}/");
    vec![
        "-c".into(),
        "credential.helper=".into(),
        "-c".into(),
        format!("credential.helper={helper}"),
        "-c".into(),
        format!("url.{https}.insteadOf=git@{host}:"),
        "-c".into(),
        format!("url.{https}.insteadOf=ssh://git@{host}/"),
    ]
}

/// `git` there, never asking for anything, with `settings`.
fn git_there(settings: &[String], args: &str) -> String {
    let mut line = String::from(
        "GIT_TERMINAL_PROMPT=0 GIT_SSH_COMMAND='ssh -o BatchMode=yes -o ConnectTimeout=15' git",
    );
    for s in settings {
        line.push(' ');
        line.push_str(&shell_quote(s));
    }
    line.push(' ');
    line.push_str(args);
    line
}

/// Whether the host reaches `url` with `settings`; why not, if it doesn't.
fn reaches(r: &RemoteRun, url: &str, settings: &[String]) -> anyhow::Result<()> {
    r.run(&format!(
        "cd {repo} 2>/dev/null || cd; {git}",
        repo = quote_dir(&r.repo),
        git = git_there(
            settings,
            &format!("ls-remote -q {} HEAD >/dev/null", shell_quote(url))
        ),
    ))
    .map(|_| ())
}

/// Whether the host reaches the project's git host by itself (see [`Access`]).
/// `signed_in` asks whether a CLI is signed in there.
pub(crate) fn git_access(
    r: &RemoteRun,
    worktree: &Path,
    signed_in: impl Fn(&str) -> onboarding_core::model::SignIn,
) -> Access {
    use onboarding_core::model::SignIn;
    let Some(url) = origin(worktree) else {
        return Access::Ok(Vec::new());
    };
    let Some(host) = host_of(&url) else {
        return Access::Ok(Vec::new());
    };
    let plain = match reaches(r, &url, &[]) {
        Ok(()) => return Access::Ok(Vec::new()),
        Err(e) => e.to_string(),
    };
    let fail = |why: &str| {
        Access::Fail(format!(
            "{} can't reach {host} to get this project: {}. Give {} an SSH key that {host} \
             accepts{}, then try again.",
            r.name,
            why.trim_end_matches('.'),
            r.name,
            onboarding_core::providers::git_host(&host)
                .map(|p| format!(", or sign `{}` in there", p.binaries[0]))
                .unwrap_or_default()
        ))
    };
    let Some(cli) = onboarding_core::providers::git_host(&host) else {
        return fail(&plain);
    };
    let program = &cli.binaries[0];
    match signed_in(program) {
        SignIn::NeedsSignIn => Access::SignIn(program.clone()),
        SignIn::SignedIn => {
            let settings = cli
                .credential_helper
                .as_deref()
                .map(|h| https_with(&host, h))
                .unwrap_or_default();
            match reaches(r, &url, &settings) {
                Ok(()) => Access::Ok(settings),
                Err(e) => fail(&e.to_string()),
            }
        }
        _ => fail(&plain),
    }
}

/// Copies `worktree` to the host for the worker `task` (see the module docs). `settings`
/// come from [`git_access`].
pub(crate) fn send(
    r: &RemoteRun,
    worktree: &Path,
    task: &str,
    settings: &[String],
) -> anyhow::Result<Sent> {
    // The worktree as it is, in a commit of its own: a scratch index leaves its own alone.
    let index = std::env::temp_dir().join(format!("bellona-remote-{task}.index"));
    let _ = std::fs::remove_file(&index);
    let with_index = |args: &[&str]| -> anyhow::Result<String> {
        let out = Command::new("git")
            .current_dir(worktree)
            .args(args)
            .env("GIT_INDEX_FILE", &index)
            .envs(IDENTITY)
            .output()
            .context("couldn't run git")?;
        if !out.status.success() {
            bail!("{}", last_line(&out.stderr, "git stopped"));
        }
        Ok(text(out.stdout))
    };
    let snapshot = with_index(&["read-tree", "HEAD"])
        .and_then(|_| with_index(&["add", "-A"]))
        .and_then(|_| with_index(&["write-tree"]))
        .and_then(|tree| {
            with_index(&[
                "commit-tree",
                &tree,
                "-p",
                "HEAD",
                "-m",
                &format!("Bellona worker {task}"),
            ])
        });
    let _ = std::fs::remove_file(&index);
    let snapshot = snapshot.map_err(|e| anyhow!("Couldn't copy the worktree: {e}."))?;

    // The project's clone there: made from the git host if it has none, and brought up to
    // date from it, so only what the git host doesn't have goes over SSH.
    if let Some(url) = origin(worktree) {
        let clone = format!(
            "if ! {{ cd {repo} 2>/dev/null && git rev-parse --is-inside-work-tree >/dev/null 2>&1; }}; then \
             mkdir -p \"$(dirname {repo})\" && {clone}; fi && cd {repo} && {fetch}",
            repo = quote_dir(&r.repo),
            clone = git_there(
                settings,
                &format!("clone -q {} {}", shell_quote(&url), quote_dir(&r.repo))
            ),
            fetch = git_there(
                settings,
                &format!(
                    "fetch -q --no-tags {} '+refs/heads/*:refs/remotes/bellona-origin/*'",
                    shell_quote(&url)
                )
            ),
        );
        if let Err(e) = r.run(&clone) {
            tracing::warn!(machine = %r.name, "couldn't get the project from its git host: {e}");
        }
    }
    // The host, and the project's clone there.
    let check = format!(
        "echo \"$HOME\"; cd {} 2>/dev/null && git rev-parse --is-inside-work-tree >/dev/null 2>&1 && echo ok; exit 0",
        quote_dir(&r.repo)
    );
    let said = r
        .run(&check)
        .map_err(|e| anyhow!("Couldn't reach {} over SSH: {e}.", r.name))?;
    let mut lines = said.lines().map(str::trim).filter(|l| !l.is_empty());
    let home = lines.next().unwrap_or_default().to_string();
    if lines.next() != Some("ok") || home.is_empty() {
        bail!(
            "{} has no clone of this project at {}. Clone it there first, then send the task again.",
            r.name,
            r.repo
        );
    }

    let refname = format!("refs/bellona/{task}");
    r.git(
        worktree,
        &[
            "push",
            "--force",
            "--no-verify",
            "--quiet",
            &r.url(),
            &format!("{snapshot}:{refname}"),
        ],
    )
    .map_err(|e| anyhow!("Couldn't send the files to {}: {e}.", r.name))?;

    let dir = format!("{}/.bellona/worktrees/{task}", home.trim_end_matches('/'));
    let parent = format!("{}/.bellona/worktrees", home.trim_end_matches('/'));
    r.run(&format!(
        "cd {repo} && {{ git worktree remove --force {d} >/dev/null 2>&1; git worktree prune; \
         mkdir -p {p} && git worktree add --detach {d} {refname} >/dev/null; }}",
        repo = quote_dir(&r.repo),
        d = shell_quote(&dir),
        p = shell_quote(&parent),
    ))
    .map_err(|e| anyhow!("Couldn't make a worktree on {}: {e}.", r.name))?;
    Ok(Sent {
        dir,
        snapshot,
        refname,
    })
}

/// Brings what the agent changed on the host back into `worktree`. Whether anything
/// changed.
pub(crate) fn fetch(r: &RemoteRun, worktree: &Path, sent: &Sent) -> anyhow::Result<bool> {
    r.run(&format!(
        "cd {d} && git add -A && git -c user.name=Bellona -c user.email=bellona@localhost \
         commit -q --no-verify --allow-empty -m 'Bellona worker' && git update-ref {refname} HEAD",
        d = shell_quote(&sent.dir),
        refname = sent.refname,
    ))
    .map_err(|e| anyhow!("Couldn't collect the changes on {}: {e}.", r.name))?;
    r.git(
        worktree,
        &["fetch", "--no-tags", "--quiet", &r.url(), &sent.refname],
    )
    .map_err(|e| anyhow!("Couldn't fetch the changes from {}: {e}.", r.name))?;
    let done = text(r.git(worktree, &["rev-parse", "FETCH_HEAD"])?);
    let diff = r.git(worktree, &["diff", "--binary", &sent.snapshot, &done])?;
    if diff.is_empty() {
        return Ok(false);
    }
    let mut apply = Command::new("git")
        .current_dir(worktree)
        .args(["apply", "--binary", "--whitespace=nowarn", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("couldn't run git apply")?;
    if let Some(mut stdin) = apply.stdin.take() {
        stdin.write_all(&diff)?;
    }
    let out = apply.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "The changes from {} didn't apply here: {}.",
            r.name,
            last_line(&out.stderr, "git apply stopped")
        );
    }
    Ok(true)
}

/// Removes the copy on the host. Best effort: a copy left behind does no harm.
pub(crate) fn clean(r: &RemoteRun, sent: &Sent) {
    let _ = r.run(&format!(
        "cd {repo} && git worktree remove --force {d}; git update-ref -d {refname}",
        repo = quote_dir(&r.repo),
        d = shell_quote(&sent.dir),
        refname = sent.refname,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .envs(IDENTITY)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        text(out.stdout)
    }

    /// The host is a folder here: a fake `ssh` runs the command with `HOME` set to it.
    #[cfg(unix)]
    #[test]
    fn a_worktree_goes_to_the_host_and_its_changes_come_back() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("bellona-remote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (here, home) = (root.join("here"), root.join("home"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        git(&here, &["init", "-q", "-b", "main"]);
        std::fs::write(here.join("a.txt"), "one\n").unwrap();
        std::fs::write(here.join("gone.txt"), "bye\n").unwrap();
        git(&here, &["add", "-A"]);
        git(&here, &["commit", "-qm", "start"]);
        git(&home, &["clone", "-q", here.to_str().unwrap(), "shop"]);
        // Not yet committed here: it goes too.
        std::fs::write(here.join("new.txt"), "draft\n").unwrap();

        let ssh = root.join("ssh");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\n\
                 while [ $# -gt 0 ]; do case \"$1\" in -o|-p|-i) shift 2;; -T|--) shift;; -*) shift;; *) break;; esac; done\n\
                 shift; [ \"$1\" = -- ] && shift\n\
                 export HOME='{}' SHELL=/bin/bash\n\
                 cd \"$HOME\" && exec /bin/sh -c \"$*\"\n",
                home.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut r = RemoteRun::new("devbox", "me@devbox", "~/shop");
        r.ssh = ssh;

        let sent = send(&r, &here, "t1", &[]).unwrap();
        let there = PathBuf::from(&sent.dir);
        assert!(there.starts_with(&home));
        assert_eq!(
            std::fs::read_to_string(there.join("new.txt")).unwrap(),
            "draft\n"
        );

        // The agent's work there.
        std::fs::write(there.join("a.txt"), "two\n").unwrap();
        std::fs::remove_file(there.join("gone.txt")).unwrap();
        std::fs::write(there.join("b.txt"), "added\n").unwrap();
        assert!(fetch(&r, &here, &sent).unwrap());
        assert_eq!(
            std::fs::read_to_string(here.join("a.txt")).unwrap(),
            "two\n"
        );
        assert_eq!(
            std::fs::read_to_string(here.join("b.txt")).unwrap(),
            "added\n"
        );
        assert!(!here.join("gone.txt").exists());
        // Uncommitted, like any worker's changes.
        assert_eq!(git(&here, &["rev-list", "--count", "HEAD"]), "1");

        clean(&r, &sent);
        assert!(!there.exists());

        let mut missing = r.clone();
        missing.repo = "~/nowhere".into();
        let e = send(&missing, &here, "t2", &[]).unwrap_err().to_string();
        assert!(
            e.contains("has no clone of this project at ~/nowhere"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_git_host_is_found_in_any_url() {
        for url in [
            "https://github.com/acme/shop.git",
            "ssh://git@github.com/acme/shop.git",
            "git@GitHub.com:acme/shop.git",
            "https://user@github.com/acme/shop",
        ] {
            assert_eq!(host_of(url).as_deref(), Some("github.com"), "{url}");
        }
        assert_eq!(host_of("/srv/git/shop.git"), None);
        assert_eq!(host_of("file:///srv/git/shop.git"), None);
        let settings = https_with("github.com", "!gh auth git-credential");
        assert!(settings.contains(&"url.https://github.com/.insteadOf=git@github.com:".into()));
        assert!(git_there(&settings, "fetch").starts_with("GIT_TERMINAL_PROMPT=0 "));
    }
}
