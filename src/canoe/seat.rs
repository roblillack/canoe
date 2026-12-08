//! Seat (input) management

#![allow(dead_code)]

use crate::binding::{Action, PointerBinding, XkbBinding};
use crate::config::{Mode, XCursorTheme};
use crate::wm::{CursorShape, Edges, SeatHandle};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Weak;
use std::time::{Duration, Instant};

use super::{OutputId, WindowId};

/// How soon a second click has to follow the first to make a double-click.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How many clicks a press makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Single,
    Double,
}

/// Tells double-clicks from single clicks on one kind of target, such as
/// desktop icons.
///
/// `T` says what was pressed. Two left presses in a row on the same target,
/// at most [`DOUBLE_CLICK`] apart, make a double-click. A press of another
/// button between them breaks it.
#[derive(Debug)]
pub struct Clicks<T> {
    last: Option<Press<T>>,
}

/// A press of a button on a target, and when it happened.
#[derive(Debug)]
struct Press<T> {
    target: T,
    button: u32,
    at: Instant,
}

impl<T: PartialEq> Press<T> {
    /// Whether this press makes a double-click with `last`: both are left
    /// presses on the same target, this one at most [`DOUBLE_CLICK`] later.
    fn doubles(&self, last: &Press<T>) -> bool {
        use crate::config::button::LEFT;
        matches!((last.button, self.button), (LEFT, LEFT))
            && self.target == last.target
            && self.at.duration_since(last.at) <= DOUBLE_CLICK
    }
}

impl<T> Default for Clicks<T> {
    fn default() -> Self {
        Clicks { last: None }
    }
}

impl<T: PartialEq> Clicks<T> {
    /// Records a press of `button` on `target` at `now`, and says how many
    /// clicks it makes. The press after a double-click starts a new one.
    pub fn press(&mut self, target: T, button: u32, now: Instant) -> Click {
        let press = Press {
            target,
            button,
            at: now,
        };
        match self.last.take() {
            Some(last) if press.doubles(&last) => Click::Double,
            _ => {
                self.last = Some(press);
                Click::Single
            }
        }
    }

    /// Forgets the last press, so the next one is a single click.
    pub fn forget(&mut self) {
        self.last = None;
    }
}

/// Seat identifier
pub type SeatId = usize;

/// A managed seat (input device group)
pub struct Seat {
    /// Unique seat ID
    pub id: SeatId,
    /// The compositor's seat
    pub rwm_seat: Option<SeatHandle>,
    /// Last cursor shape set for this seat while the pointer is on one of
    /// canoe's surfaces; reset when it moves on to a client
    pub cursor_shape: Option<CursorShape>,

    /// Current input mode
    pub mode: Mode,
    /// Whether focus is exclusive (layer shell has keyboard)
    pub focus_exclusive: bool,

    /// Pointer position
    pub pointer_x: i32,
    pub pointer_y: i32,
    /// Last pointer position in surface-local coordinates
    pub last_surface_x: i32,
    pub last_surface_y: i32,
    /// Pointer target for WM-owned surfaces
    pub pointer_target: PointerTarget,

    /// Window currently under the pointer
    pub window_below_pointer: Option<Weak<RefCell<super::Window>>>,

    /// Mouse button pressed for menu activation
    pub menu_click_button: Option<u32>,

    /// Clicks on the close buttons of windows
    pub close_clicks: Clicks<WindowId>,

    /// Clicks on desktop icons, by the window of the icon
    pub icon_clicks: Clicks<WindowId>,

    /// Clicks on the titlebars of windows
    pub titlebar_clicks: Clicks<WindowId>,

    /// Clicks on the edges of window frames
    pub edge_clicks: Clicks<(WindowId, Edges)>,

    /// Pending actions to execute during manage phase
    pub unhandled_actions: VecDeque<Action>,

