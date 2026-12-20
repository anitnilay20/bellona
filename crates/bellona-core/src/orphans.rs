//! Workers left behind when the Bellona process running them quits or crashes.
//!
//! A worker's run belongs to one process. While it runs, the project's store records that
//! process (`worker_owners`); the record goes when the run ends. A record whose process is
//! gone means the run died with it: [`reap_orphaned_workers`] marks those workers stopped
//! and withdraws the asks they left in the Inbox, so they stop counting as running.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use anyhow::Result;

use crate::state::{StateStore, WorkerTimelineRecord};

/// Runs in this process, by task id.
static LIVE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Statuses a worker keeps after its run is over.
const SETTLED: &[&str] = &[
    "completed",
    "approved",
    "rebased",
    "merged",
    "done",
    "conflict",
    "terminated",
    "failed",
    "cancelled",
];

/// This process's claim on one worker's run. Dropping it ends the claim: a run that never
/// reached [`WorkerClaim::finish`] (an early error or a panic) is marked failed, and asks
/// still waiting are withdrawn since nothing will act on their answer.
pub struct WorkerClaim<'a> {
    store: &'a StateStore,
    task_id: String,
    domain: String,
    finished: bool,
}

impl<'a> WorkerClaim<'a> {
    /// Records this process as the one running `task_id`. Claim before the worker's row
    /// says it's running, so no sweep ever sees a running worker without an owner.
    pub fn claim(store: &'a StateStore, task_id: &str, domain: &str) -> Result<Self> {
        LIVE.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task_id.to_string());
        store.set_worker_owner(task_id, std::process::id(), &program())?;
        Ok(Self {
            store,
            task_id: task_id.to_string(),
            domain: domain.to_string(),
            finished: false,
        })
    }

    /// The run reached its final status.
    pub fn finish(mut self) {
        self.finished = true;
    }
}

impl Drop for WorkerClaim<'_> {
    fn drop(&mut self) {
        if !self.finished {
            stop(
                self.store,
                &self.task_id,
                &self.domain,
                "Stopped: the run ended before it finished",
            );
        }
        // A finished run's open questions stay: answering them is how it moves on.
        let _ = self.store.cancel_worker_asks(&self.task_id, !self.finished);
        let _ = self.store.clear_worker_owner(&self.task_id);
        LIVE.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.task_id);
    }
}

/// Whether this process is running the worker `task_id` now.
pub fn is_live(task_id: &str) -> bool {
    LIVE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(task_id)
}

/// Marks stopped every worker whose run died with the process running it, and withdraws
/// the asks it left. Returns their task ids.
pub fn reap_orphaned_workers(store: &StateStore) -> Result<Vec<String>> {
    let owners = store.list_worker_owners()?;
    if owners.is_empty() {
        return Ok(Vec::new());
    }
    let workers = store.list_workers()?;
    let mut reaped = Vec::new();
    for (task_id, pid, program) in owners {
        if owner_alive(&task_id, pid, &program) {
            continue;
        }
        if let Some(w) = workers.iter().find(|w| w.task_id == task_id)
            && !SETTLED.contains(&w.status.as_str())
        {
            stop(
                store,
                &task_id,
                &w.coordinator_id,
                "Stopped: Bellona quit while it was running",
            );
            reaped.push(task_id.clone());
        }
        let _ = store.cancel_worker_asks(&task_id, true);
        store.clear_worker_owner(&task_id)?;
    }
    Ok(reaped)
}

fn stop(store: &StateStore, task_id: &str, domain: &str, why: &str) {
    let _ = store.update_worker_status(task_id, "failed", false);
    let _ = store.append_worker_timeline(&WorkerTimelineRecord {
        task_id: task_id.to_string(),
        domain: domain.to_string(),
        backend: "worker".into(),
        kind: "failed".into(),
        message: why.into(),
    });
}

/// This executable's file name, to tell a reused pid from the process that claimed it.
fn program() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// Whether the process that claimed a run is still running it.
fn owner_alive(task_id: &str, pid: u32, program: &str) -> bool {
    if pid == std::process::id() {
        // This process: only while the run is still going here. (A dead Bellona's pid
        // can come back as ours.)
        return LIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(task_id);
    }
    process_running(pid, program)
}

#[cfg(unix)]
fn process_running(pid: u32, program: &str) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;

    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    match kill(Pid::from_raw(raw), None) {
        Ok(()) | Err(Errno::EPERM) => {}
        Err(_) => return false,
    }
    // Something has that pid. Make sure it's still the program that claimed the run,
    // not an unrelated process that got the pid later.
    if program.is_empty() {
        return true;
    }
    let Ok(out) = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
    else {
        return true;
    };
    if !out.status.success() {
        return false;
    }
    let comm = String::from_utf8_lossy(&out.stdout);
    let name = comm.trim().rsplit('/').next().unwrap_or_default();
    // Linux shortens names to 15 characters.
    let short: String = program.chars().take(15).collect();
    name == program || (name.chars().count() == 15 && name == short)
}

