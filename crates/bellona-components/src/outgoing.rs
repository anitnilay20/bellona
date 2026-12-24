//! A view switch that fades the outgoing view out before the incoming one plays its
//! entrance (handoff 5.3, Map ↔ Board: 130 ms). Keep one [`Outgoing`] per area that
//! switches views, call [`Outgoing::track`] on each render with what should show,
//! and draw what it returns.

use std::time::{Duration, Instant};

/// The outgoing fade of a view switch.
pub const T_OUT: Duration = Duration::from_millis(130);

/// Tracks which view an area shows and the one it is switching away from.
pub struct Outgoing<T> {
    last: Option<T>,
    leaving: Option<(T, Instant)>,
}

impl<T> Default for Outgoing<T> {
    fn default() -> Self {
        Self {
            last: None,
            leaving: None,
        }
    }
}

/// What to draw this frame.
pub struct Showing<T> {
    /// The view to draw: the outgoing one while it fades, then the new one.
    pub view: T,
    /// The outgoing view's opacity while it fades (1 → 0), `None` once it is gone.
    pub fading: Option<f32>,
}

impl<T: Copy + PartialEq> Outgoing<T> {
    /// Notes that `now` should show. `animate` false (reduce motion) switches at once.
    /// While a view fades out, ask for another frame.
    pub fn track(&mut self, now: T, animate: bool) -> Showing<T> {
        if self.last != Some(now)
            && let Some(prev) = self.last.replace(now)
        {
            self.leaving = animate.then(|| (prev, Instant::now()));
        }
        match self.leaving {
            Some((prev, at)) if at.elapsed() < T_OUT => {
                let t = at.elapsed().as_secs_f32() / T_OUT.as_secs_f32();
                Showing {
                    view: prev,
                    fading: Some(1.0 - crate::motion::ease(t)),
                }
            }
            _ => {
                self.leaving = None;
                Showing {
                    view: now,
                    fading: None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_shows_the_old_view_fading_then_the_new_one() {
        let mut o = Outgoing::default();
        let first = o.track(1, true);
        assert_eq!((first.view, first.fading), (1, None));
        let switching = o.track(2, true);
        assert_eq!(switching.view, 1);
        assert!(switching.fading.is_some_and(|a| a > 0.9));
        std::thread::sleep(T_OUT + Duration::from_millis(10));
        let after = o.track(2, true);
        assert_eq!((after.view, after.fading), (2, None));
    }

    #[test]
    fn reduce_motion_switches_at_once() {
        let mut o = Outgoing::default();
        o.track(1, false);
        let s = o.track(2, false);
        assert_eq!((s.view, s.fading), (2, None));
    }
}
