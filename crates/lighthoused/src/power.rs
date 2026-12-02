//! The device's idle timer: after a while without input the screen turns off (optionally with
//! the button lights).
//!
//! Dimming isn't here: beacn-lib dims the screen itself after its dim timeout (30-300 s,
//! which Lighthouse sets from the config), and brings it back on the next input or brightness
//! change.
//!
//! - Any input wakes the device. Waking from **off** only wakes, so a knob turn you couldn't
//!   see doesn't change anything.
//! - Modules can wake the device ([`ModuleCtx::wake`]) and keep it awake
//!   ([`ModuleCtx::keep_awake`]); while kept awake, the timer doesn't advance.
//!
//! [`ModuleCtx::wake`]: lighthouse_actions::ModuleCtx::wake
//! [`ModuleCtx::keep_awake`]: lighthouse_actions::ModuleCtx::keep_awake

use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Awake,
    /// The screen is off from idling.
    Asleep,
}

#[derive(Debug, Clone)]
pub struct Power {
    off_after: Option<Duration>,
    last_activity: Instant,
    state: PowerState,
}

impl Power {
    pub fn new(off_after: Option<Duration>, now: Instant) -> Self {
        Power { off_after, last_activity: now, state: PowerState::Awake }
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

    /// Wake (from a module, or any input) and restart the timer.
    pub fn wake(&mut self, now: Instant) {
        self.last_activity = now;
        self.state = PowerState::Awake;
    }

    /// Advance the timer. While `keep_awake`, it doesn't advance (but a screen that's already
    /// off stays off until something wakes it). Returns the new state if it changed.
    pub fn tick(&mut self, now: Instant, keep_awake: bool) -> Option<PowerState> {
        if keep_awake {
            self.last_activity = now;
            return None;
        }
        let idle = now.saturating_duration_since(self.last_activity);
        let due = self.off_after.is_some_and(|d| idle >= d);
        // The timer only moves forward; waking happens through input or wake().
        (due && self.state != PowerState::Asleep).then(|| {
            self.state = PowerState::Asleep;
            PowerState::Asleep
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
    fn sleeps_then_wakes() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(300)), t0);
        assert_eq!(p.tick(t0 + secs(299), false), None);
        assert_eq!(p.tick(t0 + secs(300), false), Some(PowerState::Asleep));
        assert_eq!(p.tick(t0 + secs(400), false), None, "already asleep");
        assert!(p.input(t0 + secs(400)), "input that wakes a sleeping screen is swallowed");
        assert_eq!(p.state(), PowerState::Awake);
        assert_eq!(p.tick(t0 + secs(699), false), None, "timer restarted");
        assert!(!p.input(t0 + secs(700)), "input while awake acts as usual");
    }

    #[test]
    fn never_means_never() {
        let t0 = Instant::now();
        let mut p = Power::new(None, t0);
        assert_eq!(p.tick(t0 + secs(86_400 * 30), false), None);
    }

    #[test]
    fn keep_awake_holds_the_timer_but_doesnt_wake() {
        let t0 = Instant::now();
        let mut p = Power::new(Some(secs(20)), t0);
        assert_eq!(p.tick(t0 + secs(100), true), None);
        assert_eq!(p.tick(t0 + secs(119), false), None, "idle time counts from the last held tick");
        assert_eq!(p.tick(t0 + secs(120), false), Some(PowerState::Asleep));
        assert_eq!(p.tick(t0 + secs(140), true), None);
        assert_eq!(p.state(), PowerState::Asleep, "keep-awake doesn't turn the screen back on");
        p.wake(t0 + secs(141));
        assert_eq!(p.state(), PowerState::Awake);
    }
}
