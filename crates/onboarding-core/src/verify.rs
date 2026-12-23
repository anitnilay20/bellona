//! "Test connection": a local CLI's version and sign-in state, a remote CLI over SSH, an
//! HTTP API's `/models`, a protocol server's handshake. Bellona never signs in for the
//! user, and secrets are read at call time and never echoed.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::capabilities;
use crate::detect;
use crate::model::{
    AgentKind, AgentSpec, Dialect, EnvId, FailReason, RunsOn, SecretRef, SignIn, Verification,
    WarnReason,
};
use crate::path;
use crate::process;
use crate::providers::{self, ProviderInfo};

const LOCAL_TIMEOUT: Duration = Duration::from_secs(10);
const SSH_TIMEOUT: Duration = Duration::from_secs(15);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Where an SSH host is, from Settings › Environments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTarget {
    pub host: String,
    pub user: String,
    pub port: u16,
}

#[derive(Debug)]
pub enum HttpError {
    Offline,
    Other(String),
}

/// What a test needs from the host app: secrets, HTTP, SSH hosts, connectivity.
pub trait Host {
    /// The secret's value, read now; `None` if unset or missing.
    fn secret(&self, secret: &SecretRef) -> Option<String>;
    /// A GET; returns the status and body.
    fn http_get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<(u16, String), HttpError>;
    fn ssh_target(&self, env: &EnvId) -> Option<SshTarget>;
    fn online(&self) -> bool;
}

/// Progress, for the verify row and the activity panel on long tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyEvent {
    /// What's running now (`codex --version with the agent's PATH…`).
    Running(String),
}

/// Tests `spec`. Untestable combinations come back `Unverified`.
pub fn test(spec: &AgentSpec, host: &dyn Host, mut on: impl FnMut(VerifyEvent)) -> Verification {
    if !capabilities::testable(spec.kind, &spec.runs_on) {
        return Verification::Unverified;
    }
    let provider = spec.provider.as_deref().and_then(providers::get);
    match (spec.kind, &spec.runs_on) {
        (AgentKind::Cli, RunsOn::LocalMac) => {
            let cli = spec.cli.clone().unwrap_or_default();
            let provider = provider.or_else(|| providers::for_binary(&cli.binary));
            local_cli(&cli.binary, provider, &mut on)
        }
        (AgentKind::Cli, RunsOn::SshHost(env)) => {
            let cli = spec.cli.clone().unwrap_or_default();
            ssh_cli(&cli.binary, env, provider, host, &mut on)
        }
        (AgentKind::HttpApi, _) => match &spec.http {
            Some(http) => http_api(http, host, &mut on),
            None => failed_other("Fill in the base URL, model and secret first."),
        },
        (AgentKind::Protocol, RunsOn::LocalMac) => {
            let command = spec
                .protocol
                .as_ref()
                .map(|p| p.command.clone())
                .unwrap_or_default();
            protocol(&command, &mut on)
        }
        _ => Verification::Unverified,
    }
}

fn failed_other(detail: impl Into<String>) -> Verification {
    Verification::Failed {
        reason: FailReason::Other {
            detail: detail.into(),
        },
    }
}

fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(160)
        .collect()
}

/// `<binary> --version` with the agents' PATH, then the provider's sign-in status.
pub fn local_cli(
    binary: &str,
    provider: Option<&ProviderInfo>,
    on: &mut dyn FnMut(VerifyEvent),
) -> Verification {
    let Some(bin) = path::which(binary) else {
        return Verification::Failed {
            reason: FailReason::NotFound {
                looked_at: PathBuf::from(binary.trim()),
            },
        };
    };
    let args = provider
        .map(|p| p.version_args.clone())
        .unwrap_or_else(|| vec!["--version".into()]);
    on(VerifyEvent::Running(format!(
        "{} {} with the agent's PATH…",
        bin.file_name().and_then(|n| n.to_str()).unwrap_or(binary),
        args.join(" ")
    )));
    let mut cmd = Command::new(&bin);
    cmd.args(&args).env("PATH", path::agent_path());
    let out = match process::output(cmd, LOCAL_TIMEOUT) {
        Ok(out) => out,
        Err(e) => return failed_other(format!("Couldn't start {}: {e}", bin.display())),
    };
    match out.end {
        process::RunEnd::TimedOut => {
            return failed_other(format!(
                "{binary} didn't answer --version within {} s.",
                LOCAL_TIMEOUT.as_secs()
            ));
        }
        process::RunEnd::Exited { code } if code != Some(0) => {
            let why = first_line(&out.stderr);
            return failed_other(if why.is_empty() {
                format!("{binary} --version exited with {}.", code.unwrap_or(-1))
            } else {
                why
            });
        }
        _ => {}
    }
    let text = format!("{}\n{}", out.stdout, out.stderr);
    let version = detect::parse_version(&text).unwrap_or_else(|| {
        let line = first_line(&text);
        if line.is_empty() {
            "found".into()
        } else {
            line
        }
    });
    let sign_in = provider.map_or(SignIn::Unknown, |p| sign_in_of(&bin, p));
    match sign_in {
        SignIn::NeedsSignIn => Verification::Warn {
            reason: WarnReason::NotSignedIn {
                version,
                login_cmd: provider.map(|p| p.login_hint.clone()).unwrap_or_default(),
            },
        },
        _ => Verification::Ok {
            version,
            sign_in,
            detail: String::new(),
        },
    }
}

