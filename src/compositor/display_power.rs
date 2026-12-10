//! Turning the monitors off while nobody is there, and back on with the
//! next input.
//!
//! Each output's power is a [`Power`]: on, waking (turned on, its first
//! frame not on the screen yet), or off, either by canoe for want of input
//! ([`OffBy::Idle`]) or by a client through wlr-output-power-management
//! ([`OffBy::Client`], e.g. `wlopm`, or a locker like lavalock).
//!
//! - The monitors turn off `display_off_delay` seconds after the screen
//!   locked, or after the last input while it is locked. When the screen
//!   isn't locked, they turn off `display_off_delay` seconds after the
//!   session went idle (see [`super::idle`]), or, if it locks on idling,
//!   after `lock_delay` and then `display_off_delay`: should the locker not
//!   come up, they turn off all the same. A program holding off idling
//!   keeps the session from going idle; behind the lock, where it can't be
//!   seen, it doesn't keep the monitors on. logind's `idle` block, as
//!   `systemd-inhibit --what=idle` takes, keeps them on either way.
//! - Input turns them back on and goes nowhere itself: a key pressed or a
//!   button clicked to wake the monitors isn't meant for a window. Input
//!   keeps going nowhere until every output woken shows a frame, but for
//!   [`WAKE_SWALLOW`] at most, so a monitor that never lights up can't keep
//!   input from working. A key or button pressed meanwhile goes nowhere
//!   when released either.
//! - logind's `idle` block being taken, waking from sleep and switching
//!   back to canoe's VT turn them back on too, and let input through. A
//!   monitor connecting while they are off stays off: many monitors look
//!   unplugged while off and come back by themselves.
//! - Outputs a client turned off stay off until a client turns them on;
//!   neither input nor the timer touches them.
//! - Windows of monitors that go away while off (as many do) wait for them
//!   to come back while the monitors are off and for [`RETURN_GRACE`]
//!   after any is turned on again, rather than moving to the monitors left.
//!
//! Input is what comes from input devices and virtual keyboards and
//! pointers, not canoe moving the pointer itself, e.g. to refocus what is
//! under it when a window closes.

use std::time::{Duration, Instant};

use smithay::input::keyboard::Keycode;
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::RegistrationToken;

use super::protocols::output_power::Mode as PowerMode;
use super::{LockState, State};

/// How long input goes nowhere at most after it turned the monitors on.
const WAKE_SWALLOW: Duration = Duration::from_secs(1);

/// How long windows of monitors that went away while off wait for them
/// after the monitors are turned on again. Monitors that look unplugged
/// while off take a few seconds to come back.
const RETURN_GRACE: Duration = Duration::from_secs(10);

/// Whether an output is lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    On,
    /// Turned on; its first frame since isn't on the screen yet.
    Waking,
    Off(OffBy),
}

/// Who turned an output off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffBy {
    /// canoe, `display_off_delay` after the session went idle or locked.
    Idle,
    /// A client, through wlr-output-power-management.
    Client,
}

impl Power {
    pub fn is_off(self) -> bool {
        matches!(self, Power::Off(_))
    }
}

/// Input, as far as turning the monitors on cares.
#[derive(Debug, Clone, Copy)]
pub enum UserInput {
    Key(Keycode, bool),
    Button(u32, bool),
    /// Pointer motion or scrolling.
    Other,
}

#[derive(Default)]
pub struct DisplayPower {
    /// canoe turns the monitors off at all: not in a window of another
    /// desktop, which has its own idea of that.
    enabled: bool,
    /// The monitors turn off `display_off_delay` after this: when the
    /// session went idle (and the lock was due), or locked, or saw input
    /// last while locked. `None` while the session is busy.
    away_since: Option<Instant>,
    timer: Option<RegistrationToken>,
    /// canoe turned the monitors off, and nothing woke them since.
    asleep: bool,
    /// Windows of monitors that went away wait for them until then.
    return_grace_until: Option<Instant>,
    return_grace_timer: Option<RegistrationToken>,
    /// Input goes nowhere until then, while outputs are waking.
    swallow_until: Option<Instant>,
    /// Pressed while input went nowhere: released there too.
    swallowed_keys: Vec<Keycode>,
    swallowed_buttons: Vec<u32>,
    /// logind has an `idle` block inhibitor.
    idle_blocked: bool,
    /// What the window manager was told last: windows of monitors that
    /// went away wait for them.
    monitors_may_return: bool,
}

