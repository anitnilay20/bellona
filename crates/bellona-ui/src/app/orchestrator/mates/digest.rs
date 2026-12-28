//! Bots' reports, gathered per Mate and handed to it now and then in one turn, so a Mate
//! hears how its work goes without a turn for every line. The Mate decides what to do
//! with them: post where each task stands, steer a Bot, or ask the user.

use std::collections::HashSet;
use std::time::Duration;

use super::*;

/// How often Mates hear what their Bots reported.
const EVERY: Duration = Duration::from_secs(120);
/// How long a running Bot can go without a report before its Mate hears it's quiet.
const QUIET_AFTER: UnixSecs = 600;

/// A Mate: its project and id.
type MateKey = (ProjectId, String);

/// What each Mate hasn't heard yet.
#[derive(Default)]
pub(crate) struct Digests {
    /// Bots' report lines, per Mate, since it last heard.
    reports: HashMap<MateKey, Vec<String>>,
    /// Mates on a turn about their reports; the next ones wait for it.
    busy: HashSet<MateKey>,
    /// Bots already noted quiet: Mate, Bot and the last activity they went quiet after.
    quiet: HashSet<(String, String, UnixSecs)>,
    /// Wakes the background pump when new Bot progress/checks arrive or a Mate frees up.
    notify: Arc<tokio::sync::Notify>,
    /// Whether the pump runs.
    started: bool,
}

impl Digests {
    /// Notes what `events`, from `project`'s engine, say its Bots reported.
    pub(crate) fn note(&mut self, project: &str, events: &[Event]) {
        let mut added = false;
        for event in events {
            let Event::WorkerReported {
                coordinator,
                worker,
                progress,
                checks,
                ..
            } = event
            else {
                continue;
            };
            let line = match (progress, checks) {
                (Some(p), _) => format!("{worker}: {p}"),
                (None, Some(c)) => format!(
                    "{worker}: checks {}: {}",
                    if c.passed { "passed" } else { "failed" },
                    c.summary
                ),
                (None, None) => continue,
            };
            self.reports
                .entry((project.to_string(), coordinator.clone()))
                .or_default()
                .push(line);
            added = true;
        }
        if added {
            self.notify.notify_one();
        }
    }
}