/// The provider's status command, if it has one. Signed-out text is checked first ("not
/// logged in" contains "logged in").
fn sign_in_of(bin: &std::path::Path, p: &ProviderInfo) -> SignIn {
    if p.status_args.is_empty() {
        return SignIn::Unknown;
    }
    let mut cmd = Command::new(bin);
    cmd.args(&p.status_args).env("PATH", path::agent_path());
    let Ok(out) = process::output(cmd, LOCAL_TIMEOUT) else {
        return SignIn::Unknown;
    };
    let text = format!("{}\n{}", out.stdout, out.stderr).to_lowercase();
    sign_in_from(&text, p, out.success())
}

/// The sign-in state the provider's status output shows (`text` lowercased). A CLI too old
/// for the status command, or not installed there, is "unknown", not signed out.
pub fn sign_in_from(text: &str, p: &ProviderInfo, success: bool) -> SignIn {
    let has = |m: &Option<String>| m.as_ref().is_some_and(|m| text.contains(&m.to_lowercase()));
    let unanswered = [
        "unknown command",
        "unknown option",
        "unrecognized",
        "command not found",
    ]
    .iter()
    .any(|m| text.contains(m));
    if has(&p.signed_out_marker) {
        SignIn::NeedsSignIn
    } else if has(&p.signed_in_marker) && success {
        SignIn::SignedIn
    } else if !success && p.signed_in_marker.is_some() && !unanswered {
        SignIn::NeedsSignIn
    } else {
        SignIn::Unknown
    }
}

fn ssh_cli(
    binary: &str,
    env: &EnvId,
    provider: Option<&ProviderInfo>,
    host: &dyn Host,
    on: &mut dyn FnMut(VerifyEvent),
) -> Verification {
    if !host.online() {
        return Verification::Failed {
            reason: FailReason::Offline,
        };
    }
    let Some(target) = host.ssh_target(env) else {
        return failed_other("That SSH host isn't in Settings › Environments any more.");
    };
    let args = provider
        .map(|p| p.version_args.join(" "))
        .unwrap_or_else(|| "--version".into());
    let dest = if target.user.is_empty() {
        target.host.clone()
    } else {
        format!("{}@{}", target.user, target.host)
    };
    on(VerifyEvent::Running(format!("ssh {dest} {binary} {args}…")));
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-p",
        &target.port.to_string(),
        &dest,
    ])
    .arg(format!("{binary} {args}"));
    let out = match process::output(cmd, SSH_TIMEOUT) {
        Ok(out) => out,
        Err(e) => return failed_other(format!("Couldn't start ssh: {e}")),
    };
    match out.end {
        process::RunEnd::Exited { code: Some(0) } => Verification::Ok {
            version: detect::parse_version(&out.stdout).unwrap_or_else(|| first_line(&out.stdout)),
            sign_in: SignIn::Unknown,
            detail: format!("on {dest}"),
        },
        process::RunEnd::Exited { code: Some(127) } => Verification::Failed {
            reason: FailReason::NotFound {
                looked_at: PathBuf::from(binary),
            },
        },
        process::RunEnd::Exited { code: Some(255) } => failed_other(format!(
            "Couldn't reach {dest}: {}",
            first_line(&out.stderr)
        )),
        process::RunEnd::TimedOut => failed_other(format!("{dest} didn't answer in time.")),
        _ => failed_other(first_line(&out.stderr)),
    }
}

