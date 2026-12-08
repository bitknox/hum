//! Small, purposeful motion. Everything here is interruptible: a new target
//! starts from wherever the thing is now, so fast key presses never queue
//! up lag behind them.

use std::time::{Duration, Instant};

/// How long a slide takes.
pub const SLIDE: Duration = Duration::from_millis(160);

/// Frame interval while something moves, and while nothing does.
pub const FAST_FRAME: Duration = Duration::from_millis(16);
pub const IDLE_FRAME: Duration = Duration::from_millis(100);

/// Ease-out cubic: quick to respond, soft to land.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A span (left and right edge, in columns) gliding to a new place.
#[derive(Clone, Copy, Debug)]
pub struct Slide {
    from: (f32, f32),
    to: (f32, f32),
    at: Instant,
    started: bool,
}

impl Default for Slide {
    fn default() -> Self {
        Self { from: (0.0, 0.0), to: (0.0, 0.0), at: Instant::now(), started: false }
    }
}

impl Slide {
    fn progress(&self, now: Instant) -> f32 {
        ease_out(now.saturating_duration_since(self.at).as_secs_f32() / SLIDE.as_secs_f32())
    }

    /// Where the span is now.
    pub fn at(&self, now: Instant) -> (f32, f32) {
        let p = self.progress(now);
        (self.from.0 + (self.to.0 - self.from.0) * p, self.from.1 + (self.to.1 - self.from.1) * p)
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.started && self.progress(now) < 1.0
    }

    /// Glide to `to`, from wherever the span is now.
    pub fn go(&mut self, to: (f32, f32), now: Instant) {
        if !self.started {
            return self.snap(to);
        }
        if to != self.to {
            self.from = self.at(now);
            self.to = to;
            self.at = now;
        }
    }

    /// Jump to `to` with no motion.
    pub fn snap(&mut self, to: (f32, f32)) {
        self.from = to;
        self.to = to;
        self.at = Instant::now() - SLIDE;
        self.started = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_lands_and_a_new_target_starts_from_where_it_is() {
        let t0 = Instant::now();
        let mut s = Slide::default();
        s.go((0.0, 5.0), t0);
        assert_eq!(s.at(t0), (0.0, 5.0), "the first place is taken without motion");
        s.go((20.0, 26.0), t0);
        let mid = s.at(t0 + SLIDE / 2);
        assert!(mid.0 > 10.0 && mid.0 < 20.0, "ease-out is past halfway at half time: {mid:?}");
        // Interrupted halfway: the next slide starts from the midpoint, not a jump.
        s.go((40.0, 48.0), t0 + SLIDE / 2);
        assert_eq!(s.at(t0 + SLIDE / 2), mid);
        assert_eq!(s.at(t0 + SLIDE / 2 + SLIDE), (40.0, 48.0));
        assert!(!s.moving(t0 + SLIDE * 2));
    }
}
