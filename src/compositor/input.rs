//! Input: key and button bindings, pointer focus, and interactive
//! operations, routed the way River does for canoe's window manager.

use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
    KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent, Switch,
    SwitchState, SwitchToggleEvent,
};
use smithay::desktop::{layer_map_for_output, WindowSurfaceType};
use smithay::input::keyboard::{
    FilterResult, KeyboardTarget, Keycode, Layout, ModifiersState, XkbConfig,
};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent};
use smithay::output::Output;
use smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER};
use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraint};
use smithay::wayland::selection::data_device::DnDGrab;
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer as WlrLayer};

use super::display_power::UserInput;
use super::{KeyConsumer, LockState, State};
use crate::canoe::{self, PointerTarget};
use crate::config::{modifiers, KeyboardConfig, LayoutSwitch};

/// A relative motion: delta, unaccelerated delta, timestamp in µs.
pub type RelativeMotion = (Point<f64, Logical>, Point<f64, Logical>, u64);

/// What is under the pointer.
#[derive(Debug, Clone)]
pub enum Hit {
    /// A client's surface, with the global position of its origin.
    Client {
        surface: WlSurface,
        origin: Point<f64, Logical>,
        window: Option<canoe::WindowId>,
        layer: Option<WlSurface>,
    },
    /// One of the window manager's surfaces, with the pointer's position on
    /// it.
    Canoe {
        target: PointerTarget,
        local: Point<f64, Logical>,
        window: Option<canoe::WindowId>,
    },
    Nothing,
}

impl Hit {
    fn window(&self) -> Option<canoe::WindowId> {
        match self {
            Hit::Client { window, .. } | Hit::Canoe { window, .. } => *window,
            Hit::Nothing => None,
        }
    }
}

/// River's modifier bits for smithay's modifier state.
pub fn modifier_mask(mods: &ModifiersState) -> u32 {
    let mut mask = 0;
    if mods.shift {
        mask |= modifiers::SHIFT;
    }
    if mods.ctrl {
        mask |= modifiers::CTRL;
    }
    if mods.alt {
        mask |= modifiers::ALT;
    }
    if mods.logo {
        mask |= modifiers::SUPER;
    }
    if mods.iso_level3_shift {
        mask |= modifiers::MOD5;
    }
    mask
}

/// What a key press turned out to be.
enum KeyAction {
    Binding(usize, bool),
    SwitchVt(i32),
    CancelDrag,
}