/// The models URL for a base URL.
pub fn models_url(dialect: Dialect, base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match dialect {
        Dialect::Anthropic if !base.ends_with("/v1") => format!("{base}/v1/models"),
        _ => format!("{base}/models"),
    }
}

fn http_api(
    http: &crate::model::HttpCfg,
    host: &dyn Host,
    on: &mut dyn FnMut(VerifyEvent),
) -> Verification {
    if http.base_url.trim().is_empty() {
        return failed_other("Fill in the base URL first.");
    }
    if !host.online() {
        return Verification::Failed {
            reason: FailReason::Offline,
        };
    }
    let url = models_url(http.dialect, &http.base_url);
    on(VerifyEvent::Running(format!("GET {url}…")));
    let secret = host.secret(&http.secret).unwrap_or_default();
    let mut headers: Vec<(String, String)> = http.headers.clone();
    if !secret.is_empty() {
        match http.dialect {
            Dialect::Anthropic => {
                headers.push(("x-api-key".into(), secret.clone()));
                headers.push(("anthropic-version".into(), "2023-06-01".into()));
            }
            Dialect::OpenAiCompatible => {
                headers.push(("Authorization".into(), format!("Bearer {secret}")));
            }
        }
    }
    let started = Instant::now();
    match host.http_get(&url, &headers, HTTP_TIMEOUT) {
        Err(HttpError::Offline) => Verification::Failed {
            reason: FailReason::Offline,
        },
        Err(HttpError::Other(e)) => failed_other(e),
        Ok((status, body)) if (200..300).contains(&status) => {
            let ms = started.elapsed().as_millis();
            let count = serde_json::from_str::<Value>(&body).ok().and_then(|v| {
                v["data"]
                    .as_array()
                    .or(v["models"].as_array())
                    .map(Vec::len)
            });
            Verification::Ok {
                version: http.model.clone(),
                sign_in: SignIn::SignedIn,
                detail: match count {
                    Some(n) => format!("/models answered in {ms} ms · {n} models"),
                    None => format!("/models answered in {ms} ms"),
                },
            }
        }
        Ok((status, _)) => Verification::Failed {
            reason: FailReason::Http {
                status,
                hint: http_hint(status, &http.secret, secret.is_empty()),
            },
        },
    }
}

fn http_hint(status: u16, secret: &SecretRef, empty: bool) -> String {
    match (status, secret) {
        (401 | 403, SecretRef::EnvVar(name)) if empty => {
            format!("The env var {name} is empty in the shell Bellona was launched from.")
        }
        (401 | 403, SecretRef::Keychain(item)) if empty => {
            format!("The Keychain item {item} wasn't found.")
        }
        (401 | 403, _) => "The secret was refused. Check it's current for this base URL.".into(),
        (404, _) => "No /models here. Check the base URL (and the dialect).".into(),
        _ => format!("The server answered {status}."),
    }
}

