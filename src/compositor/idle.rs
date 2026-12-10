//! When the session is idle.
//!
//! Input from the user keeps the session busy. So does a program holding
//! off idling through idle-inhibit, as video players do while playing. Two
//! things follow from that:
//!
//! - ext-idle-notify, for idle daemons like swayidle. Smithay keeps its
//!   clients' timeouts; Canoe tells it of input and of inhibitors.
//! - The session's own idle state: idle once `idle_after` seconds pass
//!   without input while nothing inhibits idling, busy again on the next
//!   input or inhibitor. logind hears of it as the session's `IdleHint`
//!   (see [`super::logind`]), which its `IdleAction` acts on, and the
//!   screen locks `lock_delay` seconds later (see [`super::lock`]).

use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::compositor::{add_destruction_hook, remove_destruction_hook, HookId};
use smithay::wayland::idle_inhibit::IdleInhibitHandler;
use smithay::wayland::idle_notify::{IdleNotifierHandler, IdleNotifierState};

use super::State;

/// Whether the session is idle, from when there was input last and whether
/// idling is held off. Doesn't keep time itself: it is told what time it is.
#[derive(Debug)]
struct IdleClock {
    /// How long without input until the session is idle; `None` never.
    after: Option<Duration>,
    /// When there was input last, or idling was last held off.
    last_activity: Instant,
    inhibited: bool,
    idle: bool,
}

impl IdleClock {
    fn new(after: Option<Duration>, now: Instant) -> Self {
        IdleClock {
            after,
            last_activity: now,
            inhibited: false,
            idle: false,
        }
    }

    /// There was input. Returns whether the session stopped being idle.
    fn activity(&mut self, now: Instant) -> bool {
        self.last_activity = now;
        std::mem::replace(&mut self.idle, false)
    }

    /// Programs holding off idling came or went. Either way the session is
    /// busy: one starting to play a video, or the last one ending, is like
    /// input, so the session goes idle `after` from now at the earliest.
    fn set_inhibited(&mut self, inhibited: bool, now: Instant) -> bool {
        self.inhibited = inhibited;
        self.activity(now)
    }

    /// `idle_after` changed: count it from now, as if there had been input.
    fn set_after(&mut self, after: Option<Duration>, now: Instant) -> bool {
        self.after = after;
        self.activity(now)
    }

    /// When the session goes idle, unless there is input before; `None`
    /// while it is idle already or can't go idle.
    fn deadline(&self) -> Option<Instant> {
        if self.idle || self.inhibited {
            return None;
        }
        Some(self.last_activity + self.after?)
    }

    /// Make the session idle if its deadline passed. Returns whether it
    /// went idle.
    fn check(&mut self, now: Instant) -> bool {
        if self.deadline().is_some_and(|deadline| deadline <= now) {
            self.idle = true;
            return true;
        }
        false
    }
}

/// The session's idle state and what feeds it.
pub struct Idle {
    clock: IdleClock,
    /// Wakes the event loop at the clock's deadline. Input only moves the
    /// deadline later, so the timer isn't touched on every input: when it
    /// fires early it waits for the new deadline.
    timer: Option<RegistrationToken>,
    /// The surfaces keeping the session from going idle, with the hooks
    /// that tell when they are destroyed.
    inhibitors: Vec<(WlSurface, HookId)>,
}

impl Idle {
    pub fn new(after_secs: u64) -> Self {
        Idle {
            clock: IdleClock::new(idle_after(after_secs), Instant::now()),
            timer: None,
            inhibitors: Vec::new(),
        }
    }

    /// Whether the session is idle.
    pub fn is_idle(&self) -> bool {
        self.clock.idle
    }

    /// Whether a program holds off idling.
    pub fn inhibited(&self) -> bool {
        !self.inhibitors.is_empty()
    }
}

/// `idle_after` in seconds, unless it is 0, which never makes the session
/// idle.
fn idle_after(secs: u64) -> Option<Duration> {
    (secs > 0).then(|| Duration::from_secs(secs))
}

impl State {
    /// There was input from the user.
    pub fn note_activity(&mut self) {
        self.idle_notifier_state.notify_activity(&self.seat);
        if self.idle.clock.activity(Instant::now()) {
            self.session_idle_changed();
        }
        self.arm_idle_timer();
    }

    /// `idle_after` may have changed.
    pub fn apply_idle_config(&mut self) {
        let after = idle_after(self.context.borrow().config.idle_after);
        if after == self.idle.clock.after {
            return;
        }
        if let Some(timer) = self.idle.timer.take() {
            self.loop_handle.remove(timer);
        }
        if self.idle.clock.set_after(after, Instant::now()) {
            self.session_idle_changed();
        }
        self.arm_idle_timer();
    }