    /// Active XKB bindings
    pub xkb_bindings: Vec<XkbBinding>,
    /// Active pointer bindings
    pub pointer_bindings: Vec<PointerBinding>,

    /// Whether this seat has been removed
    pub removed: bool,
}

impl Seat {
    /// Create a new seat
    pub fn new(id: SeatId) -> Self {
        Self {
            id,
            rwm_seat: None,
            cursor_shape: None,
            mode: Mode::Default,
            focus_exclusive: false,
            pointer_x: 0,
            pointer_y: 0,
            last_surface_x: 0,
            last_surface_y: 0,
            pointer_target: PointerTarget::None,
            window_below_pointer: None,
            menu_click_button: None,
            close_clicks: Clicks::default(),
            icon_clicks: Clicks::default(),
            titlebar_clicks: Clicks::default(),
            edge_clicks: Clicks::default(),
            unhandled_actions: VecDeque::new(),
            xkb_bindings: Vec::new(),
            pointer_bindings: Vec::new(),
            removed: false,
        }
    }

    /// Queue an action for execution during manage phase
    pub fn queue_action(&mut self, action: Action) {
        self.unhandled_actions.push_back(action);
    }

    /// Drain and return all pending actions
    pub fn drain_actions(&mut self) -> Vec<Action> {
        self.unhandled_actions.drain(..).collect()
    }

    /// Switch to a different input mode
    pub fn switch_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }

        self.mode = mode;
        self.enable_bindings_for_mode();
    }

    /// Enable the bindings of the seat's current mode and disable the rest.
    /// The compositor matches key and button presses against the enabled
    /// bindings.
    ///
    /// While a desktop icon is selected, the default mode's bindings stay
    /// active too (Super+Tab, Super+Space, Super+drag, ...), except for the
    /// chords the icon mode binds itself, such as Super+Up restoring the
    /// selected icon instead of maximizing.
    pub fn enable_bindings_for_mode(&mut self) {
        let mode = self.mode;
        let falls_back = mode == Mode::DesktopIcons;

        let xkb_own: Vec<_> = self
            .xkb_bindings
            .iter()
            .filter(|b| b.mode == mode)
            .map(|b| (b.keysym, b.modifiers, b.event))
            .collect();
        for binding in &mut self.xkb_bindings {
            binding.enabled = binding.mode == mode
                || (falls_back
                    && binding.mode == Mode::Default
                    && !xkb_own.contains(&(binding.keysym, binding.modifiers, binding.event)));
        }

        let pointer_own: Vec<_> = self
            .pointer_bindings
            .iter()
            .filter(|b| b.mode == mode)
            .map(|b| (b.button, b.modifiers, b.event))
            .collect();
        for binding in &mut self.pointer_bindings {
            binding.enabled = binding.mode == mode
                || (falls_back
                    && binding.mode == Mode::Default
                    && !pointer_own.contains(&(binding.button, binding.modifiers, binding.event)));
        }
    }

    /// The pointer position `(x, y)`.
    pub fn pointer(&self) -> (i32, i32) {
        (self.pointer_x, self.pointer_y)
    }

    /// Update pointer position
    pub fn update_pointer_position(&mut self, x: i32, y: i32) {
        self.pointer_x = x;
        self.pointer_y = y;
    }

    /// Focus a window
    pub fn focus_window(&self, window: &super::Window) {
        if let (Some(ref rwm_seat), Some(ref rwm_window)) = (&self.rwm_seat, &window.rwm_window) {
            rwm_seat.focus_window(rwm_window);
        }
    }

    /// Clear keyboard focus
    pub fn clear_focus(&self) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.clear_focus();
        }
    }

    /// Start a pointer operation
    pub fn start_pointer_op(&self) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.op_start_pointer();
        }
    }

    /// End a pointer operation
    pub fn end_pointer_op(&self) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.op_end();
        }
    }

    /// Set the XCursor theme for compositor-drawn cursors, using the
    /// defaults for unset parts.
    pub fn set_xcursor_theme(&self, theme: &XCursorTheme) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat
                .set_xcursor_theme(theme.name_or_default().to_string(), theme.size_or_default());
        }
    }

    /// Set the cursor shown over canoe's own surfaces and during pointer
    /// operations; `None` asks for the default arrow.
    pub fn set_cursor_shape(&mut self, shape: Option<CursorShape>) {
        let desired = shape.unwrap_or(CursorShape::Default);
        if self.cursor_shape == Some(desired) {
            return;
        }
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.set_cursor_shape(Some(desired));
        }
        self.cursor_shape = Some(desired);
    }

    /// Move the pointer to `(x, y)` in the global space.
    pub fn warp_pointer(&self, x: i32, y: i32) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.warp_pointer(x, y);
        }
    }

    /// Switch the keyboard to another of its layouts.
    pub fn switch_layout(&self, to: crate::config::LayoutSwitch) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.switch_layout(to);
        }
    }

    /// Hide the cursor while the pointer is on canoe's surfaces.
    pub fn hide_cursor(&mut self) {
        if let Some(ref rwm_seat) = self.rwm_seat {
            rwm_seat.set_cursor_shape(None);
        }
        self.cursor_shape = None;
    }

    /// Add an XKB binding
    pub fn add_xkb_binding(&mut self, binding: XkbBinding) {
        self.xkb_bindings.push(binding);
    }

    /// Add a pointer binding
    pub fn add_pointer_binding(&mut self, binding: PointerBinding) {
        self.pointer_bindings.push(binding);
    }

    /// Initialize all bindings (call after seat is fully set up)
    pub fn initialize_bindings(&mut self) {
        self.enable_bindings_for_mode();
    }
}