/// Starts `command`, sends `initialize` over stdio, then lists its tools.
pub fn protocol(command: &str, on: &mut dyn FnMut(VerifyEvent)) -> Verification {
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        return failed_other("Fill in the command first.");
    };
    let Some(bin) = path::which(program) else {
        return Verification::Failed {
            reason: FailReason::NotFound {
                looked_at: PathBuf::from(program),
            },
        };
    };
    on(VerifyEvent::Running(format!(
        "{command} · protocol handshake…"
    )));
    let mut cmd = Command::new(&bin);
    cmd.args(words)
        .env("PATH", path::agent_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    process::own_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return failed_other(format!("Couldn't start {command}: {e}")),
    };
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        }
    });
    let mut send = |v: Value| {
        stdin
            .as_mut()
            .map(|s| writeln!(s, "{v}").and_then(|_| s.flush()).is_ok())
            .unwrap_or(false)
    };
    let wait = |id: i64| -> Option<Value> {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(v) if v["id"].as_i64() == Some(id) => return Some(v),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
        None
    };
    send(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "bellona", "version": env!("CARGO_PKG_VERSION") }
        }
    }));
    let result = match wait(1) {
        Some(v) if v.get("result").is_some() => {
            send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
            send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }));
            let tools = wait(2).and_then(|v| v["result"]["tools"].as_array().map(Vec::len));
            Verification::Ok {
                version: v["result"]["serverInfo"]["version"]
                    .as_str()
                    .map(|s| format!("v{}", s.trim_start_matches('v')))
                    .unwrap_or_else(|| "handshake ok".into()),
                sign_in: SignIn::Unknown,
                detail: match tools {
                    Some(n) => format!("handshake ok · {n} tools"),
                    None => "handshake ok".into(),
                },
            }
        }
        Some(v) => Verification::Failed {
            reason: FailReason::Handshake {
                detail: v["error"]["message"]
                    .as_str()
                    .unwrap_or("It answered initialize with an error.")
                    .to_string(),
            },
        },
        None => Verification::Failed {
            reason: FailReason::Handshake {
                detail: "The command exited or stayed silent before the handshake. Check it \
                         runs in Terminal over stdio."
                    .into(),
            },
        },
    };
    drop(stdin);
    #[cfg(unix)]
    {
        // SAFETY: the group we created for it.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// The verify row's text.
pub fn describe(v: &Verification, spec: &AgentSpec) -> String {
    let name = spec
        .cli
        .as_ref()
        .and_then(|c| {
            std::path::Path::new(&c.binary)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| spec.display_name.clone());
    match v {
        Verification::Unverified => "Not tested yet.".into(),
        Verification::Probing => "Testing…".into(),
        Verification::Ok {
            version,
            sign_in,
            detail,
        } => {
            if !detail.is_empty() && spec.kind != AgentKind::Cli {
                return detail.clone();
            }
            let sign = match sign_in {
                SignIn::SignedIn => "signed in".to_string(),
                SignIn::NeedsSignIn => "needs sign-in".to_string(),
                SignIn::Unknown => "sign-in state unknown until first run".to_string(),
            };
            let caps = capabilities::capabilities(
                spec.kind,
                &spec.runs_on,
                spec.provider.as_deref().and_then(providers::get),
            );
            let extra = if caps.review_only_hint() {
                " · review-only agent"
            } else if caps.has(crate::model::Capability::SandboxedOnMac) {
                " · worktree sandbox applies"
            } else {
                ""
            };
            let place = if detail.is_empty() {
                String::new()
            } else {
                format!(" · {detail}")
            };
            format!("{name} {version} · {sign}{extra}{place}")
        }
        Verification::Warn {
            reason: WarnReason::NotSignedIn { login_cmd, .. },
        } => format!(
            "Found, but not signed in. Run {login_cmd} in Terminal, then Re-test. Bellona \
             never signs in for you."
        ),
        Verification::Failed { reason } => match reason {
            FailReason::NotFound { looked_at } => format!(
                "Not found: \u{201c}{}\u{201d} is not on the PATH Bellona uses. Pick the binary, \
                 or add its folder to PATH and Re-test.",
                looked_at.display()
            ),
            FailReason::Http { status, hint } => format!("{status} from /models. {hint}"),
            FailReason::Handshake { detail } => detail.clone(),
            FailReason::Offline => {
                "Waiting for network: this check runs when you're back online.".into()
            }
            FailReason::Other { detail } => detail.clone(),
        },
    }
}

impl capabilities::CapabilitySet {
    /// Runs workers but can't chat: a review-only agent.
    fn review_only_hint(&self) -> bool {
        self.has(crate::model::Capability::RunWorkers) && !self.has(crate::model::Capability::Chat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HttpCfg;

    struct FakeHost {
        online: bool,
        secret: Option<String>,
        answer: (u16, String),
    }

    impl Host for FakeHost {
        fn secret(&self, _: &SecretRef) -> Option<String> {
            self.secret.clone()
        }
        fn http_get(
            &self,
            _: &str,
            headers: &[(String, String)],
            _: Duration,
        ) -> Result<(u16, String), HttpError> {
            // The secret goes in a header and nowhere else.
            if let Some(s) = &self.secret {
                assert!(headers.iter().any(|(_, v)| v.contains(s.as_str())));
            }
            Ok(self.answer.clone())
        }
        fn ssh_target(&self, _: &EnvId) -> Option<SshTarget> {
            None
        }
        fn online(&self) -> bool {
            self.online
        }
    }

    fn http_spec(secret: &str) -> AgentSpec {
        let mut spec = AgentSpec::new("a", "Team gateway", AgentKind::HttpApi);
        spec.http = Some(HttpCfg {
            dialect: Dialect::OpenAiCompatible,
            base_url: "https://gateway.example/v1".into(),
            model: "m".into(),
            secret: SecretRef::parse(secret).unwrap(),
            headers: Vec::new(),
        });
        spec
    }

    #[test]
    fn an_empty_env_var_explains_the_401() {
        let host = FakeHost {
            online: true,
            secret: None,
            answer: (401, String::new()),
        };
        let v = test(&http_spec("env:AGENT_API_KEY"), &host, |_| {});
        let Verification::Failed {
            reason: FailReason::Http { status, hint },
        } = &v
        else {
            panic!("{v:?}")
        };
        assert_eq!(*status, 401);
        assert!(hint.contains("AGENT_API_KEY is empty"));
    }

    #[test]
    fn models_are_counted_and_the_secret_is_not_echoed() {
        let host = FakeHost {
            online: true,
            secret: Some("sk-test-123".into()),
            answer: (200, r#"{"data":[{},{},{}]}"#.into()),
        };
        let spec = http_spec("env:AGENT_API_KEY");
        let v = test(&spec, &host, |_| {});
        assert!(v.is_ok());
        let text = describe(&v, &spec);
        assert!(text.contains("3 models"), "{text}");
        assert!(!text.contains("sk-test-123"));
    }

    #[test]
    fn offline_http_waits_for_network() {
        let host = FakeHost {
            online: false,
            secret: None,
            answer: (200, String::new()),
        };
        let v = test(&http_spec("env:X"), &host, |_| {});
        assert_eq!(
            v,
            Verification::Failed {
                reason: FailReason::Offline
            }
        );
    }

    #[test]
    fn a_missing_binary_is_not_found() {
        let mut spec = AgentSpec::new("a", "My agent", AgentKind::Cli);
        spec.cli.as_mut().unwrap().binary = "surely-not-a-real-agent-binary".into();
        let host = FakeHost {
            online: true,
            secret: None,
            answer: (200, String::new()),
        };
        let v = test(&spec, &host, |_| {});
        assert!(matches!(
            v,
            Verification::Failed {
                reason: FailReason::NotFound { .. }
            }
        ));
        assert!(describe(&v, &spec).contains("not on the PATH"));
    }

    #[test]
    fn untestable_combinations_stay_unverified() {
        let mut spec = AgentSpec::new("a", "x", AgentKind::Protocol);
        spec.runs_on = RunsOn::SshHost("h".into());
        let host = FakeHost {
            online: true,
            secret: None,
            answer: (200, String::new()),
        };
        assert_eq!(test(&spec, &host, |_| {}), Verification::Unverified);
    }

    #[test]
    fn sign_in_markers() {
        let codex = providers::get("codex").unwrap();
        assert_eq!(
            sign_in_from("logged in using chatgpt", codex, true),
            SignIn::SignedIn
        );
        assert_eq!(
            sign_in_from("not logged in", codex, false),
            SignIn::NeedsSignIn
        );
        let claude = providers::get("claude").unwrap();
        assert_eq!(
            sign_in_from("{\n  \"loggedin\": true,\n}", claude, true),
            SignIn::SignedIn
        );
        assert_eq!(
            sign_in_from("{\"loggedin\": false}", claude, false),
            SignIn::NeedsSignIn
        );
        assert_eq!(
            sign_in_from("error: unknown command 'auth'", claude, false),
            SignIn::Unknown
        );
        assert_eq!(
            sign_in_from("zsh: command not found: codex", codex, false),
            SignIn::Unknown
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_local_fake_cli_verifies_and_a_signed_out_one_warns() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fake-codex");
        std::fs::write(
            &bin,
            "#!/bin/sh\nif [ \"$1\" = login ]; then echo 'Not logged in'; exit 1; fi\necho 'codex-cli 0.48.0'\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut events = Vec::new();
        let plain = local_cli(bin.to_str().unwrap(), None, &mut |e| events.push(e));
        assert_eq!(
            plain,
            Verification::Ok {
                version: "v0.48.0".into(),
                sign_in: SignIn::Unknown,
                detail: String::new()
            }
        );
        assert!(!events.is_empty());
        let warned = local_cli(bin.to_str().unwrap(), providers::get("codex"), &mut |_| {});
        assert!(matches!(warned, Verification::Warn { .. }));
        assert!(warned.is_added() && !warned.is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_protocol_server_handshakes_and_lists_tools() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fake-mcp");
        std::fs::write(
            &bin,
            "#!/bin/sh\nread a\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"version\":\"1.0.0\"}}}'\nread b\nread c\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{},{}]}}'\nsleep 5\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let v = protocol(&format!("{} --stdio", bin.display()), &mut |_| {});
        assert_eq!(
            v,
            Verification::Ok {
                version: "v1.0.0".into(),
                sign_in: SignIn::Unknown,
                detail: "handshake ok · 2 tools".into()
            }
        );
    }
}