#[cfg(not(unix))]
fn process_running(_pid: u32, _program: &str) -> bool {
    // Without a way to check, assume it's running: never stop a live worker.
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ToolApprovalRecord, WorkerRecord};

    fn worker(store: &StateStore, task: &str, status: &str) {
        store
            .upsert_worker(&WorkerRecord {
                task_id: task.into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: task.into(),
                title: "w".into(),
                backend: "claude".into(),
                model: "default".into(),
                worktree_path: format!("/wt/{task}"),
                status: status.into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
    }

    fn ask(store: &StateStore, id: &str, task: &str) {
        store
            .create_tool_approval(&ToolApprovalRecord {
                approval_id: id.into(),
                task_id: task.into(),
                domain: "api".into(),
                tool_kind: "shell".into(),
                target: "cargo test".into(),
                status: "pending".into(),
            })
            .unwrap();
    }

    fn status(store: &StateStore, task: &str) -> String {
        store
            .list_workers()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id == task)
            .unwrap()
            .status
    }

    /// A pid nothing is using: a child that has already exited and been waited on.
    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn a_worker_whose_process_is_gone_stops_and_its_asks_leave() {
        let store = StateStore::open_in_memory().unwrap();
        worker(&store, "t1", "waiting_approval");
        ask(&store, "a1", "t1");
        store
            .set_worker_owner("t1", dead_pid(), "bellona-ui")
            .unwrap();
        // A worker that finished and waits to merge has no owner: left alone.
        worker(&store, "t2", "waiting_approval");

        assert_eq!(reap_orphaned_workers(&store).unwrap(), vec!["t1"]);
        assert_eq!(status(&store, "t1"), "failed");
        assert_eq!(status(&store, "t2"), "waiting_approval");
        assert!(store.list_pending_tool_approvals().unwrap().is_empty());
        assert!(store.list_worker_owners().unwrap().is_empty());
        let timeline = store.list_worker_timeline("t1").unwrap();
        assert!(timeline.iter().any(|e| e.message.contains("Bellona quit")));
        // Nothing left to do the second time.
        assert!(reap_orphaned_workers(&store).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn workers_still_running_somewhere_are_left_alone() {
        let store = StateStore::open_in_memory().unwrap();
        // Running in this process.
        worker(&store, "mine", "running");
        let claim = WorkerClaim::claim(&store, "mine", "api").unwrap();
        // Running in another live process: this test's parent (cargo).
        worker(&store, "theirs", "running");
        let parent = std::os::unix::process::parent_id();
        let comm = std::process::Command::new("ps")
            .args(["-o", "comm=", "-p", &parent.to_string()])
            .output()
            .unwrap();
        let name = String::from_utf8_lossy(&comm.stdout)
            .trim()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        store.set_worker_owner("theirs", parent, &name).unwrap();
        // That pid, claimed by some other program: a reused pid, so the run is gone.
        worker(&store, "reused", "running");
        store
            .set_worker_owner("reused", parent, "bellona-ui-gone")
            .unwrap();

        assert_eq!(reap_orphaned_workers(&store).unwrap(), vec!["reused"]);
        assert_eq!(status(&store, "mine"), "running");
        assert_eq!(status(&store, "theirs"), "running");
        claim.finish();
    }

    #[test]
    fn our_own_pid_counts_only_while_the_run_is_going() {
        let store = StateStore::open_in_memory().unwrap();
        worker(&store, "t1", "running");
        // A dead Bellona's record that happens to carry our pid.
        store
            .set_worker_owner("t1", std::process::id(), &program())
            .unwrap();
        assert_eq!(reap_orphaned_workers(&store).unwrap(), vec!["t1"]);
    }

    #[test]
    fn a_claim_dropped_early_fails_the_worker_and_withdraws_its_asks() {
        let store = StateStore::open_in_memory().unwrap();
        worker(&store, "t1", "running");
        {
            let _claim = WorkerClaim::claim(&store, "t1", "api").unwrap();
            ask(&store, "a1", "t1");
            assert_eq!(store.list_worker_owners().unwrap().len(), 1);
        }
        assert_eq!(status(&store, "t1"), "failed");
        assert!(store.list_pending_tool_approvals().unwrap().is_empty());
        assert!(store.list_worker_owners().unwrap().is_empty());

        // Finished normally: its final status stays.
        worker(&store, "t2", "running");
        let claim = WorkerClaim::claim(&store, "t2", "api").unwrap();
        store
            .update_worker_status("t2", "waiting_approval", false)
            .unwrap();
        claim.finish();
        assert_eq!(status(&store, "t2"), "waiting_approval");
        assert!(store.list_worker_owners().unwrap().is_empty());
    }
}