impl State {
    /// Start turning the monitors off when nobody is there.
    pub fn start_display_power(&mut self) {
        self.display_power.enabled = true;
    }

    /// `display_off_delay`, unless it is 0, which never turns them off.
    fn display_off_delay(&self) -> Option<Duration> {
        let seconds = self.context.borrow().config.display_off_delay;
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    /// Something keeps the monitors on: logind's `idle` block, or, unless
    /// the lock hides them, programs holding off idling.
    fn holding_off_display_off(&self) -> bool {
        self.display_power.idle_blocked
            || (self.lock_state == LockState::Unlocked && self.idle.inhibited())
    }

    /// Count `display_off_delay` from `since`, or stop counting.
    fn count_display_off_from(&mut self, since: Option<Instant>) {
        self.display_power.away_since = since;
        if let Some(timer) = self.display_power.timer.take() {
            self.loop_handle.remove(timer);
        }
        self.arm_display_timer();
    }

    /// The session went idle, or stopped being idle. Behind the lock, the
    /// lock counts instead.
    pub fn display_off_on_idle(&mut self, idle: bool) {
        if self.lock_state != LockState::Unlocked {
            return;
        }
        let since = idle.then(|| {
            let mut since = Instant::now();
            if self.locks_on_idle() {
                since += Duration::from_secs(self.context.borrow().config.lock_delay);
            }
            since
        });
        self.count_display_off_from(since);
    }

    /// The screen locked, or was unlocked.
    pub fn display_off_on_lock(&mut self, locked: bool) {
        if locked {
            self.count_display_off_from(Some(Instant::now()));
        } else {
            let idle = self.idle.is_idle();
            self.display_off_on_idle(idle);
        }
    }

    /// Turn the monitors off once `display_off_delay` passed, if counting
    /// and not waiting for that already.
    fn arm_display_timer(&mut self) {
        if !self.display_power.enabled || self.display_power.timer.is_some() {
            return;
        }
        let (Some(delay), Some(since)) = (self.display_off_delay(), self.display_power.away_since)
        else {
            return;
        };
        let timer = Timer::from_deadline(since + delay);
        self.display_power.timer = self
            .loop_handle
            .insert_source(timer, |_, _, state| state.display_timer_fired())
            .map_err(|e| eprintln!("canoe: can't time turning the monitors off: {e}"))
            .ok();
    }

    fn display_timer_fired(&mut self) -> TimeoutAction {
        let (Some(delay), Some(mut since)) =
            (self.display_off_delay(), self.display_power.away_since)
        else {
            self.display_power.timer = None;
            return TimeoutAction::Drop;
        };
        // Something keeping the monitors on postpones it by another
        // `display_off_delay`; input since pushed the deadline back.
        if self.holding_off_display_off() {
            since = Instant::now();
            self.display_power.away_since = Some(since);
        }
        let deadline = since + delay;
        if Instant::now() < deadline {
            return TimeoutAction::ToInstant(deadline);
        }
        self.display_power.timer = None;
        self.display_power.away_since = None;
        let on: Vec<Output> = self
            .outputs
            .iter()
            .filter(|o| o.enabled && !o.power.is_off())
            .map(|o| o.output.clone())
            .collect();
        if !on.is_empty() {
            eprintln!("canoe: nobody there, turning the monitors off");
        }
        self.set_asleep(true);
        for output in on {
            self.turn_output_off(&output, OffBy::Idle);
        }
        TimeoutAction::Drop
    }

    /// Note whether canoe turned the monitors off. Windows of monitors that
    /// go away meanwhile wait for them.
    fn set_asleep(&mut self, asleep: bool) {
        if self.display_power.asleep == asleep {
            return;
        }
        self.display_power.asleep = asleep;
        if !asleep {
            self.start_return_grace();
        }
        self.update_output_return_wait();
    }

    /// Turn the outputs canoe turned off back on, saying `why`. Returns
    /// whether there were any.
    fn wake_displays(&mut self, why: &str) -> bool {
        if !self.display_power.enabled {
            return false;
        }
        let off: Vec<Output> = self
            .outputs
            .iter()
            .filter(|o| o.enabled && o.power == Power::Off(OffBy::Idle))
            .map(|o| o.output.clone())
            .collect();
        if !off.is_empty() {
            eprintln!("canoe: {why}, turning the monitors back on");
        }
        for output in &off {
            self.turn_output_on(output);
        }
        self.set_asleep(false);
        !off.is_empty()
    }

    /// Turn every output that is off back on, whoever turned it off: the
    /// locker that did died.
    pub fn turn_all_outputs_on(&mut self) {
        let off: Vec<Output> = self
            .outputs
            .iter()
            .filter(|o| o.enabled && o.power.is_off())
            .map(|o| o.output.clone())
            .collect();
        for output in off {
            self.turn_output_on(&output);
        }
        self.set_asleep(false);
    }

    /// Someone is there, though there was no input: waking from sleep,
    /// getting the display back from another VT.
    pub fn display_activity(&mut self, why: &str) {
        self.note_activity();
        if self.lock_state != LockState::Unlocked {
            self.count_display_off_from(Some(Instant::now()));
        }
        self.wake_displays(why);
    }

    /// A monitor connected or was enabled: while canoe has the monitors
    /// off, it stays off, as monitors that look unplugged while off come
    /// back by themselves.
    pub fn output_connected_while_asleep(&mut self, output: &Output) {
        if self.display_power.enabled && self.display_power.asleep {
            self.turn_output_off(output, OffBy::Idle);
        }
    }

    /// Input came: note it, light the monitors if they are off, and say
    /// whether the input goes on to the focus and bindings.
    pub fn let_input_through(&mut self, input: UserInput) -> bool {
        self.note_activity();
        if self.lock_state != LockState::Unlocked {
            // The timer looks at this when it fires.
            self.display_power.away_since = Some(Instant::now());
            self.arm_display_timer();
        }
        if self.release_swallowed(input) {
            return false;
        }
        if self.wake_displays("input") {
            self.display_power.swallow_until = Some(Instant::now() + WAKE_SWALLOW);
        }
        if !self.swallowing() {
            return true;
        }
        match input {
            UserInput::Key(key, true) => self.display_power.swallowed_keys.push(key),
            UserInput::Button(button, true) => self.display_power.swallowed_buttons.push(button),
            _ => {}
        }
        false
    }

    /// Whether `input` releases a key or button whose press went nowhere,
    /// so it goes nowhere too.
    pub fn release_swallowed(&mut self, input: UserInput) -> bool {
        let power = &mut self.display_power;
        match input {
            UserInput::Key(key, false) => take(&mut power.swallowed_keys, &key),
            UserInput::Button(button, false) => take(&mut power.swallowed_buttons, &button),
            _ => false,
        }
    }

    /// Input goes nowhere: shortly after it turned the monitors on, while
    /// some of them aren't showing a frame yet.
    fn swallowing(&mut self) -> bool {
        let Some(until) = self.display_power.swallow_until else {
            return false;
        };
        let waking = self
            .outputs
            .iter()
            .any(|o| o.enabled && o.power == Power::Waking);
        if Instant::now() >= until || !waking {
            self.display_power.swallow_until = None;
            return false;
        }
        true
    }

    /// logind's `idle` block inhibitor came or went.
    pub fn set_idle_blocked(&mut self, blocked: bool) {
        if self.display_power.idle_blocked == blocked {
            return;
        }
        self.display_power.idle_blocked = blocked;
        if blocked {
            self.display_activity("logind holds off idling");
        }
    }

    /// A program started holding off idling: it keeps the session from
    /// going idle, and lights the monitors unless the lock hides it.
    pub fn idle_inhibitor_added(&mut self) {
        if self.lock_state == LockState::Unlocked {
            self.wake_displays("a program holds off idling");
        }
    }

    /// `display_off_delay` may have changed: count it from where it was
    /// counted, and light the monitors if it is 0 now.
    pub fn apply_display_off_config(&mut self) {
        if self.display_off_delay().is_none() {
            self.wake_displays("display_off_delay = 0");
        }
        let since = self.display_power.away_since;
        self.count_display_off_from(since);
    }

    /// Turn an enabled output's monitor off. It stays in the layout; while
    /// off nothing is drawn on it. A client turning off an output canoe
    /// turned off takes it over: input doesn't turn it on then.
    pub fn turn_output_off(&mut self, output: &Output, by: OffBy) {
        let Some(managed) = self.outputs.iter_mut().find(|o| &o.output == output) else {
            return;
        };
        if !managed.enabled {
            return;
        }
        match managed.power {
            Power::Off(OffBy::Idle) if by == OffBy::Client => {
                managed.power = Power::Off(OffBy::Client);
                return;
            }
            Power::Off(_) => return,
            Power::On | Power::Waking => {}
        }
        eprintln!("canoe: {} powered off", output.name());
        managed.power = Power::Off(by);
        // A frame queued before turning off never completes.
        managed.frame_pending = false;
        super::backend::Backend::update_output_power(self, output);
        self.output_power_state.mode_changed(output, PowerMode::Off);
    }

    /// Turn an enabled output's monitor back on. It is waking until its
    /// first frame is on the screen. Windows of monitors that went away
    /// while it was off wait a little longer for them.
    pub fn turn_output_on(&mut self, output: &Output) {
        let Some(managed) = self.outputs.iter_mut().find(|o| &o.output == output) else {
            return;
        };
        if !managed.enabled || !managed.power.is_off() {
            return;
        }
        eprintln!("canoe: {} powered on", output.name());
        managed.power = Power::Waking;
        managed.frame_pending = false;
        super::backend::Backend::update_output_power(self, output);
        self.output_power_state.mode_changed(output, PowerMode::On);
        self.start_return_grace();
    }

    /// A frame reached `output`'s screen: it is on, if it was waking.
    pub fn output_lit(&mut self, output: &Output) {
        if let Some(managed) = self.outputs.iter_mut().find(|o| &o.output == output) {
            if managed.power == Power::Waking {
                managed.power = Power::On;
            }
        }
    }

    /// Monitors were turned on: those that went away while off get
    /// [`RETURN_GRACE`] from now to come back before their windows move.
    fn start_return_grace(&mut self) {
        let until = Instant::now() + RETURN_GRACE;
        self.display_power.return_grace_until = Some(until);
        if let Some(timer) = self.display_power.return_grace_timer.take() {
            self.loop_handle.remove(timer);
        }
        self.display_power.return_grace_timer = self
            .loop_handle
            .insert_source(Timer::from_deadline(until), |_, _, state| {
                state.display_power.return_grace_timer = None;
                state.display_power.return_grace_until = None;
                state.update_output_return_wait();
                TimeoutAction::Drop
            })
            .map_err(|e| eprintln!("canoe: can't time waiting for monitors: {e}"))
            .ok();
        self.update_output_return_wait();
    }

    /// Tell the window manager whether windows of monitors that went away
    /// wait for them: while canoe has the monitors off, and shortly after
    /// any were turned on again.
    fn update_output_return_wait(&mut self) {
        let waiting = self.display_power.asleep
            || self
                .display_power
                .return_grace_until
                .is_some_and(|until| Instant::now() < until);
        if self.display_power.monitors_may_return != waiting {
            self.display_power.monitors_may_return = waiting;
            self.context.borrow_mut().set_monitors_may_return(waiting);
            self.schedule_wm();
        }
    }
}

/// Take `item` out of `list`; whether it was there.
fn take<T: PartialEq>(list: &mut Vec<T>, item: &T) -> bool {
    let Some(at) = list.iter().position(|i| i == item) else {
        return false;
    };
    list.swap_remove(at);
    true
}
