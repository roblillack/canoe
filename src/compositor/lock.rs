//! Starting the screen locker.
//!
//! Canoe runs `lock_cmd`, which locks the session through ext-session-lock
//! (see the `SessionLockHandler` in [`super::handlers`]):
//!
//! - for the lock binding and `canoe lock`,
//! - for `loginctl lock-session` and before the system sleeps (see
//!   [`super::logind`]),
//! - `lock_delay` seconds after the session went idle (see [`super::idle`]),
//!   unless there was input meanwhile. The screen fades to black over the
//!   first 3 seconds of that time (all of it, if shorter) and stays black
//!   until the lock, so whoever is still there sees it coming and can move
//!   the mouse.
//!   Only as the session on a seat's monitors: a Canoe in a window or
//!   headless leaves that to its host.
//!
//! Never while a locker has the session already. Should the locker die
//! with the session locked, the session stays locked: Canoe turns the
//! monitors back on, in case the locker had turned them off, and runs
//! `lock_cmd` again. `lock_cmd = []` means there is no locker: nothing
//! locks.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::Resource;

use super::{LockState, State};

/// How long the screens take to fade to black before locking on idle, at
/// most: with a longer `lock_delay`, they stay black until the lock.
const IDLE_FADE: Duration = Duration::from_secs(3);

/// The screens fading to black between the session going idle and the
/// lock.
#[derive(Debug, Clone, Copy)]
pub struct IdleFade {
    start: Instant,
    duration: Duration,
}

impl IdleFade {
    /// How dark the screens are, from 0 (not at all) to 1 (black).
    fn alpha(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.start);
        (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.0)
    }
}

/// How long to wait at least between starting a locker that keeps dying
/// again, so a broken one doesn't keep Canoe busy.
const LOCKER_RESTART_INTERVAL: Duration = Duration::from_secs(5);

impl State {
    /// Whether there is a locker to run: `lock_cmd` isn't empty.
    pub fn has_locker(&self) -> bool {
        !self.context.borrow().config.lock_cmd.is_empty()
    }

    /// Whether a locker has the session.
    fn locker_running(&self) -> bool {
        self.session_lock
            .as_ref()
            .is_some_and(|lock| lock.is_alive())
    }

    /// Run `lock_cmd`, unless a locker has the session already or there is
    /// none to run. With the session locked by a locker that died, the new
    /// one takes over.
    pub fn start_locker(&mut self) -> Result<(), String> {
        if !self.has_locker() {
            return Err("there is no screen locker: lock_cmd is empty".to_string());
        }
        if self.locker_running() {
            return Err("the screen is already locked".to_string());
        }
        let context = self.context.borrow();
        context.spawn(&context.config.lock_cmd);
        Ok(())
    }

    /// The session went idle, or stopped being idle: fade the screens to
    /// black and lock it `lock_delay` from now, or not after all.
    pub fn lock_on_idle(&mut self, idle: bool) {
        if let Some(timer) = self.idle_lock_timer.take() {
            self.loop_handle.remove(timer);
        }
        if self.idle_fade.take().is_some() {
            self.queue_redraw_all();
        }
        if !idle || !self.session_owner || !self.has_locker() {
            return;
        }
        let delay = Duration::from_secs(self.context.borrow().config.lock_delay);
        if !delay.is_zero() && self.lock_state == LockState::Unlocked {
            self.idle_fade = Some(IdleFade {
                start: Instant::now(),
                duration: delay.min(IDLE_FADE),
            });
            self.queue_redraw_all();
        }
        self.idle_lock_timer = self
            .loop_handle
            .insert_source(Timer::from_duration(delay), |_, _, state| {
                state.idle_lock_timer = None;
                // Nothing to do if it is locked already.
                let _ = state.start_locker();
                TimeoutAction::Drop
            })
            .map_err(|e| eprintln!("canoe: can't time locking: {e}"))
            .ok();
    }

    /// A client went away. If it was the locker, with the session still
    /// locked, turn the monitors back on and run `lock_cmd` again: right
    /// away, or [`LOCKER_RESTART_INTERVAL`] after it was last run that way.
    pub fn locker_maybe_gone(&mut self) {
        if self.lock_state == LockState::Unlocked
            || self.locker_running()
            || self.locker_restart.is_some()
        {
            return;
        }
        eprintln!("canoe: the screen locker died, the session stays locked");
        let off: Vec<_> = self
            .outputs
            .iter()
            .filter(|o| o.enabled && !o.powered)
            .map(|o| o.output.clone())
            .collect();
        for output in off {
            self.set_output_power(&output, true);
        }
        if !self.has_locker() {
            return;
        }
        let delay = match self.locker_restarted {
            Some(at) => LOCKER_RESTART_INTERVAL.saturating_sub(at.elapsed()),
            None => Duration::ZERO,
        };
        self.locker_restart = self
            .loop_handle
            .insert_source(Timer::from_duration(delay), |_, _, state| {
                state.locker_restart = None;
                state.locker_restarted = Some(Instant::now());
                if let Err(e) = state.start_locker() {
                    eprintln!("canoe: not starting the screen locker again: {e}");
                }
                TimeoutAction::Drop
            })
            .map_err(|e| eprintln!("canoe: can't start the screen locker again: {e}"))
            .ok();
    }

    /// How dark the screens are as they fade to black before locking.
    pub fn idle_fade_alpha(&self) -> Option<f32> {
        self.idle_fade.map(|fade| fade.alpha(Instant::now()))
    }

    /// After a frame: keep frames coming while the screens fade.
    pub fn advance_idle_fade(&mut self) {
        if self.idle_fade_alpha().is_some_and(|alpha| alpha < 1.0) {
            self.queue_redraw_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fade_darkens_evenly_until_black() {
        let start = Instant::now();
        let fade = IdleFade {
            start,
            duration: Duration::from_secs(2),
        };
        assert_eq!(fade.alpha(start), 0.0);
        assert_eq!(fade.alpha(start + Duration::from_millis(500)), 0.25);
        assert_eq!(fade.alpha(start + Duration::from_secs(2)), 1.0);
        assert_eq!(fade.alpha(start + Duration::from_secs(5)), 1.0);
    }
}
