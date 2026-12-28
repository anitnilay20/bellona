//! `check_machine`: whether an SSH machine is ready for Bots, before one runs there. It
//! only reads: it connects with SSH keys, looks for git and the agent, asks the agent's
//! own status command whether it's signed in, and tries to reach the project's git host
//! the way a Bot's run would. The report says what's missing and who can fix it; the
//! Mate decides what to do (try a fix, ask up, or run the Bot here).

use orchestrator_ui::orchestrator_core::agent::Caller;
use orchestrator_ui::orchestrator_core::model::RunEnvironmentKind;

use super::remote::{Access, RemoteRun};
use super::*;

/// One thing checked on the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    /// What was checked, in words.
    pub what: String,
    /// Yes, no, or couldn't tell.
    pub ok: Option<bool>,
    /// What was found, said for the Mate (never command output beyond an error line).
    pub found: String,
    /// Who can fix it and how, when it isn't ready.
    pub fix: Option<String>,
}

impl Check {
    fn new(what: impl Into<String>, ok: Option<bool>, found: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            ok,
            found: found.into(),
            fix: None,
        }
    }

    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

/// Checks `r` for Bots running `program` on the project at `root`. Stops after the
/// first check when the machine can't be reached.
pub(crate) fn checks(r: &RemoteRun, root: &Path, program: &str) -> Vec<Check> {
    let mut out = Vec::new();
    let program = super::signin::binary(program);
    if let Err(e) = r.run("true") {
        out.push(
            Check::new("Connects over SSH with keys", Some(false), e.to_string()).fix(format!(
                "The user: give {} an SSH key it accepts, or fix its Host in ~/.ssh/config. \
                 Bellona never types passwords.",
                r.name
            )),
        );
        return out;
    }
    out.push(Check::new("Connects over SSH with keys", Some(true), "yes"));
    let has = |cmd: &str| {
        r.run(&format!(
            "command -v {} >/dev/null && echo yes",
            shell_word(cmd)
        ))
        .is_ok_and(|o| o.trim() == "yes")
    };
    out.push(if has("git") {
        Check::new("git", Some(true), "installed")
    } else {
        Check::new("git", Some(false), "not installed")
            .fix(format!("The user: install git on {}.", r.name))
    });
    let installed = has(&program);
    out.push(if installed {
        Check::new(format!("{program} (the agent)"), Some(true), "installed")
    } else {
        Check::new(
            format!("{program} (the agent)"),
            Some(false),
            "not installed",
        )
        .fix(format!(
            "The user: install {program} on {}, or run the Bot on this computer.",
            r.name
        ))
    });
    if installed {
        use onboarding_core::model::SignIn;
        out.push(match super::signin::check(r, &program) {
            SignIn::SignedIn => Check::new(format!("{program} signed in"), Some(true), "yes"),
            SignIn::NeedsSignIn => Check::new(format!("{program} signed in"), Some(false), "no")
                .fix(format!(
                    "The user: sign {program} in on {} (start the Bot and Bellona offers \
                     its own sign-in in the Inbox, or ask_up).",
                    r.name
                )),
            _ => Check::new(
                format!("{program} signed in"),
                None,
                "couldn't tell (it has no status command Bellona knows)",
            ),
        });
    }
    let host = super::remote::origin(root)
        .and_then(|url| super::remote::host_of(&url))
        .unwrap_or_else(|| "its git host".into());
    out.push(
        match super::remote::git_access(r, root, |cli| super::signin::check(r, cli)) {
            Access::Ok(settings) if settings.is_empty() => {
                Check::new(format!("Gets the project from {host}"), Some(true), "yes")
            }
            Access::Ok(_) => Check::new(
                format!("Gets the project from {host}"),
                Some(true),
                "yes, through the git host's CLI signed in there",
            ),
            Access::SignIn(cli) => {
                Check::new(format!("Gets the project from {host}"), Some(false), "no").fix(format!(
                    "The user: sign `{cli}` in on {} (then Bellona uses it for git), or \
                         give it an SSH key {host} accepts.",
                    r.name
                ))
            }
            Access::Fail(why) => Check::new(
                format!("Gets the project from {host}"),
                Some(false),
                why.clone(),
            )
            .fix("The user: see what it says. Bellona can't fix keys or accounts."),
        },
    );
    let cloned = r
        .run(&format!(
            "test -d {}/.git && echo yes",
            chat_ui::chat_core::environment::quote_dir(&r.repo)
        ))
        .is_ok_and(|o| o.trim() == "yes");
    out.push(Check::new(
        format!("Project clone at {}", r.repo),
        Some(true),
        if cloned {
            "there"
        } else {
            "not yet: the first Bot clones it"
        },
    ));
    out
}

/// A command name as one shell word (names only: letters, digits, `-`, `_`, `.`, `/`).
fn shell_word(cmd: &str) -> String {
    cmd.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_./".contains(*c))
        .collect()
}