    /// Wake up at the clock's deadline, if there is one and no timer yet.
    pub fn arm_idle_timer(&mut self) {
        if self.idle.timer.is_some() {
            return;
        }
        let Some(deadline) = self.idle.clock.deadline() else {
            return;
        };
        self.idle.timer = self
            .loop_handle
            .insert_source(Timer::from_deadline(deadline), |_, _, state| {
                state.idle_timer_fired()
            })
            .map_err(|e| eprintln!("canoe: can't time idling: {e}"))
            .ok();
    }

    fn idle_timer_fired(&mut self) -> TimeoutAction {
        let now = Instant::now();
        if self.idle.clock.check(now) {
            self.session_idle_changed();
        }
        match self.idle.clock.deadline() {
            Some(deadline) => TimeoutAction::ToInstant(deadline),
            None => {
                self.idle.timer = None;
                TimeoutAction::Drop
            }
        }
    }

    /// The session went idle or stopped being idle.
    fn session_idle_changed(&mut self) {
        let idle = self.idle.is_idle();
        self.logind_idle(idle);
        self.lock_on_idle(idle);
        self.display_off_on_idle(idle);
    }

    /// The program holding off idling through `surface` stopped, or exited.
    /// The session may go idle once no inhibitor is left, not as soon as
    /// any one goes away: a video player's can't end a presentation's.
    fn end_idle_inhibitor(&mut self, surface: &WlSurface) {
        let inhibitors = &mut self.idle.inhibitors;
        let Some(at) = inhibitors.iter().position(|(s, _)| s == surface) else {
            return;
        };
        let (surface, hook) = inhibitors.remove(at);
        if surface.is_alive() {
            remove_destruction_hook(&surface, hook);
        }
        self.idle_inhibitors_changed();
    }

    fn idle_inhibitors_changed(&mut self) {
        let inhibited = !self.idle.inhibitors.is_empty();
        self.idle_notifier_state.set_is_inhibited(inhibited);
        if self.idle.clock.set_inhibited(inhibited, Instant::now()) {
            self.session_idle_changed();
        }
        self.arm_idle_timer();
    }
}

impl IdleNotifierHandler for State {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

impl IdleInhibitHandler for State {
    fn inhibit(&mut self, surface: WlSurface) {
        // smithay only reports an inhibitor's end when the program destroys
        // it, not when the program exits: watch the surface for that.
        let hook = add_destruction_hook(&surface, |state: &mut State, surface: &WlSurface| {
            state.end_idle_inhibitor(surface)
        });
        self.idle.inhibitors.push((surface, hook));
        self.idle_inhibitors_changed();
        self.idle_inhibitor_added();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.end_idle_inhibitor(&surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AFTER: Duration = Duration::from_secs(300);

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn goes_idle_after_the_timeout_without_input() {
        let t0 = Instant::now();
        let mut clock = IdleClock::new(Some(AFTER), t0);
        assert_eq!(clock.deadline(), Some(t0 + AFTER));
        assert!(!clock.check(t0 + secs(299)));
        assert!(clock.check(t0 + AFTER));
        assert!(clock.idle);
        assert_eq!(clock.deadline(), None);
        // Once idle, it doesn't go idle again.
        assert!(!clock.check(t0 + secs(1000)));
    }

    #[test]
    fn input_moves_the_deadline_and_ends_idling() {
        let t0 = Instant::now();
        let mut clock = IdleClock::new(Some(AFTER), t0);
        assert!(!clock.activity(t0 + secs(200)));
        assert!(!clock.check(t0 + AFTER));
        assert_eq!(clock.deadline(), Some(t0 + secs(500)));
        assert!(clock.check(t0 + secs(500)));
        assert!(clock.activity(t0 + secs(600)));
        assert!(!clock.idle);
        assert_eq!(clock.deadline(), Some(t0 + secs(900)));
    }

    #[test]
    fn inhibitors_hold_off_idling_until_after_the_last_one() {
        let t0 = Instant::now();
        let mut clock = IdleClock::new(Some(AFTER), t0);
        clock.set_inhibited(true, t0 + secs(10));
        assert_eq!(clock.deadline(), None);
        assert!(!clock.check(t0 + secs(10_000)));
        clock.set_inhibited(false, t0 + secs(10_000));
        assert_eq!(clock.deadline(), Some(t0 + secs(10_300)));
    }

    #[test]
    fn an_inhibitor_ends_idling() {
        let t0 = Instant::now();
        let mut clock = IdleClock::new(Some(AFTER), t0);
        assert!(clock.check(t0 + AFTER));
        assert!(clock.set_inhibited(true, t0 + secs(400)));
        assert!(!clock.idle);
    }

    #[test]
    fn zero_never_goes_idle() {
        let t0 = Instant::now();
        let mut clock = IdleClock::new(idle_after(0), t0);
        assert_eq!(clock.deadline(), None);
        assert!(!clock.check(t0 + secs(100_000)));
        // Turning it off while idle ends idling.
        let mut clock = IdleClock::new(Some(AFTER), t0);
        assert!(clock.check(t0 + AFTER));
        assert!(clock.set_after(None, t0 + secs(400)));
        assert_eq!(clock.deadline(), None);
    }
}
