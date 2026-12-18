//! The page-load progress shown as a thin bar along the top of the page.
//!
//! WebKit's own estimate (`estimatedProgress`) drives it where available; otherwise it
//! creeps toward 90% until the load finishes. The shown value eases toward the target
//! so jumps in the estimate don't look jerky, then the bar fills and fades out.

use std::time::{Duration, Instant};

/// How often the bar is advanced while something is loading.
pub const TICK: Duration = Duration::from_millis(16);
/// How long the full bar takes to fade after the load finishes.
const FADE: Duration = Duration::from_millis(280);
/// Where a new load starts, so the bar is visible at once.
const START: f32 = 0.08;
/// The most the bar shows before the page has finished.
const CEILING: f32 = 0.95;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadProgress {
    shown: f32,
    finished_at: Option<Instant>,
}

impl LoadProgress {
    pub fn start() -> Self {
        Self {
            shown: START,
            finished_at: None,
        }
    }

    /// The bar's width as a fraction of the page.
    pub fn fraction(&self) -> f32 {
        self.shown
    }

    /// 1 while loading, falling to 0 as the finished bar fades.
    pub fn opacity(&self, now: Instant) -> f32 {
        match self.finished_at {
            None => 1.,
            Some(at) => {
                1. - (now.saturating_duration_since(at).as_secs_f32() / FADE.as_secs_f32()).min(1.)
            }
        }
    }

    /// Advances one tick. Returns false once the bar has faded and can be dropped.
    pub fn step(&mut self, loading: bool, estimate: Option<f32>, now: Instant) -> bool {
        let target = if loading {
            self.finished_at = None;
            // Creep a little even when the estimate stalls, slowing near the ceiling.
            let creep = self.shown + (CEILING - self.shown).max(0.) * 0.004;
            estimate.unwrap_or(0.).max(creep).min(CEILING)
        } else {
            1.
        };
        if target > self.shown {
            self.shown += (target - self.shown) * 0.2;
            if target - self.shown < 0.002 {
                self.shown = target;
            }
        }
        if !loading && self.shown >= 1. && self.finished_at.is_none() {
            self.finished_at = Some(now);
        }
        self.opacity(now) > 0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_estimate_without_going_backwards() {
        let now = Instant::now();
        let mut p = LoadProgress::start();
        // Half a second of ticks: caught up with the estimate, plus only a little creep.
        for _ in 0..30 {
            p.step(true, Some(0.6), now);
        }
        assert!(
            p.fraction() > 0.59 && p.fraction() < 0.65,
            "{}",
            p.fraction()
        );
        // A lower estimate (a new subresource wave) never pulls the bar back.
        let before = p.fraction();
        p.step(true, Some(0.3), now);
        assert!(p.fraction() >= before);
    }

    #[test]
    fn never_shows_complete_while_loading() {
        let now = Instant::now();
        let mut p = LoadProgress::start();
        for _ in 0..10_000 {
            p.step(true, Some(1.0), now);
        }
        assert!(p.fraction() <= CEILING);
        let mut q = LoadProgress::start();
        for _ in 0..10_000 {
            q.step(true, None, now);
        }
        assert!(q.fraction() > 0.5 && q.fraction() <= CEILING);
    }

    #[test]
    fn fills_then_fades_out_after_finishing() {
        let start = Instant::now();
        let mut p = LoadProgress::start();
        let mut t = start;
        let mut ticks = 0;
        while p.step(false, None, t) {
            t += TICK;
            ticks += 1;
            assert!(ticks < 200, "never finished");
        }
        assert_eq!(p.fraction(), 1.);
        assert_eq!(p.opacity(t), 0.);
    }
}