/// The report the Mate reads.
pub(crate) fn report(machine: &str, checks: &[Check]) -> String {
    let mut text = format!("{machine}, checked over SSH:\n");
    for c in checks {
        let mark = match c.ok {
            Some(true) => "ok",
            Some(false) => "MISSING",
            None => "unknown",
        };
        text.push_str(&format!("- [{mark}] {}: {}\n", c.what, c.found));
    }
    let missing: Vec<&Check> = checks.iter().filter(|c| c.ok == Some(false)).collect();
    if missing.is_empty() {
        text.push_str("\nReady for Bots.");
    } else {
        text.push_str("\nNot ready. What fixes it:\n");
        for c in missing {
            if let Some(fix) = &c.fix {
                text.push_str(&format!("- {}: {fix}\n", c.what));
            }
        }
        text.push_str(
            "Only the user can do these: ask_up (or ask_user when your settings say to), or \
             start the Bot on this computer instead.",
        );
    }
    text
}

impl CoreRuntime {
    /// `check_machine`: how ready SSH `machine` is for `caller`'s Bots running `agent`.
    pub(super) fn check_machine_for(
        &self,
        caller: &Caller,
        machine: &str,
        agent: Option<&str>,
    ) -> anyhow::Result<String> {
        let (env, program, project) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let env = s
                .environments
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(machine.trim()) || e.id == machine)
                .cloned()
                .ok_or_else(|| {
                    anyhow!("There's no machine called {machine}. list_environments shows them.")
                })?;
            let project = match &caller.coordinator {
                Some(mate) => self.index().project_of(mate),
                None => caller.project_in(&s),
            }
            .ok_or_else(|| anyhow!("Bellona couldn't tell which project this is for."))?;
            // The named agent, else the Mate's (its account's agent), else Claude Code.
            let program = agent.map(str::to_string).or_else(|| {
                let c = s.coordinator(caller.coordinator.as_deref()?)?;
                Some(
                    s.account(&c.agent)
                        .map_or_else(|| c.agent.clone(), |a| a.agent.clone()),
                )
            });
            (env, program.unwrap_or_else(|| "claude".into()), project)
        };
        if env.kind == RunEnvironmentKind::Local {
            return Ok(format!("{} is this computer: always ready.", env.name));
        }
        let r = self
            .place_for(&project, &env)?
            .ok_or_else(|| anyhow!("{} isn't an SSH machine.", env.name))?;
        let root = self.project_root(&project)?;
        Ok(report(&env.name, &checks(&r, &root, &program)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn exec(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A stand-in `ssh` that runs the command here, with `bin` first on the PATH.
    fn fake_ssh(root: &Path, bin: &Path) -> PathBuf {
        let ssh = root.join("ssh");
        exec(
            &ssh,
            &format!(
                "#!/bin/sh\n\
                 while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2;; --) shift; break;; -*) shift;; *) shift;; esac; done\n\
                 export HOME='{root}' SHELL=/bin/sh PATH='{bin}':/usr/bin:/bin\n\
                 exec /bin/sh -c \"$*\"\n",
                root = root.display(),
                bin = bin.display()
            ),
        );
        ssh
    }

    #[test]
    fn a_machine_reports_what_bots_need() {
        let root = std::env::temp_dir().join(format!("bellona-machine-{}", uuid::Uuid::new_v4()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let project = root.join("shop");
        std::fs::create_dir_all(&project).unwrap();
        let mut r = RemoteRun::new("devbox", "me@devbox", "~/shop");
        r.ssh = fake_ssh(&root, &bin);

        // No agent there: not ready, and the report says who fixes it.
        let found = checks(&r, &project, "claude");
        let text = report("devbox", &found);
        assert!(text.contains("[ok] Connects over SSH with keys"), "{text}");
        assert!(
            text.contains("[MISSING] claude (the agent): not installed"),
            "{text}"
        );
        assert!(text.contains("Not ready.") && text.contains("install claude on devbox"));
        assert!(text.contains("not yet: the first Bot clones it"));

        // Installed and signed in, the clone there: ready.
        exec(
            &bin.join("claude"),
            "#!/bin/sh\ncase \"$1 $2\" in 'auth status') echo '{\"loggedIn\": true}';; esac\n",
        );
        std::fs::create_dir_all(root.join("shop").join(".git")).unwrap();
        let text = report("devbox", &checks(&r, &project, "claude"));
        assert!(text.contains("[ok] claude signed in: yes"), "{text}");
        assert!(text.contains("Project clone at ~/shop: there"), "{text}");
        assert!(text.ends_with("Ready for Bots."), "{text}");

        // Can't connect: one line, and nothing else is tried.
        r.ssh = root.join("no-ssh");
        let found = checks(&r, &project, "claude");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ok, Some(false));
        let _ = std::fs::remove_dir_all(&root);
    }
}