/// Pointer target for WM-owned surfaces
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerTarget {
    None,
    Desktop(OutputId),
    Menu,
    MenuShield(OutputId),
    SharePicker(OutputId),
    Titlebar(WindowId),
}

impl std::fmt::Debug for Seat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seat")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("pointer_x", &self.pointer_x)
            .field("pointer_y", &self.pointer_y)
            .field("focus_exclusive", &self.focus_exclusive)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::button::{LEFT, RIGHT};

    #[test]
    fn second_press_on_the_same_target_is_a_double_click() {
        let mut clicks = Clicks::default();
        let now = Instant::now();
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
        assert_eq!(clicks.press(1, LEFT, now + DOUBLE_CLICK), Click::Double);
        // The third press starts over.
        assert_eq!(clicks.press(1, LEFT, now + DOUBLE_CLICK), Click::Single);
        assert_eq!(clicks.press(1, LEFT, now + DOUBLE_CLICK), Click::Double);
    }

    #[test]
    fn press_on_another_target_or_too_late_is_a_single_click() {
        let mut clicks = Clicks::default();
        let now = Instant::now();
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
        assert_eq!(clicks.press(2, LEFT, now), Click::Single);
        let too_late = now + DOUBLE_CLICK + Duration::from_millis(1);
        assert_eq!(clicks.press(2, LEFT, too_late), Click::Single);
    }

    #[test]
    fn only_two_left_presses_in_a_row_make_a_double_click() {
        let mut clicks = Clicks::default();
        let now = Instant::now();
        assert_eq!(clicks.press(1, RIGHT, now), Click::Single);
        assert_eq!(clicks.press(1, RIGHT, now), Click::Single);
        // A right press between two left presses breaks the double-click.
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
        assert_eq!(clicks.press(1, RIGHT, now), Click::Single);
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
        assert_eq!(clicks.press(1, LEFT, now), Click::Double);
    }

    #[test]
    fn press_after_forgetting_is_a_single_click() {
        let mut clicks = Clicks::default();
        let now = Instant::now();
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
        clicks.forget();
        assert_eq!(clicks.press(1, LEFT, now), Click::Single);
    }
}