impl State {
    pub fn process_input_event<B: InputBackend>(&mut self, event: InputEvent<B>) {
        // What lights the monitors, and may go nowhere for it.
        let input = match &event {
            InputEvent::Keyboard { event } => Some(UserInput::Key(
                event.key_code(),
                event.state() == KeyState::Pressed,
            )),
            InputEvent::PointerButton { event } => Some(UserInput::Button(
                event.button_code(),
                event.state() == ButtonState::Pressed,
            )),
            // Gestures, touch and tablets aren't passed on to clients yet,
            // but someone is at the computer all the same.
            InputEvent::PointerMotion { .. }
            | InputEvent::PointerMotionAbsolute { .. }
            | InputEvent::PointerAxis { .. }
            | InputEvent::GestureSwipeBegin { .. }
            | InputEvent::GestureSwipeUpdate { .. }
            | InputEvent::GestureSwipeEnd { .. }
            | InputEvent::GesturePinchBegin { .. }
            | InputEvent::GesturePinchUpdate { .. }
            | InputEvent::GesturePinchEnd { .. }
            | InputEvent::GestureHoldBegin { .. }
            | InputEvent::GestureHoldEnd { .. }
            | InputEvent::TouchDown { .. }
            | InputEvent::TouchMotion { .. }
            | InputEvent::TouchUp { .. }
            | InputEvent::TouchCancel { .. }
            | InputEvent::TouchFrame { .. }
            | InputEvent::TabletToolAxis { .. }
            | InputEvent::TabletToolProximity { .. }
            | InputEvent::TabletToolTip { .. }
            | InputEvent::TabletToolButton { .. } => Some(UserInput::Other),
            _ => None,
        };
        if input.is_some_and(|input| !self.let_input_through(input)) {
            return;
        }
        match event {
            InputEvent::Keyboard { event } => {
                let pressed = event.state() == KeyState::Pressed;
                self.on_key(event.key_code(), pressed, event.time_msec());
            }
            InputEvent::PointerMotion { event } => {
                let location = self.pointer_location + event.delta();
                self.on_pointer_motion(
                    location,
                    event.time_msec(),
                    Some((event.delta(), event.delta_unaccel(), event.time())),
                );
            }
            InputEvent::PointerMotionAbsolute { event } => {
                // Absolute devices (the nested window, tablets) map onto
                // the first output.
                let Some(area) = self
                    .active_outputs()
                    .next()
                    .and_then(|o| self.output_geometry(&o.output))
                else {
                    return;
                };
                let location = event.position_transformed(area.size) + area.loc.to_f64();
                self.on_pointer_motion(location, event.time_msec(), None);
            }
            InputEvent::PointerButton { event } => {
                let pressed = event.state() == ButtonState::Pressed;
                self.on_pointer_button(event.button_code(), pressed, event.time_msec());
            }
            InputEvent::PointerAxis { event } => {
                let source = event.source();
                let factor = self.context.borrow().config.scroll_factor;
                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    let amount = factor
                        * event.amount(axis).unwrap_or_else(|| {
                            event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0
                        });
                    if amount != 0.0 {
                        frame = frame.value(axis, amount);
                        if let Some(v120) = event.amount_v120(axis) {
                            frame = frame.v120(axis, v120 as i32);
                        }
                    } else if source == AxisSource::Finger {
                        frame = frame.stop(axis);
                    }
                }
                self.on_pointer_axis(frame);
            }
            InputEvent::SwitchToggle { event } if event.switch() == Some(Switch::Lid) => {
                self.set_lid(match event.state() {
                    SwitchState::On => super::output_profiles::Lid::Closed,
                    SwitchState::Off => super::output_profiles::Lid::Open,
                });
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Pointing devices

    /// Set the pointing devices up as `[mouse]` and `[touchpad]` say. Those
    /// that come later are set up as they come.
    pub fn apply_pointer_config(&mut self) {
        if let super::backend::Backend::Udev(ref mut data) = self.backend {
            data.configure_input_devices(&self.context.borrow().config);
        }
    }

    // ------------------------------------------------------------------
    // Keyboard

    /// Set the keyboard up as the `[keyboard]` settings say, if they changed
    /// since it last was. A new keymap starts out on its first layout.
    pub fn apply_keyboard_config(&mut self) {
        let config = self.context.borrow().config.keyboard.clone();
        let keyboard = self.seat.get_keyboard().unwrap();
        if (config.repeat_rate, config.repeat_delay)
            != (
                self.keyboard_config.repeat_rate,
                self.keyboard_config.repeat_delay,
            )
        {
            keyboard.change_repeat_info(config.repeat_rate, config.repeat_delay);
        }
        if !config.same_keymap(&self.keyboard_config) {
            if let Err(err) = keyboard.set_xkb_config(self, xkb_config(&config)) {
                eprintln!(
                    "canoe: keeping the keyboard layout, {} can't be loaded: {err}",
                    describe_keymap(&config)
                );
            }
        }
        // Even a keymap that failed is remembered, so it is only tried again
        // once it changes.
        self.keyboard_config = config;
    }

    /// Switch the keyboard to another layout of its keymap.
    pub fn switch_layout(&mut self, to: LayoutSwitch) {
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |mut xkb| match to {
            LayoutSwitch::Next => xkb.cycle_next_layout(),
            LayoutSwitch::Previous => xkb.cycle_prev_layout(),
            LayoutSwitch::Index(index) => {
                let count = xkb.xkb().lock().unwrap().layouts().count();
                if (index as usize) < count {
                    xkb.set_layout(Layout(index));
                }
            }
        });
    }

    pub fn on_key(&mut self, keycode: Keycode, pressed: bool, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.seat.get_keyboard().unwrap();
        // River matches bindings against the modifiers as they were before
        // this key changed them, so a binding on a modifier key itself (the
        // window switcher's commit on releasing Super) fires.
        let previous_mods = self.key_modifiers;
        // Like a client's key repeat, a repeating binding stops when another
        // key is pressed (and, by its timer, when its key is released).
        if pressed {
            self.stop_binding_repeat();
        }
        let state_key = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };

        let (filter, mods_changed) =
            keyboard.input_intercept(self, keycode, state_key, |state, _mods, handle| {
                if pressed {
                    let raw_current: Vec<u32> = handle.raw_syms().iter().map(|s| s.raw()).collect();
                    let translated: Vec<u32> =
                        handle.modified_syms().iter().map(|s| s.raw()).collect();
                    // Bindings name Latin keys, so on a layout without them
                    // (Cyrillic, Greek, ...) they match the key's symbol in
                    // the first layout that has a Latin one.
                    let raw: Vec<u32> = match handle.raw_latin_sym_or_raw_current_sym() {
                        Some(sym) => vec![sym.raw()],
                        None => raw_current.clone(),
                    };
                    for sym in &translated {
                        let vt = sym.wrapping_sub(xkbcommon::xkb::keysyms::KEY_XF86Switch_VT_1);
                        if vt < 12 {
                            state
                                .key_consumers
                                .insert(keycode, KeyConsumer::Binding(None));
                            return FilterResult::Intercept(Some(KeyAction::SwitchVt(
                                vt as i32 + 1,
                            )));
                        }
                    }
                    // Escape calls off a client's drag, as it does in-window
                    // drags in most programs; the client never sees it.
                    if translated.contains(&xkbcommon::xkb::keysyms::KEY_Escape)
                        && state.pointer_dragging()
                    {
                        state
                            .key_consumers
                            .insert(keycode, KeyConsumer::Binding(None));
                        return FilterResult::Intercept(Some(KeyAction::CancelDrag));
                    }
                    // Shift is what translation usually consumes.
                    let consumed = if raw_current != translated {
                        modifiers::SHIFT
                    } else {
                        0
                    };
                    if let Some(index) =
                        state.match_xkb_binding(&raw, &translated, previous_mods, consumed)
                    {
                        state
                            .key_consumers
                            .insert(keycode, KeyConsumer::Binding(Some(index)));
                        return FilterResult::Intercept(Some(KeyAction::Binding(index, true)));
                    }
                    state.key_consumers.insert(keycode, KeyConsumer::Client);
                    FilterResult::Forward
                } else {
                    match state.key_consumers.remove(&keycode) {
                        Some(KeyConsumer::Binding(Some(index))) => {
                            FilterResult::Intercept(Some(KeyAction::Binding(index, false)))
                        }
                        Some(KeyConsumer::Binding(None)) => FilterResult::Intercept(None),
                        // Releases without a press are dropped, as River does.
                        None => FilterResult::Intercept(None),
                        Some(KeyConsumer::Client) => FilterResult::Forward,
                    }
                }
            });
        let action = match filter {
            FilterResult::Forward => {
                keyboard.input_forward(self, keycode, state_key, serial, time, mods_changed);
                None
            }
            FilterResult::Intercept(action) => {
                // Like River, a key a binding consumes still updates the
                // focused client's modifiers, else a client focused while
                // a bound modifier is held (fuzzel opened with Super+Space)
                // never sees it released and takes every key for a shortcut.
                if mods_changed {
                    if let Some(focus) = keyboard.current_focus() {
                        let seat = self.seat.clone();
                        let mods = keyboard.modifier_state();
                        KeyboardTarget::modifiers(&focus, &seat, self, mods, serial);
                    }
                }
                action
            }
        };
        self.key_modifiers = modifier_mask(&keyboard.modifier_state());

        match action {
            Some(KeyAction::Binding(index, true)) => {
                self.xkb_binding_pressed(index);
                self.start_binding_repeat(keycode, index);
            }
            Some(KeyAction::Binding(index, false)) => self.xkb_binding_released(index),
            Some(KeyAction::SwitchVt(vt)) => super::backend::Backend::switch_vt(self, vt),
            Some(KeyAction::CancelDrag) => self.cancel_drag(time),
            None => {}
        }
    }

