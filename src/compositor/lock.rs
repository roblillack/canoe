//! Starting the screen locker.
//!
//! Canoe runs `lock_cmd`, which locks the session through ext-session-lock
//! (see the `SessionLockHandler` in [`super::handlers`]):
//!
//! - for the lock binding and `canoe lock`,
//! - for `loginctl lock-session` and before the system sleeps (see
//!   [`super::logind`]),
//! - `lock_delay` seconds after the session went idle (see [`super::idle`]),
//!   unless there was input meanwhile. Only as the session on a seat's
//!   monitors: a Canoe in a window or headless leaves that to its host.
//!
//! Never while a locker has the session already. `lock_cmd = []` means
//! there is no locker: nothing locks.

use std::time::Duration;

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::Resource;

use super::{LockState, State};

impl State {
    /// Whether there is a locker to run: `lock_cmd` isn't empty.
    pub fn has_locker(&self) -> bool {
        !self.context.borrow().config.lock_cmd.is_empty()
    }

    /// Run `lock_cmd`, unless a locker has the session already or there is
    /// none to run.
    pub fn start_locker(&mut self) -> Result<(), String> {
        if !self.has_locker() {
            return Err("there is no screen locker: lock_cmd is empty".to_string());
        }
        let locked = self.lock_state != LockState::Unlocked
            || self
                .session_lock
                .as_ref()
                .is_some_and(|lock| lock.is_alive());
        if locked {
            return Err("the screen is already locked".to_string());
        }
        let context = self.context.borrow();
        context.spawn(&context.config.lock_cmd);
        Ok(())
    }

    /// The session went idle, or stopped being idle: lock it `lock_delay`
    /// from now, or not after all.
    pub fn lock_on_idle(&mut self, idle: bool) {
        if let Some(timer) = self.idle_lock_timer.take() {
            self.loop_handle.remove(timer);
        }
        if !idle || !self.session_owner || !self.has_locker() {
            return;
        }
        let delay = Duration::from_secs(self.context.borrow().config.lock_delay);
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
}
