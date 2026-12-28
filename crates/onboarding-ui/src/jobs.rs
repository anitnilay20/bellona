//! Long agent work off the UI thread: a job streams events into a buffer the view drains
//! on a short timer, and can be cancelled (which kills the agent's process group).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use onboarding_core::process::Cancel;

/// How often a view drains its jobs.
pub const POLL: Duration = Duration::from_millis(120);

pub struct Job<E: Send + 'static> {
    events: Arc<Mutex<Vec<E>>>,
    done: Arc<AtomicBool>,
    pub cancel: Cancel,
}

impl<E: Send + 'static> Job<E> {
    /// Runs `work` on its own thread. It reports with `emit` and should stop when
    /// `cancel` is set.
    pub fn start(work: impl FnOnce(&dyn Fn(E), &Cancel) + Send + 'static) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let cancel = Cancel::new();
        let (ev, dn, cn) = (events.clone(), done.clone(), cancel.clone());
        std::thread::spawn(move || {
            let emit = |e: E| {
                if let Ok(mut q) = ev.lock() {
                    q.push(e);
                }
            };
            work(&emit, &cn);
            dn.store(true, Ordering::SeqCst);
        });
        Self {
            events,
            done,
            cancel,
        }
    }

    /// What arrived since the last drain.
    pub fn drain(&self) -> Vec<E> {
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// The work returned (drain once more after this to get its last events).
    pub fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn events_arrive_and_the_job_finishes() {
        let job = Job::start(|emit, _| {
            emit(1);
            emit(2);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !job.finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(job.finished());
        assert_eq!(job.drain(), vec![1, 2]);
        assert!(job.drain().is_empty());
    }
}