    /// Repeat the binding a key just pressed while it is held, at the
    /// keyboard's repeat rate, if the binding asks for that.
    fn start_binding_repeat(&mut self, keycode: Keycode, index: usize) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        use std::time::Duration;

        let (rate, delay) = (
            self.keyboard_config.repeat_rate,
            self.keyboard_config.repeat_delay,
        );
        if rate <= 0 || !self.xkb_binding_repeats(index) {
            return;
        }
        let interval = Duration::from_micros(1_000_000 / rate as u64);
        let timer = Timer::from_duration(Duration::from_millis(delay.max(0) as u64));
        let token = self.loop_handle.insert_source(timer, move |_, _, state| {
            // The key went to the binding and is still held.
            if state.key_consumers.get(&keycode) != Some(&KeyConsumer::Binding(Some(index))) {
                state.binding_repeat = None;
                return TimeoutAction::Drop;
            }
            state.xkb_binding_pressed(index);
            TimeoutAction::ToDuration(interval)
        });
        self.binding_repeat = token.ok();
    }

    /// Stop repeating a held key's binding.
    pub fn stop_binding_repeat(&mut self) {
        if let Some(token) = self.binding_repeat.take() {
            self.loop_handle.remove(token);
        }
    }

    // ------------------------------------------------------------------
    // Pointer

    /// Keep `location` within the output layout.
    fn clamp_to_outputs(&self, location: Point<f64, Logical>) -> Point<f64, Logical> {
        let areas: Vec<Rectangle<i32, Logical>> = self
            .active_outputs()
            .filter_map(|o| self.output_geometry(&o.output))
            .collect();
        if areas.is_empty() || areas.iter().any(|a| a.to_f64().contains(location)) {
            return location;
        }
        // Closest point on any output.
        let mut best = location;
        let mut best_distance = f64::MAX;
        for area in areas {
            let x = location
                .x
                .clamp(area.loc.x as f64, (area.loc.x + area.size.w) as f64 - 1.0);
            let y = location
                .y
                .clamp(area.loc.y as f64, (area.loc.y + area.size.h) as f64 - 1.0);
            let distance = (x - location.x).powi(2) + (y - location.y).powi(2);
            if distance < best_distance {
                best_distance = distance;
                best = (x, y).into();
            }
        }
        best
    }

    pub fn on_pointer_motion(
        &mut self,
        location: Point<f64, Logical>,
        time: u32,
        relative: Option<RelativeMotion>,
    ) {
        // Still goes through move_pointer: what is under a locked pointer
        // may have changed, which releases the lock.
        let location = if self.pointer_locked_to().is_some() {
            self.pointer_location
        } else {
            location
        };
        self.move_pointer(location, time, relative);
    }

    /// The surface that holds the pointer locked.
    fn pointer_locked_to(&self) -> Option<WlSurface> {
        let pointer = self.seat.get_pointer().unwrap();
        pointer.current_focus().filter(|surface| {
            with_pointer_constraint(surface, &pointer, |constraint| {
                constraint
                    .is_some_and(|c| c.is_active() && matches!(&*c, PointerConstraint::Locked(_)))
            })
        })
    }

    fn move_pointer(
        &mut self,
        location: Point<f64, Logical>,
        time: u32,
        relative: Option<RelativeMotion>,
    ) {
        let locked = self.pointer_locked_to();
        let location = self.clamp_to_outputs(location);
        self.pointer_location = location;
        let pointer = self.seat.get_pointer().unwrap();
        let serial = SERIAL_COUNTER.next_serial();

        if let Some(op) = self.pointer_op.as_ref() {
            let delta = location - op.start;
            pointer.motion(
                self,
                None,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
            self.wm_pointer_position(location.x.round() as i32, location.y.round() as i32);
            self.wm_op_delta(delta.x.round() as i32, delta.y.round() as i32);
            self.update_capture_cursors();
            self.queue_redraw_all();
            return;
        }

        let focus = self.update_pointer_target(location);
        self.retarget_drag(focus.as_ref().map(|(surface, _)| surface));
        if locked.is_none() || locked.as_ref() != focus.as_ref().map(|(surface, _)| surface) {
            pointer.motion(
                self,
                focus.clone(),
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
        }
        if let Some((delta, delta_unaccel, utime)) = relative {
            pointer.relative_motion(
                self,
                focus,
                &RelativeMotionEvent {
                    delta,
                    delta_unaccel,
                    utime,
                },
            );
        }
        pointer.frame(self);
        self.wm_pointer_position(location.x.round() as i32, location.y.round() as i32);
        self.update_capture_cursors();
        self.queue_redraw_all();
    }

    /// Work out what the pointer is over, tell the window manager about
    /// windows and its own surfaces the pointer entered or left, and return
    /// the client surface that gets pointer events.
    fn update_pointer_target(
        &mut self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        // A button held on one of the window manager's surfaces keeps
        // sending it the pointer's motion (an implicit grab).
        let hit = match self.canoe_grab {
            Some((target, window)) => match self.canoe_surface_origin(target) {
                Some(origin) => Hit::Canoe {
                    target,
                    local: location - origin,
                    window,
                },
                None => self.hit_test(location),
            },
            None => self.hit_test(location),
        };

        let window = hit.window();
        if window != self.pointer_window {
            if self.pointer_window.is_some() {
                self.wm_pointer_leave();
            }
            self.pointer_window = window;
            if let Some(id) = window {
                self.wm_pointer_enter(id);
            }
        }

        match hit {
            Hit::Canoe { target, local, .. } => {
                if target != self.pointer_canoe_target {
                    if self.pointer_canoe_target != PointerTarget::None {
                        self.canoe_pointer_leave();
                    }
                    self.pointer_canoe_target = target;
                    self.canoe_pointer_enter(target, local.x, local.y);
                } else {
                    self.canoe_pointer_motion(local.x, local.y);
                }
                None
            }
            Hit::Client {
                surface, origin, ..
            } => {
                self.leave_canoe_target();
                Some((surface, origin))
            }
            Hit::Nothing => {
                self.leave_canoe_target();
                None
            }
        }
    }

    pub fn leave_canoe_target(&mut self) {
        if self.pointer_canoe_target != PointerTarget::None {
            self.canoe_pointer_leave();
            self.pointer_canoe_target = PointerTarget::None;
        }
    }

    /// Whether the pointer is carrying a client's drag (rather than a finger).
    fn pointer_dragging(&self) -> bool {
        self.dnd.is_some()
            && self
                .seat
                .get_pointer()
                .and_then(|p| p.with_grab(|_, grab| grab.is::<DnDGrab<State>>()))
                .unwrap_or(false)
    }

    /// A drag offered to another surface than before: it hasn't chosen yet
    /// what a drop would do.
    fn retarget_drag(&mut self, surface: Option<&WlSurface>) {
        if let Some(dnd) = self.dnd.as_mut() {
            if dnd.target.as_ref() != surface {
                dnd.target = surface.cloned();
                dnd.action = DndAction::empty();
            }
        }
    }

    /// Call off a client's drag. Leaving the target first means ending the
    /// grab drops nothing: the source is told the drag was cancelled. The
    /// pointer stays with no client until it moves, so the release of the
    /// button still held goes nowhere.
    fn cancel_drag(&mut self, time: u32) {
        if !self.pointer_dragging() {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        self.retarget_drag(None);
        pointer.motion(
            self,
            None,
            &MotionEvent {
                location: self.pointer_location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        pointer.frame(self);
        self.queue_redraw_all();
    }

    /// Take pointer focus from clients, for the start of a pointer
    /// operation.
    pub fn clear_client_pointer_focus(&mut self) {
        let pointer = self.seat.get_pointer().unwrap();
        let location = self.pointer_location;
        let time = self.start_time.elapsed().as_millis() as u32;
        // A client asking to be moved or resized does so while a button
        // pressed on it is held, so Smithay's implicit grab still keeps
        // the pointer on it and would ignore the focus change below.
        if pointer.is_grabbed() {
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }
        pointer.motion(
            self,
            None,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }

    /// Move the pointer to `location` for the window manager, unless it is
    /// busy moving or resizing a window or carrying a drag, which would
    /// lose track of where they started.
    pub fn warp_pointer(&mut self, location: Point<f64, Logical>) {
        if self.pointer_op.is_some() || self.pointer_dragging() {
            return;
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        self.move_pointer(location, time, None);
    }

    /// Give pointer focus to what is under the pointer again. This isn't
    /// the user doing anything, so it doesn't count as activity.
    pub fn refresh_pointer_focus(&mut self) {
        let location = self.pointer_location;
        let time = self.start_time.elapsed().as_millis() as u32;
        self.move_pointer(location, time, None);
    }

    pub fn on_pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.seat.get_pointer().unwrap();
        if pressed {
            if !self.pressed_buttons.contains(&button) {
                self.pressed_buttons.push(button);
            }
        } else {
            self.pressed_buttons.retain(|&b| b != button);
        }
        let event = ButtonEvent {
            button,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
            serial,
            time,
        };

        if !pressed {
            if let Some(index) = self.button_consumers.remove(&button) {
                self.pointer_binding_event(index, false);
                self.check_op_release();
                return;
            }
        }

        if self.pointer_op.is_some() {
            // No client has pointer focus during the operation, so this
            // reaches none, but Smithay has to see the button go up:
            // otherwise it keeps the pointer grabbed for the client the
            // operation started on and the next click goes there.
            pointer.button(self, &event);
            pointer.frame(self);
            self.check_op_release();
            if self.pressed_buttons.is_empty() {
                self.canoe_grab = None;
            }
            return;
        }

        if pressed {
            // The window manager's pointer bindings come first.
            if self.lock_state == LockState::Unlocked && !pointer.is_grabbed() {
                if let Some(index) = self.match_pointer_binding(button, self.key_modifiers) {
                    self.button_consumers.insert(button, index);
                    self.pointer_binding_event(index, true);
                    return;
                }
            }

            let hit = match self.canoe_grab {
                Some((target, window)) => Hit::Canoe {
                    target,
                    local: (0.0, 0.0).into(),
                    window,
                },
                None => self.hit_test(self.pointer_location),
            };
            if !pointer.is_grabbed() {
                if let Some(window) = hit.window() {
                    self.wm_window_interaction(window, button);
                }
            }
            match hit {
                Hit::Canoe { target, window, .. } if !pointer.is_grabbed() => {
                    if matches!(target, PointerTarget::Desktop(_)) {
                        self.release_layer_focus_to_desktop();
                    }
                    self.canoe_grab = Some((target, window));
                    self.canoe_pointer_button(button, true);
                    return;
                }
                Hit::Client { ref layer, .. } => {
                    if let Some(layer) = layer.clone() {
                        if self.layer_interactivity(&layer) == Some(KeyboardInteractivity::OnDemand)
                        {
                            self.focus_layer_on_demand(&layer);
                        }
                    }
                }
                _ => {}
            }
        } else if self.canoe_grab.is_some() {
            if self.pressed_buttons.is_empty() {
                self.canoe_grab = None;
            }
            self.canoe_pointer_button(button, false);
            if self.pressed_buttons.is_empty() {
                // The surface under the pointer may have changed while the
                // button was held.
                self.refresh_pointer_focus();
            }
            return;
        }

        if pressed {
            if let Some(surface) = pointer.current_focus() {
                self.note_user_input(&surface);
            }
        }
        pointer.button(self, &event);
        pointer.frame(self);
    }

    /// All buttons are up during a pointer operation: tell the window
    /// manager once.
    pub(super) fn check_op_release(&mut self) {
        let release = match self.pointer_op.as_mut() {
            Some(op) if !op.released && self.pressed_buttons.is_empty() => {
                op.released = true;
                true
            }
            _ => false,
        };
        if release {
            self.wm_op_release();
        }
    }

    pub fn on_pointer_axis(&mut self, frame: AxisFrame) {
        if self.pointer_op.is_some() || self.canoe_grab.is_some() {
            return;
        }
        if self.pointer_canoe_target != PointerTarget::None {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    // ------------------------------------------------------------------
    // Hit testing

    fn layer_interactivity(&self, surface: &WlSurface) -> Option<KeyboardInteractivity> {
        self.outputs.iter().find_map(|o| {
            let map = layer_map_for_output(&o.output);
            let layer = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)?;
            Some(layer.cached_state().keyboard_interactivity)
        })
    }

    /// Where one of the window manager's surfaces has its origin, globally.
    pub fn canoe_surface_origin(&self, target: PointerTarget) -> Option<Point<f64, Logical>> {
        let context = self.context.borrow();
        let output_origin = |id: canoe::OutputId| {
            let out = context.outputs.get(&id)?;
            let out = out.borrow();
            Some(Point::<i32, Logical>::from((out.x, out.y)))
        };
        let origin = match target {
            PointerTarget::None => return None,
            PointerTarget::Desktop(id)
            | PointerTarget::MenuShield(id)
            | PointerTarget::SharePicker(id) => output_origin(id)?,
            PointerTarget::Menu => {
                let menu = context.window_menu.as_ref()?;
                output_origin(menu.output_id)?
                    + Point::<i32, Logical>::from((menu.origin_x, menu.origin_y))
            }
            PointerTarget::Titlebar(window_id) => {
                let window = self.window_by_id(window_id)?;
                let titlebar_offset = {
                    let w = context.windows.get(&window_id)?.borrow();
                    match w.titlebar.as_ref()?.surface.role() {
                        canoe::surface::Role::Decoration { offset, .. } => offset,
                        _ => return None,
                    }
                };
                window.pos + Point::<i32, Logical>::from(titlebar_offset)
            }
        };
        Some(origin.to_f64())
    }

    /// What is at `location`, topmost first.
    pub fn hit_test(&self, location: Point<f64, Logical>) -> Hit {
        let Some(output) = self.output_at(location) else {
            return Hit::Nothing;
        };
        let Some(managed) = self.managed_output(&output) else {
            return Hit::Nothing;
        };
        let output_id = managed.id;
        let output_geo = self.output_geometry(&output).unwrap();
        let output_loc = output_geo.loc.to_f64();

        if self.lock_state != LockState::Unlocked {
            // A lock surface gets the pointer once it shows something, see
            // `lock_surface_committed`.
            let lock = managed.lock_surface.as_ref().filter(|lock| {
                smithay::backend::renderer::utils::with_renderer_surface_state(
                    lock.wl_surface(),
                    |state| state.buffer().is_some(),
                )
                .unwrap_or(false)
            });
            return match lock {
                Some(lock) => Hit::Client {
                    surface: lock.wl_surface().clone(),
                    origin: output_loc,
                    window: None,
                    layer: None,
                },
                None => Hit::Nothing,
            };
        }

        // The window manager's overlays: the picker, the switcher's shield
        // and the menu.
        {
            let context = self.context.borrow();
            let local = location - output_loc;
            let (lx, ly) = (local.x.floor() as i32, local.y.floor() as i32);
            if let Some(picker) = context.share_picker.as_ref() {
                if let Some(surface) = picker.surfaces.iter().find(|s| s.output_id == output_id) {
                    if surface.surface.accepts_input_at(lx, ly) {
                        return Hit::Canoe {
                            target: PointerTarget::SharePicker(output_id),
                            local,
                            window: None,
                        };
                    }
                }
            }
            if let Some(shield) = context.window_menu_shield.as_ref() {
                if shield.output_id == output_id && shield.surface.accepts_input_at(lx, ly) {
                    return Hit::Canoe {
                        target: PointerTarget::MenuShield(output_id),
                        local,
                        window: None,
                    };
                }
            }
            if let Some(menu) = context.window_menu.as_ref() {
                if menu.output_id == output_id {
                    let menu_local = local
                        - Point::<f64, Logical>::from((menu.origin_x as f64, menu.origin_y as f64));
                    if menu
                        .surface
                        .accepts_input_at(menu_local.x.floor() as i32, menu_local.y.floor() as i32)
                    {
                        return Hit::Canoe {
                            target: PointerTarget::Menu,
                            local: menu_local,
                            window: None,
                        };
                    }
                }
            }
        }

        if let Some(hit) = self.layer_hit(&output, WlrLayer::Overlay, location) {
            return hit;
        }

        // X11 menus and tooltips.
        for (surface, loc) in self.x11_unmanaged_surfaces().into_iter().rev() {
            let origin = loc.to_f64();
            if let Some((surface, loc)) = smithay::desktop::utils::under_from_surface_tree(
                &surface,
                location - origin,
                (0, 0),
                WindowSurfaceType::ALL,
            ) {
                return Hit::Client {
                    surface,
                    origin: origin + loc.to_f64(),
                    window: None,
                    layer: None,
                };
            }
        }

        // A fullscreen window covers everything below the overlay layer.
        let fullscreen = self
            .windows
            .iter()
            .rev()
            .find(|w| !w.hidden && w.fullscreen == Some(managed.key));
        if let Some(window) = fullscreen {
            let origin = window.surface_origin(Some(output_geo.loc)).to_f64();
            return match window
                .window
                .surface_under(location - origin, WindowSurfaceType::ALL)
            {
                Some((surface, loc)) => Hit::Client {
                    surface,
                    origin: origin + loc.to_f64(),
                    window: Some(window.id),
                    layer: None,
                },
                None => Hit::Nothing,
            };
        }

        if let Some(hit) = self.layer_hit(&output, WlrLayer::Top, location) {
            return hit;
        }

        for window in self.windows.iter().rev() {
            // A fullscreen window shows on its output only, not where it
            // would be as a window, which may reach into other outputs.
            if window.hidden || window.fullscreen.is_some() {
                continue;
            }
            if let Some(hit) = self.window_hit(window, location) {
                return hit;
            }
        }

        if let Some(hit) = self.layer_hit(&output, WlrLayer::Bottom, location) {
            return hit;
        }

        // The desktop (icons, and the empty desktop's clicks).
        {
            let context = self.context.borrow();
            if let Some(out) = context.outputs.get(&output_id) {
                let out = out.borrow();
                if let Some(desktop) = out.desktop_surface.as_ref() {
                    let local = location - output_loc;
                    if desktop
                        .surface
                        .accepts_input_at(local.x.floor() as i32, local.y.floor() as i32)
                    {
                        return Hit::Canoe {
                            target: PointerTarget::Desktop(output_id),
                            local,
                            window: None,
                        };
                    }
                }
            }
        }

        if let Some(hit) = self.layer_hit(&output, WlrLayer::Background, location) {
            return hit;
        }
        Hit::Nothing
    }

    fn layer_hit(
        &self,
        output: &Output,
        layer: WlrLayer,
        location: Point<f64, Logical>,
    ) -> Option<Hit> {
        let output_loc = self.output_geometry(output)?.loc;
        let map = layer_map_for_output(output);
        let local = location - output_loc.to_f64();
        let surface = map.layer_under(layer, local)?;
        let geometry = map.layer_geometry(surface)?;
        let (wl_surface, loc) =
            surface.surface_under(local - geometry.loc.to_f64(), WindowSurfaceType::ALL)?;
        Some(Hit::Client {
            surface: wl_surface,
            origin: (output_loc + geometry.loc + loc).to_f64(),
            window: None,
            layer: Some(surface.wl_surface().clone()),
        })
    }

    /// The part of a window (popups, frame, content) at `location`.
    fn window_hit(
        &self,
        window: &super::ManagedWindow,
        location: Point<f64, Logical>,
    ) -> Option<Hit> {
        let origin = window.surface_origin(None).to_f64();
        // Popups are above everything else of the window.
        if let Some((surface, loc)) = window
            .window
            .surface_under(
                location - origin,
                WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE,
            )
            .filter(|(surface, _)| surface != window.wl_surface())
        {
            if !self.is_toplevel_subsurface(window, &surface) {
                return Some(Hit::Client {
                    surface,
                    origin: origin + loc.to_f64(),
                    window: Some(window.id),
                    layer: None,
                });
            }
        }

        // The frame drawn by the window manager.
        if window.ssd {
            let context = self.context.borrow();
            if let Some(w) = context.windows.get(&window.id) {
                let w = w.borrow();
                if let Some(titlebar) = w.titlebar.as_ref() {
                    if let canoe::surface::Role::Decoration { offset, .. } = titlebar.surface.role()
                    {
                        let frame_origin =
                            (window.pos + Point::<i32, Logical>::from(offset)).to_f64();
                        let local = location - frame_origin;
                        if titlebar
                            .surface
                            .accepts_input_at(local.x.floor() as i32, local.y.floor() as i32)
                        {
                            return Some(Hit::Canoe {
                                target: PointerTarget::Titlebar(window.id),
                                local,
                                window: Some(window.id),
                            });
                        }
                    }
                }
            }
        }

        // The content, minus what the window manager clipped away.
        let content = Rectangle::new(window.pos, window.window.geometry().size);
        let clip = window.content_clip;
        let visible = if clip.is_enabled() {
            Rectangle::new(
                window.pos + Point::<i32, Logical>::from((clip.x, clip.y)),
                smithay::utils::Size::<i32, Logical>::from((clip.width, clip.height)),
            )
        } else {
            content
        };
        if !visible.to_f64().contains(location) && clip.is_enabled() {
            return None;
        }
        let (surface, loc) = window.window.surface_under(
            location - origin,
            WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE,
        )?;
        Some(Hit::Client {
            surface,
            origin: origin + loc.to_f64(),
            window: Some(window.id),
            layer: None,
        })
    }

    /// Whether `surface` belongs to the toplevel's own surface tree (as
    /// opposed to a popup's).
    fn is_toplevel_subsurface(&self, window: &super::ManagedWindow, surface: &WlSurface) -> bool {
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        &root == window.wl_surface()
    }
}

/// The XKB names of `config`, with those that are unset left empty, so that
/// libxkbcommon takes them from `XKB_DEFAULT_*`.
pub fn xkb_config(config: &KeyboardConfig) -> XkbConfig<'_> {
    XkbConfig {
        rules: config.rules.as_deref().unwrap_or(""),
        model: config.model.as_deref().unwrap_or(""),
        layout: config.layout.as_deref().unwrap_or(""),
        variant: config.variant.as_deref().unwrap_or(""),
        options: config.options.clone(),
    }
}

/// The keymap `config` asks for, for messages.
pub fn describe_keymap(config: &KeyboardConfig) -> String {
    let names = [
        ("rules", &config.rules),
        ("model", &config.model),
        ("layout", &config.layout),
        ("variant", &config.variant),
        ("options", &config.options),
    ];
    let set: Vec<String> = names
        .iter()
        .filter_map(|(name, value)| value.as_ref().map(|value| format!("{name} {value:?}")))
        .collect();
    if set.is_empty() {
        "the default keymap".to_string()
    } else {
        format!("the keymap with {}", set.join(", "))
    }
}
