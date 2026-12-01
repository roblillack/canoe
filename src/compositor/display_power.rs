//! Turning the monitors off after `display_off_after` seconds without
//! input, and back on with the next input.
//!
//! Each output's power is a [`Power`]: on, waking (turned on, its first
//! frame not on the screen yet), or off, either by canoe for want of input
//! ([`OffBy::Idle`]) or by a client through wlr-output-power-management
//! ([`OffBy::Client`], e.g. `wlopm`).
//!
//! - After `display_off_after` without input, unless something holds off
//!   idling (a program's idle inhibitor, or logind's `idle` block, as
//!   `systemd-inhibit --what=idle` takes), the outputs that are on are
//!   turned off.
//! - Input turns them back on and goes nowhere itself: a key pressed or a
//!   button clicked to wake the monitors isn't meant for a window. Input
//!   keeps going nowhere until every output woken shows a frame, but for
//!   [`WAKE_SWALLOW`] at most, so a monitor that never lights up can't keep
//!   input from working. A key or button pressed meanwhile goes nowhere
//!   when released either.
//! - Something starting to hold off idling, a monitor connecting, waking
//!   from sleep and switching back to canoe's VT turn them back on too, and
//!   let input through.
//! - Outputs a client turned off stay off until a client turns them on;
//!   neither input nor the timer touches them.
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
use super::State;

/// How long input goes nowhere at most after it turned the monitors on.
const WAKE_SWALLOW: Duration = Duration::from_secs(1);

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
    /// canoe, after `display_off_after` without input.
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

pub struct DisplayPower {
    /// canoe turns the monitors off at all: not in a window of another
    /// desktop, which has its own idea of that.
    enabled: bool,
    last_input: Instant,
    timer: Option<RegistrationToken>,
    /// Input goes nowhere until then, while outputs are waking.
    swallow_until: Option<Instant>,
    /// Pressed while input went nowhere: released there too.
    swallowed_keys: Vec<Keycode>,
    swallowed_buttons: Vec<u32>,
    /// logind has an `idle` block inhibitor.
    idle_blocked: bool,
}

impl Default for DisplayPower {
    fn default() -> Self {
        Self {
            enabled: false,
            last_input: Instant::now(),
            timer: None,
            swallow_until: None,
            swallowed_keys: Vec::new(),
            swallowed_buttons: Vec::new(),
            idle_blocked: false,
        }
    }
}

impl State {
    /// Start turning the monitors off when idle.
    pub fn start_display_power(&mut self) {
        self.display_power.enabled = true;
        self.display_power.last_input = Instant::now();
        self.arm_display_timer();
    }

    /// `display_off_after`, unless it is 0, which never turns them off.
    fn display_off_after(&self) -> Option<Duration> {
        let seconds = self.context.borrow().config.display_off_after;
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    /// Something holds off idling: a program, or logind.
    fn holding_off_idle(&self) -> bool {
        self.idle.inhibited() || self.display_power.idle_blocked
    }

    /// Turn the monitors off once `display_off_after` passed without
    /// input, if not waiting for that already.
    fn arm_display_timer(&mut self) {
        if !self.display_power.enabled || self.display_power.timer.is_some() {
            return;
        }
        let Some(after) = self.display_off_after() else {
            return;
        };
        let timer = Timer::from_deadline(self.display_power.last_input + after);
        self.display_power.timer = self
            .loop_handle
            .insert_source(timer, |_, _, state| state.display_timer_fired())
            .ok();
    }

    fn display_timer_fired(&mut self) -> TimeoutAction {
        let Some(after) = self.display_off_after() else {
            self.display_power.timer = None;
            return TimeoutAction::Drop;
        };
        // Something holding off idling postpones it by another
        // `display_off_after`; input since pushed the deadline back.
        if self.holding_off_idle() {
            self.display_power.last_input = Instant::now();
        }
        let deadline = self.display_power.last_input + after;
        if Instant::now() < deadline {
            return TimeoutAction::ToInstant(deadline);
        }
        self.display_power.timer = None;
        let on: Vec<Output> = self
            .outputs
            .iter()
            .filter(|o| o.enabled && !o.power.is_off())
            .map(|o| o.output.clone())
            .collect();
        if !on.is_empty() {
            eprintln!(
                "canoe: no input for {} s, turning the monitors off",
                after.as_secs()
            );
        }
        for output in on {
            self.turn_output_off(&output, OffBy::Idle);
        }
        TimeoutAction::Drop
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
        !off.is_empty()
    }

    /// Something other than input that should light the monitors: a
    /// program starting to hold off idling, a monitor connecting, waking
    /// from sleep, getting the display back from another VT.
    pub fn display_activity(&mut self, why: &str) {
        self.display_power.last_input = Instant::now();
        self.wake_displays(why);
        self.arm_display_timer();
    }

    /// Input came: note it, light the monitors if they are off, and say
    /// whether the input goes on to the focus and bindings.
    pub fn let_input_through(&mut self, input: UserInput) -> bool {
        self.note_activity();
        self.display_power.last_input = Instant::now();
        if self.release_swallowed(input) {
            return false;
        }
        if self.wake_displays("input") {
            self.display_power.swallow_until = Some(Instant::now() + WAKE_SWALLOW);
        }
        self.arm_display_timer();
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

    /// A program started holding off idling.
    pub fn idle_inhibitor_added(&mut self) {
        self.display_activity("a program holds off idling");
    }

    /// `display_off_after` may have changed: count it from the last input
    /// again, and light the monitors if it is 0 now.
    pub fn apply_display_off_config(&mut self) {
        if let Some(timer) = self.display_power.timer.take() {
            self.loop_handle.remove(timer);
        }
        if self.display_off_after().is_none() {
            self.wake_displays("display_off_after = 0");
        }
        self.arm_display_timer();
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
    /// first frame is on the screen.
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
    }

    /// A frame reached `output`'s screen: it is on, if it was waking.
    pub fn output_lit(&mut self, output: &Output) {
        if let Some(managed) = self.outputs.iter_mut().find(|o| &o.output == output) {
            if managed.power == Power::Waking {
                managed.power = Power::On;
            }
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
