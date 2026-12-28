//! Running a child with a timeout, a cancel switch, and its output line by line. Cancel
//! and timeouts kill the child's whole process group.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Set it to stop the run.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunEnd {
    Exited { code: Option<i32> },
    TimedOut,
    Cancelled,
}

#[derive(Debug)]
pub struct RunOutput {
    pub end: RunEnd,
    pub stdout: String,
    pub stderr: String,
}

impl RunOutput {
    pub fn success(&self) -> bool {
        self.end == RunEnd::Exited { code: Some(0) }
    }
}

/// Puts the child in its own process group, so a kill reaches what it started.
pub fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}

fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    {
        // SAFETY: signalling a process group we created; a stale id fails harmlessly.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

/// Which stream a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Runs `cmd` with no stdin, calling `on_line` for each stdout line as it comes, until it
/// exits, `timeout` passes, or `cancel` is set.
pub fn run(
    cmd: Command,
    timeout: Duration,
    cancel: &Cancel,
    mut on_line: impl FnMut(&str),
) -> std::io::Result<RunOutput> {
    run_streams(cmd, timeout, cancel, |stream, line| {
        if stream == Stream::Stdout {
            on_line(line);
        }
    })
}

/// [`run`], with stderr lines streamed too (agents print their progress there).
pub fn run_streams(
    mut cmd: Command,
    timeout: Duration,
    cancel: &Cancel,
    mut on_line: impl FnMut(Stream, &str),
) -> std::io::Result<RunOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    own_group(&mut cmd);
    let mut child = cmd.spawn()?;
    let (tx, rx) = mpsc::channel::<(Stream, String)>();
    let pipe = |out: Option<Box<dyn Read + Send>>, stream: Stream| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            if let Some(out) = out {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if tx.send((stream, line)).is_err() {
                        break;
                    }
                }
            }
        })
    };
    let readers = [
        pipe(
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
            Stream::Stdout,
        ),
        pipe(
            child
                .stderr
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
            Stream::Stderr,
        ),
    ];
    drop(tx);
    let started = Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut take = |(stream, line): (Stream, String), stdout: &mut String, stderr: &mut String| {
        on_line(stream, &line);
        let buf = match stream {
            Stream::Stdout => stdout,
            Stream::Stderr => stderr,
        };
        buf.push_str(&line);
        buf.push('\n');
    };
    let end = loop {
        while let Ok(item) = rx.try_recv() {
            take(item, &mut stdout, &mut stderr);
        }
        if cancel.is_cancelled() {
            kill_group(&mut child);
            let _ = child.wait();
            break RunEnd::Cancelled;
        }
        if let Some(status) = child.try_wait()? {
            break RunEnd::Exited {
                code: status.code(),
            };
        }
        if started.elapsed() >= timeout {
            kill_group(&mut child);
            let _ = child.wait();
            break RunEnd::TimedOut;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    for r in readers {
        let _ = r.join();
    }
    while let Ok(item) = rx.try_recv() {
        take(item, &mut stdout, &mut stderr);
    }
    Ok(RunOutput {
        end,
        stdout,
        stderr,
    })
}

/// [`run`] without streaming or a cancel switch.
pub fn output(cmd: Command, timeout: Duration) -> std::io::Result<RunOutput> {
    run(cmd, timeout, &Cancel::new(), |_| {})
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn streams_lines_and_reports_the_exit() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo one; echo two; exit 3"]);
        let mut lines = Vec::new();
        let out = run(cmd, Duration::from_secs(5), &Cancel::new(), |l| {
            lines.push(l.to_string())
        })
        .unwrap();
        assert_eq!(lines, ["one", "two"]);
        assert_eq!(out.end, RunEnd::Exited { code: Some(3) });
    }

    #[test]
    fn streams_stderr_too() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo out; echo err >&2"]);
        let mut lines = Vec::new();
        let out = run_streams(cmd, Duration::from_secs(5), &Cancel::new(), |s, l| {
            lines.push((s, l.to_string()))
        })
        .unwrap();
        assert!(lines.contains(&(Stream::Stdout, "out".into())));
        assert!(lines.contains(&(Stream::Stderr, "err".into())));
        assert_eq!(out.stderr, "err\n");
    }

    #[test]
    fn times_out() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 5"]);
        let out = output(cmd, Duration::from_millis(200)).unwrap();
        assert_eq!(out.end, RunEnd::TimedOut);
    }

    #[test]
    fn cancels() {
        let cancel = Cancel::new();
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c.cancel();
        });
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 5"]);
        let out = run(cmd, Duration::from_secs(5), &cancel, |_| {}).unwrap();
        assert_eq!(out.end, RunEnd::Cancelled);
    }
}
