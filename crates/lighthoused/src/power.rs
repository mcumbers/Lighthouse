//! Idle timers for the device: after a while without input the screen dims, and later turns
//! off (optionally with the button lights). Lighthouse runs these itself rather than using
//! the Mix Create's built-in dimming, which only allows 30-300 seconds and can't be disabled.
//!
//! - Any input wakes the device. Waking from **dimmed** lets the input act as usual; waking
//!   from **off** only wakes, so a knob turn you couldn't see doesn't change anything.
//! - Modules can wake the device ([`ModuleCtx::wake`]) and keep it awake
//!   ([`ModuleCtx::keep_awake`]); while kept awake, the timers don't advance.
//!
//! [`ModuleCtx::wake`]: lighthouse_actions::ModuleCtx::wake
//! [`ModuleCtx::keep_awake`]: lighthouse_actions::ModuleCtx::keep_awake

use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Awake,
    Dimmed,
    Asleep,
}

#[derive(Debug, Clone)]
pub struct Power {
    dim_after: Option<Duration>,
    off_after: Option<Duration>,
    last_activity: Instant,
    state: PowerState,
}

impl Power {
    pub fn new(dim_after: Option<Duration>, off_after: Option<Duration>, now: Instant) -> Self {
        Power { dim_after, off_after, last_activity: now, state: PowerState::Awake }
    }

    pub fn state(&self) -> PowerState {
        self.state
    }

    /// User input. Returns true if the input should be ignored because it only woke a
    /// screen that was off.
    pub fn input(&mut self, now: Instant) -> bool {
        let was_asleep = self.state == PowerState::Asleep;
        self.wake(now);
        was_asleep
    }

    /// Wake (from a module, or any input) and restart the timers.
    pub fn wake(&mut self, now: Instant) {
        self.last_activity = now;
        self.state = PowerState::Awake;
    }

    /// Advance the timers. While `keep_awake`, they don't advance (but a screen that's
    /// already off stays off until something wakes it). Returns the new state if it changed.
    pub fn tick(&mut self, now: Instant, keep_awake: bool) -> Option<PowerState> {
        if keep_awake {
            self.last_activity = now;
            return None;
        }
        let idle = now.saturating_duration_since(self.last_activity);
        let due = if self.off_after.is_some_and(|d| idle >= d) {
            PowerState::Asleep
        } else if self.dim_after.is_some_and(|d| idle >= d) {
            PowerState::Dimmed
        } else {
            PowerState::Awake
        };
        // Timers only move forward; waking happens through input or wake().
        (due > self.state).then(|| {
            self.state = due;
            due
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn dims_then_sleeps_then_wakes() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(60)), Some(secs(300)), t0);
        assert_eq!(p.tick(t0 + secs(59), false), None);
        assert_eq!(p.tick(t0 + secs(60), false), Some(PowerState::Dimmed));
        assert_eq!(p.tick(t0 + secs(120), false), None, "already dimmed");
        assert_eq!(p.tick(t0 + secs(300), false), Some(PowerState::Asleep));
        assert!(p.input(t0 + secs(400)), "input that wakes a sleeping screen is swallowed");
        assert_eq!(p.state(), PowerState::Awake);
        assert_eq!(p.tick(t0 + secs(459), false), None, "timers restarted");
    }

    #[test]
    fn input_while_dimmed_still_acts() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(10)), None, t0);
        p.tick(t0 + secs(10), false);
        assert_eq!(p.state(), PowerState::Dimmed);
        assert!(!p.input(t0 + secs(11)));
        assert_eq!(p.state(), PowerState::Awake);
    }

    #[test]
    fn never_means_never() {
        let t0 = Instant::now();
        let mut p = Power::new(None, None, t0);
        assert_eq!(p.tick(t0 + secs(86_400 * 30), false), None);
        let mut off_only = Power::new(None, Some(secs(30)), t0);
        assert_eq!(off_only.tick(t0 + secs(30), false), Some(PowerState::Asleep), "no dim stage");
    }

    #[test]
    fn off_before_dim_skips_dimming() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(300)), Some(secs(60)), t0);
        assert_eq!(p.tick(t0 + secs(60), false), Some(PowerState::Asleep));
    }

    #[test]
    fn keep_awake_holds_the_timers_but_doesnt_wake() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(10)), Some(secs(20)), t0);
        assert_eq!(p.tick(t0 + secs(100), true), None);
        assert_eq!(p.tick(t0 + secs(105), false), None, "idle time counts from the last held tick");
        assert_eq!(p.tick(t0 + secs(110), false), Some(PowerState::Dimmed));
        p.tick(t0 + secs(130), false);
        assert_eq!(p.state(), PowerState::Asleep);
        assert_eq!(p.tick(t0 + secs(140), true), None);
        assert_eq!(p.state(), PowerState::Asleep, "keep-awake doesn't turn the screen back on");
        p.wake(t0 + secs(141));
        assert_eq!(p.state(), PowerState::Awake);
    }
}