impl CoreRuntime {
    /// Hands Mates their Bots' reports on event wakeups (coalesced over 2 s, plus a
    /// periodic quiet-Bot check every [`EVERY`]), for as long as the runtime lives.
    pub(in crate::app::orchestrator) fn start_digests(self: &Arc<Self>) {
        let Some(tokio) = self.tokio else { return };
        let notify = {
            let mut d = self.digests.lock().unwrap_or_else(PoisonError::into_inner);
            if d.started {
                return;
            }
            d.started = true;
            d.notify.clone()
        };
        let me = Arc::downgrade(self);
        tokio.spawn(async move {
            let mut tick = tokio::time::interval(EVERY);
            tick.tick().await;
            // Wakeups gather for a moment, and passes are at least MIN_GAP apart: a busy
            // Bot can't turn every line it says into an agent turn.
            const MIN_GAP: Duration = Duration::from_secs(20);
            let mut last = tokio::time::Instant::now();
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = notify.notified() => {
                        let gap = MIN_GAP.saturating_sub(last.elapsed()).max(Duration::from_secs(2));
                        tokio::time::sleep(gap).await;
                    }
                }
                last = tokio::time::Instant::now();
                let Some(runtime) = me.upgrade() else { break };
                runtime.hand_out_reports(now());
            }
        });
    }

    /// Wakes each Mate with news from its Bots (reports, or Bots gone quiet) that isn't
    /// already on a turn about them. Returns the Mates woken.
    pub(in crate::app::orchestrator) fn hand_out_reports(&self, now: UnixSecs) -> Vec<MateKey> {
        let quiet = self.quiet_bots(now);
        let news: Vec<(MateKey, Vec<String>, Vec<String>)> = {
            let mut d = self.digests.lock().unwrap_or_else(PoisonError::into_inner);
            let mut mates: Vec<MateKey> = d.reports.keys().cloned().collect();
            for (key, _, _) in &quiet {
                if !mates.contains(key) {
                    mates.push(key.clone());
                }
            }
            mates.retain(|key| !d.busy.contains(key));
            mates
                .into_iter()
                .filter_map(|key| {
                    let reports = d.reports.remove(&key).unwrap_or_default();
                    let quiet: Vec<String> = quiet
                        .iter()
                        .filter(|(k, _, _)| *k == key)
                        .filter(|(_, _, seen)| d.quiet.insert(seen.clone()))
                        .map(|(_, line, _)| line.clone())
                        .collect();
                    if reports.is_empty() && quiet.is_empty() {
                        return None;
                    }
                    d.busy.insert(key.clone());
                    Some((key, reports, quiet))
                })
                .collect()
        };
        news.into_iter()
            .map(|(key, reports, quiet)| {
                let digests = self.digests.clone();
                let done_key = key.clone();
                let done = move || {
                    let mut d = digests.lock().unwrap_or_else(PoisonError::into_inner);
                    d.busy.remove(&done_key);
                    if d.reports.contains_key(&done_key) {
                        d.notify.notify_one();
                    }
                };
                match self.mate_waker(&key.0, &key.1) {
                    Some(waker) => waker.reports(&reports, &quiet, done),
                    None => done(),
                }
                key
            })
            .collect()
    }

    /// Running Bots with no report for [`QUIET_AFTER`]: their Mate, a line about each,
    /// and what marks this quiet stretch.
    fn quiet_bots(&self, now: UnixSecs) -> Vec<(MateKey, String, (String, String, UnixSecs))> {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        s.coordinators
            .iter()
            .flat_map(|c| {
                c.workers.iter().filter_map(move |w| {
                    let last = w.last_activity_at?;
                    let quiet = now - last;
                    (w.status == WorkerStatus::Running && quiet >= QUIET_AFTER).then(|| {
                        (
                            (c.project.clone(), c.id.clone()),
                            format!("{}: nothing for {} minutes", w.slug, quiet / 60),
                            (c.id.clone(), w.slug.clone(), last),
                        )
                    })
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orchestrator_ui::orchestrator_core::model::Worker;

    #[test]
    fn a_mate_hears_its_bots_reports_in_one_turn_at_a_time() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-digest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\nsleep 1\necho 'Posted it.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                program: Some(fake),
                ..Default::default()
            }),
        };
        let (s, ix) = load(&[project], &[agent], 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        let mate: MateKey = ("p1".into(), "api".into());
        let reported = |worker: &str, progress: &str| Event::WorkerReported {
            coordinator: "api".into(),
            worker: worker.into(),
            progress: Some(progress.into()),
            checks: None,
            at: 0,
        };
        let said = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<Event>>| loop {
            let events = rx.blocking_recv().expect("a reply");
            for e in events {
                if let Event::Said(line) = e
                    && !line.pending
                {
                    return line.text;
                }
            }
        };

        // Nothing reported: nobody is woken.
        assert!(rt.hand_out_reports(now()).is_empty());

        // Two reports make one turn; more while it runs wait for the next.
        rt.digests.lock().unwrap().note(
            "p1",
            &[
                reported("api-1", "tests written"),
                reported("api-2", "reading"),
            ],
        );
        assert_eq!(rt.hand_out_reports(now()), vec![mate.clone()]);
        rt.digests
            .lock()
            .unwrap()
            .note("p1", &[reported("api-1", "tests pass")]);
        assert!(rt.hand_out_reports(now()).is_empty());
        let text = said(&mut rx);
        assert!(
            text.starts_with("2 Bot updates") && text.contains("Posted it."),
            "{text}"
        );
        for _ in 0..50 {
            if !rt.digests.lock().unwrap().busy.contains(&mate) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(rt.hand_out_reports(now()), vec![mate.clone()]);
        said(&mut rx);
        std::thread::sleep(Duration::from_millis(100));

        // A running Bot gone quiet is noted once per quiet stretch.
        let t = now();
        shared
            .write()
            .unwrap()
            .coordinators
            .iter_mut()
            .find(|c| c.id == "api")
            .unwrap()
            .workers
            .push(Worker {
                slug: "api-3".into(),
                agent: "claude".into(),
                model: None,
                status: WorkerStatus::Running,
                ctx_pct: 0,
                worktree: None,
                disk_bytes: 0,
                quest: None,
                last_activity_at: Some(t - QUIET_AFTER - 60),
                spend_usd: 0.0,
                progress: None,
                checks: None,
            });
        assert_eq!(rt.hand_out_reports(t), vec![mate.clone()]);
        assert!(said(&mut rx).starts_with("1 quiet Bot"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(rt.hand_out_reports(t).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
