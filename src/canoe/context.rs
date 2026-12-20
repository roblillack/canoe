//! Core context - central state management

use crate::binding::action::OutputDirection;
use crate::binding::{Action, Direction, PointerBinding, XkbBinding};
use crate::config::{load_config, Config, WindowDecoration};
use crate::rule;
use crate::wm::{
    Capabilities, CursorShape, Edges, OutputHandle, SeatHandle, WindowHandle, WindowManager,
};
use resvg::tiny_skia;

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};

use super::{
    MenuItem, Output, OutputId, Rect, Seat, SeatId, Window, WindowId, WindowMenu, WindowMenuMode,
};

/// Where a desktop icon found by app id comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum IconSource {
    /// `canoe/icons/` in the configuration directories
    User,
    /// The desktop entry named after the app id
    DesktopEntry,
}

/// What Super+D minimized: each window with the minimize sequence number it
/// got, and the window that had keyboard focus.
struct ShowDesktop {
    windows: Vec<(WindowId, u64)>,
    focused: Option<WindowId>,
}

/// What an output is known by, to find it again when it comes back as a new
/// output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct OutputName {
    /// The connector (e.g. "DP-1")
    connector: Option<String>,
    /// See [`Output::monitor`]
    monitor: Option<String>,
}

/// A window anchored to an output that went away, waiting to be placed on
/// one that is there.
struct OutputOrphan {
    window_id: WindowId,
    /// The output, to go back to it should it return while the session is
    /// locked
    output: OutputName,
    /// Where the output was: (x, y, width, height)
    output_rect: (i32, i32, i32, i32),
    /// The output's usable area
    area: (i32, i32, i32, i32),
    /// Whether the window was fullscreen on the output
    fullscreen: bool,
    /// Outputs from this ID on were added after the output went away.
    gone_before: OutputId,
}

impl OutputName {
    fn of(output: &Output) -> Self {
        Self {
            connector: output.name.clone(),
            monitor: output.monitor.clone(),
        }
    }
}

/// The outputs there were when the session was locked.
struct LockedOutputs {
    names: Vec<OutputName>,
    current: Option<OutputName>,
    last_focused: Option<OutputName>,
}

/// The central window manager context
pub struct Context {
    /// The compositor
    pub rwm: Option<WindowManager>,

    // Managed objects
    pub windows: HashMap<WindowId, Rc<RefCell<Window>>>,
    pub outputs: HashMap<OutputId, Rc<RefCell<Output>>>,
    pub seats: HashMap<SeatId, Rc<RefCell<Seat>>>,

    // Focus management
    pub focus_stack: Vec<WindowId>,
    pub focused_window: Option<WindowId>,
    last_focused_output: Option<OutputId>,

    // Current state
    pub current_output: Option<OutputId>,
    pub current_seat: Option<SeatId>,
    /// Output last announced to River as the default for layer-shell
    /// surfaces. See [`Context::sync_layer_shell_default_output`].
    layer_shell_default_output: Option<OutputId>,

    // ID generators
    next_window_id: WindowId,
    next_output_id: OutputId,
    next_seat_id: SeatId,
    next_minimize_seq: u64,
    /// Windows minimized by the last Super+D, for the next one to bring back.
    show_desktop: Option<ShowDesktop>,
    /// Iconlets whose icon the user activated, for the compositor to tell
    /// their clients.
    pub iconlet_activations: Vec<WindowId>,
    /// Items picked from icons' menus (xx-iconlet-v1), with the client's
    /// ids of them, to be sent to the windows' clients.
    pub icon_menu_actions: Vec<(WindowId, u32)>,
    /// Commands the user started, for the compositor to run with an
    /// activation token: the windows they open, or ask a running instance
    /// to bring back, come up.
    pub launches: Vec<Vec<String>>,

    // Configuration
    pub config: Config,
    /// Whether the config file is ignored (`--no-config`). Remembered so that
    /// reloads (SIGHUP) keep honoring it instead of suddenly reading the file.
    skip_config: bool,
    /// Set by [`Context::reload_config`] to re-apply window rules on the next
    /// `manage_start`. Window-management requests (e.g. `set_capabilities`) are
    /// only valid inside a manage sequence, so the actual work is deferred there
    /// rather than run directly in the SIGHUP handler.
    pending_reapply_rules: bool,
    /// Set by [`Context::reload_config`] to rebuild and re-register each seat's
    /// XKB key bindings on the next `manage_start`. Like rule re-application this
    /// is deferred because `river_xkb_binding_v1.enable`/`disable` are only valid
    /// inside a manage sequence, and recreating the binding objects also needs
    /// the Wayland queue handle that only the dispatch layer has.
    pending_rebind_xkb: bool,
    /// Set by the lock binding: the compositor starts the locker (see
    /// `State::start_locker`), which knows whether one has the session.
    pending_lock: bool,

    // Runtime state
    pub running: bool,
    pub session_locked: bool,
    /// The compositor turned the monitors off, or turned them on a moment
    /// ago. Many monitors look unplugged while off, and take a few seconds
    /// to come back: windows of outputs that went away wait for them.
    monitors_may_return: bool,
    /// The outputs at the time the session was locked, or the monitors
    /// were turned off. Monitors that go to sleep or are woken meanwhile,
    /// come back to how they were.
    locked_outputs: Option<LockedOutputs>,
    /// Set when the session is unlocked. The compositor drops keyboard focus
    /// on unlock, so the next manage sequence has to send it again.
    pending_unlock_focus: bool,
    startup_unminimize_done: bool,

    /// Output with active icon keyboard focus
    pub icon_focus_output: Option<OutputId>,
    /// The icon selection came from minimizing with a key binding and lasts
    /// only until the main modifier is released.
    icon_focus_until_release: bool,

    /// Cache for desktop icon images found by app id, keyed by (where they
    /// were looked up, app_id, size_px). `None` value means "looked up but
    /// not found" — avoids repeated disk lookups.
    icon_cache: HashMap<(IconSource, String, i32), Option<Rc<tiny_skia::Pixmap>>>,

    /// Window menu surface and state
    pub window_menu: Option<WindowMenu>,
    pub window_menu_mode: Option<WindowMenuMode>,
    /// The tooltip of the desktop icon under the pointer, while shown.
    pub icon_tooltip: Option<super::IconTooltip>,
    pub window_menu_shield: Option<super::ShieldSurface>,
    window_menu_alt_tab_stack: Option<Vec<WindowId>>,
    window_menu_alt_tab_focused: Option<WindowId>,
    window_menu_alt_tab_preview: Option<WindowId>,
    window_menu_alt_tab_preview_was_hidden: bool,

    /// The open screen-sharing picker, if any
    pub share_picker: Option<super::share_picker::SharePicker>,
    /// The last thing picked for sharing, see
    /// [`super::share_picker::REPEAT_CHOICE_WINDOW`]
    pub share_last_choice: Option<super::share_picker::LastChoice>,

    /// Outputs that moved since the last manage sequence: (id, dx, dy).
    pub pending_output_shifts: Vec<(OutputId, i32, i32)>,
    /// Outputs whose size changed since the last manage sequence:
    /// (id, old width, old height).
    pub pending_output_resizes: Vec<(OutputId, i32, i32)>,
    /// Outputs whose usable area changed since the last manage sequence,
    /// e.g. because a bar was started, stopped or resized.
    pub pending_usable_area_changes: Vec<OutputId>,
    /// Windows anchored to a removed output. They wait while the session
    /// is locked, for the output to come back.
    pending_output_orphans: Vec<OutputOrphan>,
    /// Windows fullscreen on a removed output (named) they are not anchored
    /// to. They wait while the session is locked, as orphans do.
    pending_fullscreen_exits: Vec<(WindowId, OutputName, OutputId)>,
    /// The primary output was chosen or came back: new windows go there
    /// (see [`Self::focus_output`]). Waits while the session is locked.
    pub pending_primary_output: Option<OutputId>,
    /// The primary output, if there is one: iconlets start there. Change it
    /// with [`Self::set_primary_output`].
    pub primary_output: Option<OutputId>,
    /// The primary output changed: move the iconlets there. Waits while the
    /// session is locked.
    pending_iconlet_move: bool,
}

impl Context {
    /// Create a new context with default configuration
    pub fn new(skip_config: bool) -> Self {
        Self {
            rwm: None,

            windows: HashMap::new(),
            outputs: HashMap::new(),
            seats: HashMap::new(),

            focus_stack: Vec::new(),
            focused_window: None,
            last_focused_output: None,

            current_output: None,
            current_seat: None,
            layer_shell_default_output: None,

            next_window_id: 0,
            next_output_id: 0,
            next_seat_id: 0,
            next_minimize_seq: 0,
            show_desktop: None,
            iconlet_activations: Vec::new(),
            icon_menu_actions: Vec::new(),
            launches: Vec::new(),

            config: load_config(skip_config),
            skip_config,
            pending_reapply_rules: false,
            pending_rebind_xkb: false,
            pending_lock: false,

            running: true,
            session_locked: false,
            monitors_may_return: false,
            locked_outputs: None,
            pending_unlock_focus: false,
            startup_unminimize_done: false,

            icon_focus_output: None,
            icon_focus_until_release: false,

            icon_cache: HashMap::new(),

            window_menu: None,
            window_menu_mode: None,
            icon_tooltip: None,
            window_menu_shield: None,
            window_menu_alt_tab_stack: None,
            window_menu_alt_tab_focused: None,
            window_menu_alt_tab_preview: None,
            window_menu_alt_tab_preview_was_hidden: false,

            share_picker: None,
            share_last_choice: None,

            pending_output_shifts: Vec::new(),
            pending_output_resizes: Vec::new(),
            pending_usable_area_changes: Vec::new(),
            pending_primary_output: None,
            primary_output: None,
            pending_iconlet_move: false,
            pending_output_orphans: Vec::new(),
            pending_fullscreen_exits: Vec::new(),
        }
    }

    /// Whether the configuration file can be loaded; see
    /// [`crate::config::check_config_file`].
    pub fn check_config_file(&self) -> Result<(), String> {
        crate::config::check_config_file(self.skip_config)
    }

    /// Re-read the configuration and apply it to the running session.
    ///
    /// Triggered by SIGHUP and `canoe reload`. The file is re-read honoring
    /// `--no-config`, then the parts that affect already-managed objects are
    /// refreshed: every titlebar is forced to repaint (the shadow and desktop
    /// caches already key on their inputs, so they repaint on their own) and
    /// the desktop is marked dirty. Window rules are re-applied via
    /// `set_capabilities` and friends, which are only valid inside a manage
    /// sequence, so that work is deferred to the next `manage_start` (see
    /// [`Context::pending_reapply_rules`]). The `manage_dirty` request kicks
    /// off that sequence; it is explicitly allowed outside a sequence for
    /// exactly this kind of out-of-band state change.
    ///
    /// The compositor applies the `[keyboard]` settings itself after this
    /// returns (see `State::apply_keyboard_config`).
    pub fn reload_config(&mut self) {
        self.config = load_config(self.skip_config);

        // Repainting only touches local buffers, so it is safe outside a manage
        // sequence. Force titlebars dirty since color changes are not otherwise
        // tracked as a repaint trigger.
        for window in self.windows.values() {
            if let Some(titlebar) = window.borrow_mut().titlebar.as_mut() {
                titlebar.dirty = true;
            }
        }
        self.mark_all_desktops_dirty();

        // Not manage-sequence-bound; apply immediately.
        let theme = self.config.xcursor_theme_resolved();
        for seat in self.seats.values() {
            seat.borrow().set_xcursor_theme(&theme);
        }

        // Re-applying rules and re-registering key bindings both send requests
        // that may only be made during a manage sequence; defer both to the next
        // manage_start. Rebinding every reload also lets `main_modifier` changes
        // take effect, not just `[hotkeys]` edits.
        self.pending_reapply_rules = true;
        self.pending_rebind_xkb = true;
        if let Some(ref rwm) = self.rwm {
            rwm.manage_dirty();
        }
    }

    /// Create a new window and add to context
    pub fn create_window(&mut self, rwm_window: WindowHandle) -> Rc<RefCell<Window>> {
        let id = self.next_window_id;
        self.next_window_id += 1;

        let mut window = Window::new(id);
        window.rwm_node = Some(rwm_window.node());
        window.rwm_window = Some(rwm_window);

        // Assign to the preferred output for new windows.
        let output_id = self.current_output_for_new_window();
        if let Some(output_id) = output_id {
            if let Some(output) = self.outputs.get(&output_id) {
                window.output = Some(Rc::downgrade(output));
            }
        }

        // Stacking WM: all windows are floating by default
        window.floating = true;

        let window = Rc::new(RefCell::new(window));
        self.windows.insert(id, window.clone());
        self.focus_stack.push(id);

        window
    }

    /// Remove a window from context
    pub fn destroy_window(&mut self, window_id: WindowId) {
        let was_focused = self.focused_window == Some(window_id);

        // Its icon's tooltip and menu go with it.
        if self
            .icon_tooltip
            .as_ref()
            .is_some_and(|t| t.window_id == window_id)
        {
            self.icon_tooltip = None;
        }
        if self.icon_menu_open(window_id) {
            self.close_window_menu();
        }

        self.focus_stack.retain(|&id| id != window_id);
        let was_minimized = self
            .windows
            .remove(&window_id)
            .is_some_and(|w| w.borrow().hidden);

        // A minimized window has a desktop icon: redraw without it, and
        // don't leave it selected for keyboard navigation.
        if was_minimized {
            for output in self.outputs.values() {
                if let Some(desktop) = output.borrow_mut().desktop_surface.as_mut() {
                    if desktop.selected_icon == Some(window_id) {
                        desktop.selected_icon = None;
                    }
                }
            }
            self.mark_all_desktops_dirty();
        }

        if let Some(picker) = self.share_picker.as_mut() {
            picker.remove_target(super::share_picker::ShareTarget::Window(window_id));
        }
        self.forget_share_choice(super::share_picker::ShareTarget::Window(window_id));

        if was_focused {
            self.focused_window = None;
            self.restore_focus_from_stack();
        }
    }

    /// Create a new output and add to context
    pub fn create_output(&mut self, rwm_output: OutputHandle) -> Rc<RefCell<Output>> {
        let id = self.next_output_id;
        self.next_output_id += 1;

        let mut output = Output::new(id);
        output.rwm_output = Some(rwm_output);

        let output = Rc::new(RefCell::new(output));
        self.outputs.insert(id, output.clone());

        // Set as current output if first
        if self.current_output.is_none() {
            self.current_output = Some(id);
        }

        output
    }

    /// Remove an output from context
    pub fn destroy_output(&mut self, output_id: OutputId) {
        let dead_rect = self.outputs.get(&output_id).map(|output| {
            let output = output.borrow();
            (output.x, output.y, output.width, output.height)
        });

        if let Some(output) = self.outputs.get(&output_id) {
            let dead_area = output.borrow().usable_area();
            let name = OutputName::of(&output.borrow());
            for (&window_id, window) in &self.windows {
                let anchored = window
                    .borrow()
                    .output
                    .as_ref()
                    .and_then(|o| o.upgrade())
                    .map(|o| o.borrow().id == output_id)
                    .unwrap_or(false);
                if anchored {
                    self.pending_output_orphans.push(OutputOrphan {
                        window_id,
                        output: name.clone(),
                        output_rect: dead_rect.unwrap_or(dead_area),
                        area: dead_area,
                        fullscreen: window.borrow().is_fullscreen_on(output_id),
                        gone_before: self.next_output_id,
                    });
                    window.borrow_mut().output = None;
                } else if window.borrow().is_fullscreen_on(output_id) {
                    // Fullscreen here at a client's request while anchored
                    // elsewhere: only the fullscreen state needs undoing.
                    self.pending_fullscreen_exits.push((
                        window_id,
                        name.clone(),
                        self.next_output_id,
                    ));
                }
            }
        }

        // Update current output if necessary. Windows orphaned by the removal
        // move to the current output, so prefer the removed one's neighbour.
        if self.current_output == Some(output_id) {
            self.current_output = dead_rect.and_then(|rect| self.nearest_output(rect, output_id));
        }
        // New windows open on the last focused output while nothing has
        // focus, so it must not keep naming the removed one.
        if self.last_focused_output == Some(output_id) {
            self.last_focused_output =
                dead_rect.and_then(|rect| self.nearest_output(rect, output_id));
        }
        // River forgets the default when its output goes away; the next
        // manage sequence announces the new one.
        if self.layer_shell_default_output == Some(output_id) {
            self.layer_shell_default_output = None;
        }

        self.outputs.remove(&output_id);

        if let Some(picker) = self.share_picker.as_mut() {
            picker.remove_target(super::share_picker::ShareTarget::Output(output_id));
            picker.surfaces.retain(|s| s.output_id != output_id);
        }
        self.forget_share_choice(super::share_picker::ShareTarget::Output(output_id));
    }

    /// Create a new seat and add to context
    pub fn create_seat(&mut self, rwm_seat: SeatHandle) -> Rc<RefCell<Seat>> {
        let id = self.next_seat_id;
        self.next_seat_id += 1;

        let mut seat = Seat::new(id);
        seat.rwm_seat = Some(rwm_seat);

        // Add default bindings
        self.setup_seat_bindings(&mut seat);

        let seat = Rc::new(RefCell::new(seat));
        self.seats.insert(id, seat.clone());

        // Set as current seat if first
        if self.current_seat.is_none() {
            self.current_seat = Some(id);
        }

        seat
    }

    /// Set up bindings for a seat
    fn setup_seat_bindings(&self, seat: &mut Seat) {
        use crate::binding::action::default_pointer_bindings;

        self.populate_xkb_bindings(seat);

        // Add pointer bindings
        for (mode, button, modifiers, action) in default_pointer_bindings(self.config.main_modifier)
        {
            seat.add_pointer_binding(PointerBinding::new(mode, button, modifiers, action));
        }

        seat.initialize_bindings();
    }

    /// Append the built-in XKB bindings plus any user-configured `[hotkeys]` to a
    /// seat. Existing bindings are left in place, so callers rebuilding the list
    /// (see [`Context::rebuild_xkb_bindings`]) must clear it first.
    fn populate_xkb_bindings(&self, seat: &mut Seat) {
        use crate::binding::action::default_xkb_bindings;
        use crate::binding::BindingEvent;
        use crate::config::{HotkeyAction, Mode};

        // User-configured hotkeys fire in the default mode on key press and take
        // precedence over any built-in binding sharing the same key + modifiers,
        // so collect their signatures and skip the colliding defaults rather than
        // registering two bindings for one chord.
        let user_chords: std::collections::HashSet<(u32, u32)> = self
            .config
            .hotkeys
            .iter()
            .map(|hotkey| (hotkey.keysym, hotkey.modifiers))
            .collect();

        for (mode, keysym, modifiers, action, event) in
            default_xkb_bindings(self.config.main_modifier)
        {
            if mode == Mode::Default
                && event == BindingEvent::Pressed
                && user_chords.contains(&(keysym, modifiers))
            {
                continue;
            }
            seat.add_xkb_binding(
                XkbBinding::new(mode, keysym, modifiers, action).with_event(event),
            );
        }

        // Add user-configured hotkeys (act on key press)
        for hotkey in &self.config.hotkeys {
            let action = match &hotkey.action {
                HotkeyAction::Spawn(argv) => Action::Spawn { argv: argv.clone() },
                HotkeyAction::SwitchLayout(to) => Action::SwitchLayout { to: *to },
                // Only keeps the built-in binding of its chord out, above.
                HotkeyAction::Unbound => continue,
            };
            seat.add_xkb_binding(
                XkbBinding::new(Mode::Default, hotkey.keysym, hotkey.modifiers, action)
                    .with_event(BindingEvent::Pressed)
                    .with_repeat(hotkey.repeat),
            );
        }
    }

    /// Rebuild a seat's in-memory XKB binding list from the current config and
    /// mark each enabled for the seat's current mode.
    ///
    /// This only refreshes the data; the caller must destroy the old protocol
    /// binding objects beforehand and create new ones afterward (that needs the
    /// Wayland queue handle, which lives in the dispatch layer). Pointer bindings
    /// are left untouched.
    pub fn rebuild_xkb_bindings(&self, seat: &mut Seat) {
        seat.xkb_bindings.clear();
        self.populate_xkb_bindings(seat);
        seat.enable_bindings_for_mode();
    }

    /// Take (and clear) the pending-XKB-rebind flag set by a config reload.
    pub fn take_pending_rebind_xkb(&mut self) -> bool {
        std::mem::take(&mut self.pending_rebind_xkb)
    }

    /// Take (and clear) the request to lock the screen from the lock binding.
    pub fn take_pending_lock(&mut self) -> bool {
        std::mem::take(&mut self.pending_lock)
    }

    /// Remove a seat from context
    #[allow(dead_code)] // the compositor has a single, permanent seat
    pub fn destroy_seat(&mut self, seat_id: SeatId) {
        // Update current seat if necessary
        if self.current_seat == Some(seat_id) {
            self.current_seat = self.seats.keys().find(|&&id| id != seat_id).copied();
        }

        self.seats.remove(&seat_id);
    }

    /// Apply rules to a newly created window
    pub fn apply_rules_to_window(&self, window: &mut Window) {
        let applied = rule::apply_rules(
            &self.config.rules,
            window.app_id.as_deref(),
            window.title.as_deref(),
            window.decoration_hint,
            window.parent.is_some(),
        );

        // Decoration hints (river_window_v1.decoration_hint):
        //   0 only_supports_csd, 1 prefers_csd, 2 prefers_ssd, 3 no_preference
        //
        // Canoe decorates every window that leaves it the choice. A window
        // that can't be asked keeps drawing its own decorations, unless a
        // rule forces SSD on it: a Wayland client offering no decoration
        // protocol (as libadwaita apps), or an X11 window that turned the
        // window manager's decorations off. So does a Wayland client asking
        // for client-side decorations (prefers_csd), at startup or later:
        // the clients that do mean it. Chromium with its own titlebar, say,
        // keeps drawing it whatever it is told, and winit programs ask to
        // hide their titlebar.
        let client_side = matches!(window.decoration_hint, Some(0 | 1));
        let decoration = if client_side && !applied.force_ssd {
            WindowDecoration::Csd
        } else {
            WindowDecoration::Ssd
        };
        // A hint or rule can change once the window is up, e.g. when the
        // client creates its decoration object after its toplevel.
        if window.decoration != Some(decoration) {
            let floating = window.decoration.is_some()
                && window.width > 0
                && window.height > 0
                && !window.maximized
                && window.snap_state.is_none()
                && matches!(window.fullscreen, super::window::FullscreenState::None);
            // A maximized or snapped window keeps its frame where it is and
            // makes room in it for the new decorations. GTK, for one, commits
            // a toplevel it wants maximized before asking for server-side
            // decorations, so it was sized for its own first.
            let snapped = window.decoration.is_some()
                && !window.position_undefined
                && (window.maximized || window.snap_state.is_some())
                && matches!(window.fullscreen, super::window::FullscreenState::None);
            let old_insets = self.frame_insets(window);
            window.decoration = Some(decoration);
            window.set_decoration(decoration);
            // A floating window is told the size it has along with its new
            // decorations: told to pick its own, Chromium keeps the window
            // geometry it had, which then takes in its own shadow too.
            if floating {
                window.propose_dimensions(window.width, window.height);
            } else if snapped {
                let (old_left, old_top, old_right, old_bottom) = old_insets;
                let (left, top, right, bottom) = self.frame_insets(window);
                let (width, height) = match window.proposed_dimensions() {
                    (w, h) if w > 0 && h > 0 => (w, h),
                    _ => (window.width, window.height),
                };
                if width > 0 && height > 0 {
                    window.set_position(window.x - old_left + left, window.y - old_top + top);
                    window.propose_dimensions(
                        (width + old_left + old_right - left - right).max(1),
                        (height + old_top + old_bottom - top - bottom).max(1),
                    );
                }
            }
        }
        window.set_swallow_top(applied.swallow_top.unwrap_or(0));

        // Inform the client which window-management capabilities apply.
        // Regular windows: full set.
        // Fixed-size toplevels: no maximize/fullscreen, but minimize stays.
        // Parented dialogs: close only.
        let caps = if window.has_minimize_button() && window.has_maximize_button() {
            Capabilities::WindowMenu
                | Capabilities::Maximize
                | Capabilities::Fullscreen
                | Capabilities::Minimize
        } else if window.has_minimize_button() {
            Capabilities::WindowMenu | Capabilities::Minimize
        } else {
            Capabilities::WindowMenu
        };
        window.set_capabilities(caps);
    }

    /// Focus a window
    pub fn focus(&mut self, window_id: WindowId) {
        // A focused window takes the keyboard from a selected desktop icon.
        if self.icon_focus_output.is_some() {
            if let Some(seat_id) = self.current_seat {
                self.exit_icon_focus(seat_id);
            } else {
                self.deselect_icon();
            }
        }

        // Unfullscreen the fullscreen windows that would cover the window
        // being focused: those fullscreen on its output. A fullscreen window on
        // another output stays, so a program can fill every output at once (as
        // Spectacle does to select a region). We cannot rely on
        // self.focused_window here because focus_preview (used during alt-tab)
        // may have already changed it.
        let focus_output = self
            .windows
            .get(&window_id)
            .and_then(|w| match &w.borrow().fullscreen {
                super::window::FullscreenState::Output(output) => {
                    output.upgrade().map(|output| output.borrow().id)
                }
                _ => None,
            })
            .or_else(|| self.output_for_window_id(window_id));
        let fullscreen_ids: Vec<WindowId> = self
            .windows
            .iter()
            .filter_map(|(&id, w)| {
                let covers = match &w.borrow().fullscreen {
                    super::window::FullscreenState::None => false,
                    super::window::FullscreenState::Window => true,
                    super::window::FullscreenState::Output(output) => {
                        match (output.upgrade(), focus_output) {
                            (Some(output), Some(focus_output)) => {
                                output.borrow().id == focus_output
                            }
                            _ => true,
                        }
                    }
                };
                (id != window_id && covers).then_some(id)
            })
            .collect();
        if !fullscreen_ids.is_empty() {
            for fs_id in &fullscreen_ids {
                if let Some(window) = self.windows.get(fs_id) {
                    let mut w = window.borrow_mut();
                    w.exit_fullscreen();
                    w.pending_unfullscreen_restore = true;
                }
            }
            if let Some(ref rwm) = self.rwm {
                rwm.manage_dirty();
            }
        }

        // Move to front of focus stack
        self.focus_stack.retain(|&id| id != window_id);
        self.focus_stack.insert(0, window_id);
        self.focused_window = Some(window_id);
        // The user has seen it now.
        if let Some(window) = self.windows.get(&window_id) {
            window.borrow_mut().urgent_since = None;
        }

        // Actually focus the window via seat
        if let (Some(window), Some(seat_id)) = (self.windows.get(&window_id), self.current_seat) {
            if let Some(seat) = self.seats.get(&seat_id) {
                seat.borrow().focus_window(&window.borrow());
            }
        }

        self.update_window_output_from_position(window_id);
        if let Some(output_id) = self.output_for_window_id(window_id) {
            self.set_window_output(window_id, output_id);
        }
    }

    fn focus_preview(&mut self, window_id: WindowId) {
        self.focused_window = Some(window_id);

        if let (Some(window), Some(seat_id)) = (self.windows.get(&window_id), self.current_seat) {
            if let Some(seat) = self.seats.get(&seat_id) {
                seat.borrow().focus_window(&window.borrow());
            }
        }
    }

    /// Mark a window as focused for rendering during an alt-tab preview without
    /// delivering real keyboard focus to it. Keyboard focus is cleared on the
    /// seat so that keys typed while the switcher menu is open are dropped by
    /// the compositor instead of being sent to the previewed window.
    fn focus_preview_visual(&mut self, window_id: WindowId) {
        self.focused_window = Some(window_id);

        if let Some(seat_id) = self.current_seat {
            if let Some(seat) = self.seats.get(&seat_id) {
                seat.borrow().clear_focus();
            }
        }
    }

    /// Focus the next/previous window
    pub fn focus_iter(&mut self, direction: Direction) {
        let current_output = match self.current_output.and_then(|id| self.outputs.get(&id)) {
            Some(o) => o.clone(),
            None => return,
        };
        let output = current_output.borrow();

        // Get visible windows on current output
        let visible: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| {
                let w = w.borrow();
                w.is_visible_on(&output) && !w.skips_switcher()
            })
            .map(|(&id, _)| id)
            .collect();

        if visible.is_empty() {
            return;
        }

        // Find current focused index
        let current_idx = self
            .focused_window
            .and_then(|id| visible.iter().position(|&wid| wid == id))
            .unwrap_or(0);

        // Calculate next index
        let next_idx = match direction {
            Direction::Forward => (current_idx + 1) % visible.len(),
            Direction::Reverse => {
                if current_idx == 0 {
                    visible.len() - 1
                } else {
                    current_idx - 1
                }
            }
        };

        self.focus(visible[next_idx]);
    }

    /// Arrange windows - stacking WM: do nothing, windows keep their positions
    pub fn arrange_output(&mut self, _output_id: OutputId) {
        // Stacking WM doesn't auto-arrange windows
        // New window positioning is handled in handle_window_event for Init
    }

    /// Execute an action
    pub fn execute_action(&mut self, action: Action, seat_id: SeatId) {
        match action {
            Action::Quit => {
                self.running = false;
            }
            Action::Close => {
                if let Some(window_id) = self.focused_window {
                    if let Some(window) = self.windows.get(&window_id) {
                        window.borrow().close();
                    }
                }
            }
            Action::Spawn { argv } => {
                self.launches.push(argv);
            }
            Action::SpawnShell { cmd } => {
                self.launches.push(shell_argv(&cmd));
            }
            Action::SpawnLauncher => {
                self.launches.push(self.config.launcher_cmd.clone());
            }
            Action::SpawnTerminal => {
                self.launches.push(self.config.terminal_cmd.clone());
            }
            Action::SpawnLock => {
                self.pending_lock = true;
            }
            Action::FocusIter { direction } => {
                self.focus_iter(direction);
            }
            Action::FocusOutput { direction } => {
                self.focus_output_toward(direction, seat_id);
            }
            Action::SendToOutput { direction } => {
                self.send_to_output(direction, seat_id);
            }
            Action::PointerMove => {
                self.start_pointer_move(seat_id);
            }
            Action::PointerResize => {
                self.start_pointer_resize(seat_id);
            }
            Action::SwitchMode { mode } => {
                if let Some(seat) = self.seats.get(&seat_id) {
                    seat.borrow_mut().switch_mode(mode);
                }
            }
            Action::SwitchLayout { to } => {
                if let Some(seat) = self.seats.get(&seat_id) {
                    seat.borrow().switch_layout(to);
                }
            }
            Action::ToggleFullscreen { in_window } => {
                self.toggle_fullscreen(in_window);
            }
            Action::HideFocused => {
                if let Some(window_id) = self.focused_window {
                    self.minimize_window(window_id, true);
                }
            }
            Action::HideFocusedApp => {
                if let Some(window_id) = self.focused_window {
                    self.minimize_app(window_id);
                }
            }
            Action::HideOtherApps => {
                if let Some(window_id) = self.focused_window {
                    self.minimize_other_apps(window_id);
                }
            }
            Action::ToggleShowDesktop => {
                self.toggle_show_desktop();
            }
            Action::SmartHideFocused => {
                let Some(window_id) = self.focused_window else {
                    return;
                };
                let Some(window) = self.windows.get(&window_id) else {
                    return;
                };
                // A pinned maximized window has no other size to go back to:
                // it is hidden right away.
                let (is_fullscreen, is_maximized) = {
                    let w = window.borrow();
                    let fullscreen = !matches!(w.fullscreen, super::window::FullscreenState::None);
                    (fullscreen, w.maximized && !w.is_pinned_maximized())
                };
                if is_fullscreen {
                    if let Some(window) = self.windows.get(&window_id) {
                        let mut w = window.borrow_mut();
                        w.exit_fullscreen();
                        w.pending_unfullscreen_restore = true;
                        if let Some(ref rwm) = self.rwm {
                            rwm.manage_dirty();
                        }
                    }
                    if let Some(output_id) = self.current_output {
                        self.arrange_output(output_id);
                    }
                } else if is_maximized {
                    self.unmaximize_window(window_id);
                } else {
                    self.minimize_window(window_id, true);
                }
            }
            Action::SmartSnapHalf { side } => {
                if let Some(window_id) = self.focused_window {
                    self.smart_snap_half(window_id, side);
                }
            }
            Action::MaximizeFocused => {
                // A fixed-size window offers no maximize button either: it
                // can't take the size, and maximized it would be pinned.
                let resizable = |id: &WindowId| {
                    self.windows
                        .get(id)
                        .is_some_and(|w| !w.borrow().is_fixed_size())
                };
                if let Some(window_id) = self.focused_window.filter(resizable) {
                    self.maximize_window(window_id);
                }
            }
            Action::ActivateMenuHovered => {
                if self.window_menu_mode == Some(WindowMenuMode::Pointer)
                    && self
                        .window_menu
                        .as_ref()
                        .and_then(|menu| menu.hovered)
                        .is_some()
                {
                    self.activate_menu_hovered();
                }
            }
            // Cycling opens, re-renders and previews the switcher, all of which
            // happens in the dispatch layer as soon as the key is pressed.
            Action::WindowMenuCycle { .. } | Action::WindowMenuCycleApp => {}
            Action::WindowMenuCommit => {
                if self.window_menu_mode == Some(WindowMenuMode::AltTab) {
                    if self
                        .window_menu
                        .as_ref()
                        .and_then(|menu| menu.hovered)
                        .is_some()
                    {
                        self.activate_menu_hovered();
                    } else {
                        self.close_window_menu();
                    }
                }
                // The same key release ends an icon selection made by
                // minimizing a window.
                self.end_icon_focus_on_release(seat_id);
            }
            Action::WindowMenuCancel => {
                if self.window_menu_mode == Some(WindowMenuMode::AltTab) {
                    self.close_window_menu();
                }
            }
            Action::ClearFocus => {
                self.clear_keyboard_focus();
            }
            Action::RestoreFocus => {
                self.restore_focus_from_stack();
            }
            Action::IconSelectNext => {
                self.icon_navigate(1, 0);
            }
            Action::IconSelectPrev => {
                self.icon_navigate(-1, 0);
            }
            Action::IconSelectUp => {
                self.icon_navigate(0, -1);
            }
            Action::IconSelectDown => {
                self.icon_navigate(0, 1);
            }
            Action::IconActivate => {
                self.icon_activate(seat_id);
            }
            Action::IconCancel => {
                self.exit_icon_focus(seat_id);
                // Back to the windows, e.g. after minimizing one by mistake.
                if self.focused_window.is_none() {
                    self.restore_focus_from_stack();
                }
            }
            // The picker answers over IPC and redraws its overlay, both of
            // which happen in the dispatch layer as soon as the key is pressed.
            Action::SharePickerConfirm
            | Action::SharePickerCancel
            | Action::SharePickerNext
            | Action::SharePickerPrev => {}
            Action::CustomFn { func, ref arg } => {
                let state = self.get_state();
                func(&state, arg);
            }
        }
    }

    /// Get current state for custom actions
    pub fn get_state(&self) -> crate::binding::State {
        crate::binding::State {}
    }

    /// Spawn a command
    pub fn spawn(&self, argv: &[String]) {
        self.spawn_with_token(argv, None);
    }

    /// Spawn a command the user started, with the xdg-activation token
    /// for the window it opens or asks to be activated, as launchers pass
    /// one (and the startup id X11 programs take).
    pub fn spawn_with_token(&self, argv: &[String], activation_token: Option<&str>) {
        if argv.is_empty() {
            return;
        }

        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());

        if let Some(ref dir) = self.config.working_directory {
            cmd.current_dir(dir);
        }

        for (key, value) in &self.config.env {
            cmd.env(key, value);
        }

        // Protocol note: propagate the theme to spawned clients so
        // client-rendered cursors match compositor-rendered ones.
        // Unset parts stay unset, leaving clients their own defaults.
        let theme = self.config.xcursor_theme_resolved();
        if let Some(name) = &theme.name {
            cmd.env("XCURSOR_THEME", name);
        }
        if let Some(size) = theme.size {
            cmd.env("XCURSOR_SIZE", size.to_string());
        }
        // Not passed on from our own environment: a token is good once.
        cmd.env_remove("XDG_ACTIVATION_TOKEN");
        cmd.env_remove("DESKTOP_STARTUP_ID");
        if let Some(token) = activation_token {
            cmd.env("XDG_ACTIVATION_TOKEN", token);
            cmd.env("DESKTOP_STARTUP_ID", token);
        }

        // Its own session, so it outlives us. Everything else is prepared
        // before the fork: canoe has threads (the GL driver's, at least),
        // and a child that allocates before exec can deadlock on a lock
        // one of them held, keeping our sockets (and a nested session's
        // host window) alive forever.
        unsafe {
            cmd.pre_exec(|| {
                let _ = nix::unistd::setsid();
                Ok(())
            });
        }

        // The SIGCHLD handler reaps it.
        if let Err(e) = cmd.spawn() {
            eprintln!("canoe: failed to spawn {:?}: {e}", argv);
        }
    }

    /// Spawn a shell command
    pub fn spawn_shell(&self, cmd: &str) {
        self.spawn(&shell_argv(cmd));
    }

    /// Make `output_id` the output new windows open on: focus its topmost
    /// window, or no window at all if it has none, so that new windows
    /// don't follow a focused window elsewhere.
    pub fn focus_output(&mut self, output_id: OutputId) {
        if !self.outputs.contains_key(&output_id) {
            return;
        }
        self.current_output = Some(output_id);
        self.last_focused_output = Some(output_id);
        let focused_here = self
            .focused_window
            .and_then(|id| self.output_for_window_id(id))
            == Some(output_id);
        if focused_here {
            return;
        }
        let top = self.stacking_order().into_iter().find(|&id| {
            self.output_for_window_id(id) == Some(output_id)
                && self
                    .windows
                    .get(&id)
                    .is_some_and(|w| !w.borrow().skips_switcher())
        });
        match top {
            Some(window_id) => self.focus(window_id),
            None => self.clear_keyboard_focus(),
        }
    }

    /// Focus the output next to the current one in `direction` (see
    /// [`output_toward`]): its last focused window, or none if it shows no
    /// window, and put the pointer in its middle so it is where the
    /// keyboard is.
    fn focus_output_toward(&mut self, direction: OutputDirection, seat_id: SeatId) {
        let Some(target) = self
            .window_list_output()
            .and_then(|from| self.output_next_to(from, direction))
        else {
            return;
        };

        self.focus_output(target);
        let (x, y, width, height) = output_rect(&self.outputs[&target]);
        if let Some(seat) = self.seats.get(&seat_id) {
            seat.borrow().warp_pointer(x + width / 2, y + height / 2);
        }
    }

    /// The output next to `from` in `direction` (see [`output_toward`]).
    fn output_next_to(&self, from: OutputId, direction: OutputDirection) -> Option<OutputId> {
        let from_rect = output_rect(self.outputs.get(&from)?);
        let others: Vec<(OutputId, OutputRect)> = self
            .outputs
            .iter()
            .filter(|&(&id, _)| id != from)
            .map(|(&id, output)| (id, output_rect(output)))
            .collect();
        output_toward(from_rect, &others, direction)
    }

    /// Send the focused window, or the selected desktop icon, to the output
    /// next to its own in `direction`, and the pointer along: to the same
    /// spot on the window if it was on it, else to the output's middle.
    fn send_to_output(&mut self, direction: OutputDirection, seat_id: SeatId) {
        if let Some(window_id) = self.focused_window {
            let before = self.window_rects(window_id);
            if let Some((target, after)) = self.send_window_to_output(window_id, direction) {
                self.carry_pointer(seat_id, target, before.zip(after));
            }
        } else if let Some(window_id) = self.selected_icon_window() {
            // A selected desktop icon goes along with its window, and stays
            // selected on the other output.
            if let Some((target, _)) = self.send_window_to_output(window_id, direction) {
                self.current_output = Some(target);
                self.last_focused_output = Some(target);
                if !self.select_icon_of_hidden_window(window_id) {
                    if let Some(seat_id) = self.current_seat {
                        self.exit_icon_focus(seat_id);
                    }
                }
                self.carry_pointer(seat_id, target, None);
            }
        }
    }

    /// The rectangles a window covers on screen, decorations included and
    /// not: the whole output for a fullscreen one. None while it's hidden.
    fn window_rects(&self, window_id: WindowId) -> Option<(OutputRect, OutputRect)> {
        let w = self.windows.get(&window_id)?.borrow();
        if w.hidden {
            return None;
        }
        if !matches!(w.fullscreen, super::window::FullscreenState::None) {
            let rect = output_rect(&w.output.as_ref()?.upgrade()?);
            return Some((rect, rect));
        }
        Some((w.frame_rect(&self.config.ui), (w.x, w.y, w.width, w.height)))
    }

    /// Move the pointer along with a window sent to `target`: given its
    /// frame and content before and its content after, to the same spot on
    /// the frame if it is on it, else to the middle of `target`.
    fn carry_pointer(
        &self,
        seat_id: SeatId,
        target: OutputId,
        moved: Option<((OutputRect, OutputRect), OutputRect)>,
    ) {
        let Some(seat) = self.seats.get(&seat_id) else {
            return;
        };
        let pointer = {
            let seat = seat.borrow();
            (seat.pointer_x, seat.pointer_y)
        };
        let spot = moved
            .and_then(|((frame, content), after)| carried_point(pointer, frame, content, after));
        let Some((x, y)) = spot.or_else(|| {
            let (x, y, width, height) = output_rect(self.outputs.get(&target)?);
            Some((x + width / 2, y + height / 2))
        }) else {
            return;
        };
        seat.borrow().warp_pointer(x, y);
    }

    /// Move a window to the output next to its own in `direction`, keeping
    /// its place relative to the output. Returns that output, and where the
    /// window's content is now if known: the whole output for a fullscreen
    /// window.
    fn send_window_to_output(
        &mut self,
        window_id: WindowId,
        direction: OutputDirection,
    ) -> Option<(OutputId, Option<OutputRect>)> {
        let current_output_id = self
            .windows
            .get(&window_id)
            .and_then(|window| {
                window
                    .borrow()
                    .output
                    .as_ref()
                    .and_then(|output| output.upgrade())
            })
            .map(|output| output.borrow().id)
            .or(self.current_output)?;
        let target_output_id = self.output_next_to(current_output_id, direction)?;

        let (old_area, new_area, window_rect, fullscreen) = {
            let window = self.windows.get(&window_id)?;
            let w = window.borrow();
            let old_area = self.outputs.get(&current_output_id)?.borrow().usable_area();
            let new_area = self.outputs.get(&target_output_id)?.borrow().usable_area();
            (
                old_area,
                new_area,
                super::window::SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                },
                w.fullscreen.clone(),
            )
        };

        if matches!(fullscreen, super::window::FullscreenState::Output(_)) {
            self.set_window_output(window_id, target_output_id);
            if let (Some(window), Some(output)) = (
                self.windows.get(&window_id),
                self.outputs.get(&target_output_id),
            ) {
                let mut w = window.borrow_mut();
                if let Some(ref rwm_output) = output.borrow().rwm_output {
                    w.fullscreen_on(rwm_output);
                    w.fullscreen = super::window::FullscreenState::Output(Rc::downgrade(output));
                }
            }

            // Rearrange both outputs
            if let Some(current_id) = self.current_output {
                self.arrange_output(current_id);
            }
            self.arrange_output(target_output_id);
            let rect = output_rect(self.outputs.get(&target_output_id)?);
            return Some((target_output_id, Some(rect)));
        }

        if old_area.2 <= 0 || old_area.3 <= 0 || new_area.2 <= 0 || new_area.3 <= 0 {
            self.set_window_output(window_id, target_output_id);
            return Some((target_output_id, None));
        }

        let moved = self.relocate_window(window_id, window_rect, old_area, target_output_id, false);

        // Rearrange both outputs
        if let Some(current_id) = self.current_output {
            self.arrange_output(current_id);
        }
        self.arrange_output(target_output_id);
        Some((
            target_output_id,
            Some((moved.x, moved.y, moved.width, moved.height)),
        ))
    }

    pub(crate) fn update_window_output_from_position(&mut self, window_id: WindowId) {
        let (current_output_id, rect_output_id) = {
            let Some(window) = self.windows.get(&window_id) else {
                return;
            };
            let w = window.borrow();
            if w.position_undefined || w.width <= 0 || w.height <= 0 {
                return;
            }
            let current_output_id = w
                .output
                .as_ref()
                .and_then(|output| output.upgrade())
                .map(|output| output.borrow().id);
            let rect_output_id = self.output_for_window_rect(&w);
            (current_output_id, rect_output_id)
        };

        let Some(new_output_id) = rect_output_id else {
            return;
        };

        if current_output_id == Some(new_output_id) {
            return;
        }

        self.set_window_output(window_id, new_output_id);
    }

    pub(crate) fn update_window_output_from_pointer(
        &mut self,
        seat_id: SeatId,
        pointer_x: i32,
        pointer_y: i32,
    ) {
        let Some(output_id) = self.output_at_point(pointer_x, pointer_y) else {
            return;
        };

        let Some(window_id) = self.focused_window else {
            return;
        };

        let Some(window) = self.windows.get(&window_id) else {
            return;
        };

        let w = window.borrow();
        let is_move = match &w.operator {
            super::window::Operator::Move { seat, .. } => {
                seat.as_ref()
                    .and_then(|op_seat| op_seat.upgrade().map(|seat| seat.borrow().id == seat_id))
                    == Some(true)
            }
            _ => false,
        };
        if !is_move {
            return;
        }

        let current_output_id = w
            .output
            .as_ref()
            .and_then(|output| output.upgrade())
            .map(|output| output.borrow().id);
        if current_output_id == Some(output_id) {
            return;
        }

        drop(w);
        self.set_window_output(window_id, output_id);
    }

    pub(crate) fn assign_output_for_window(&mut self, window_id: WindowId) {
        let output_id = self.preferred_output_for_window_id(window_id);
        if let Some(output_id) = output_id {
            self.set_window_output(window_id, output_id);
        }
    }

    fn output_for_window_rect(&self, window: &Window) -> Option<OutputId> {
        let wx1 = window.x;
        let wy1 = window.y;
        let wx2 = window.x + window.width;
        let wy2 = window.y + window.height;

        let mut best: Option<(OutputId, i64)> = None;
        for (id, output) in &self.outputs {
            let out = output.borrow();
            let ox1 = out.x;
            let oy1 = out.y;
            let ox2 = out.x + out.width;
            let oy2 = out.y + out.height;
            let overlap_w = (wx2.min(ox2) - wx1.max(ox1)).max(0) as i64;
            let overlap_h = (wy2.min(oy2) - wy1.max(oy1)).max(0) as i64;
            let area = overlap_w * overlap_h;
            if area <= 0 {
                continue;
            }
            if best.is_none_or(|(_, best_area)| area > best_area) {
                best = Some((*id, area));
            }
        }

        let best_id = best.map(|(id, _)| id);
        if best_id.is_some() {
            return best_id;
        }

        let center_x = window.x + (window.width / 2);
        let center_y = window.y + (window.height / 2);
        self.output_at_point(center_x, center_y)
    }

    fn output_at_point(&self, x: i32, y: i32) -> Option<OutputId> {
        self.outputs.iter().find_map(|(id, output)| {
            if output.borrow().contains_point(x, y) {
                Some(*id)
            } else {
                None
            }
        })
    }

    /// Tell River which output new layer surfaces without an explicit output
    /// (e.g. fuzzel) should appear on, if `current_output` changed since the
    /// last announcement. `set_default` is only valid inside a manage
    /// sequence, so this must only be called from `handle_manage_start`.
    fn sync_layer_shell_default_output(&mut self) {
        let Some(output_id) = self.current_output else {
            return;
        };
        if self.layer_shell_default_output == Some(output_id) {
            return;
        }
        let Some(output) = self.outputs.get(&output_id) else {
            return;
        };
        if let Some(ref rwm_output) = output.borrow().rwm_output {
            rwm_output.set_default_layer_output();
            self.layer_shell_default_output = Some(output_id);
        }
    }

    fn set_window_output(&mut self, window_id: WindowId, output_id: OutputId) {
        if let (Some(window), Some(output)) =
            (self.windows.get(&window_id), self.outputs.get(&output_id))
        {
            window.borrow_mut().output = Some(Rc::downgrade(output));
            if self.focused_window == Some(window_id) {
                self.current_output = Some(output_id);
                self.last_focused_output = Some(output_id);
            }
        }
    }

    fn preferred_output_for_window_id(&self, window_id: WindowId) -> Option<OutputId> {
        if let Some(output_id) = self.iconlet_output(window_id) {
            return Some(output_id);
        }
        let window = self.windows.get(&window_id)?;
        let w = window.borrow();
        if let Some(parent_id) = w.parent {
            if let Some(parent_output) = self.parent_output_if_visible(parent_id) {
                return Some(parent_output);
            }
        }
        self.current_output_for_new_window()
    }

    /// Make `output_id` the primary output, or none. Iconlets move to a new
    /// primary output in the next manage sequence. Returns whether anything
    /// changed, which then needs one.
    pub fn set_primary_output(&mut self, output_id: Option<OutputId>) -> bool {
        if self.primary_output == output_id {
            return false;
        }
        self.primary_output = output_id;
        self.pending_iconlet_move |= output_id.is_some();
        true
    }

    /// Move every iconlet that is elsewhere to the primary output, keeping
    /// its place relative to the output.
    fn move_iconlets_to_primary_output(&mut self) {
        let Some(target_id) = self
            .primary_output
            .filter(|id| self.outputs.contains_key(id))
        else {
            return;
        };
        let iconlets: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| w.borrow().iconlet)
            .map(|(&id, _)| id)
            .collect();
        let mut moved = false;
        for window_id in iconlets {
            let (rect, unplaced, source) = {
                let w = self.windows[&window_id].borrow();
                let source = w
                    .output
                    .as_ref()
                    .and_then(|o| o.upgrade())
                    .map(|o| o.borrow().id);
                let rect = super::window::SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                };
                (rect, w.position_undefined, source)
            };
            if source == Some(target_id) {
                continue;
            }
            moved = true;
            let old_area = source
                .and_then(|id| self.outputs.get(&id))
                .map(|output| output.borrow().usable_area());
            match old_area {
                Some(old_area) if !unplaced => {
                    self.relocate_window(window_id, rect, old_area, target_id, false);
                }
                // Not placed yet: placement uses the new output.
                _ => self.set_window_output(window_id, target_id),
            }
        }
        if moved {
            self.mark_all_desktops_dirty();
        }
    }

    /// The output an iconlet starts on: the primary one, wherever the focus
    /// is. `None` if `window_id` is no iconlet or there is no primary output.
    fn iconlet_output(&self, window_id: WindowId) -> Option<OutputId> {
        let output_id = self
            .primary_output
            .filter(|id| self.outputs.contains_key(id))?;
        self.windows
            .get(&window_id)?
            .borrow()
            .iconlet
            .then_some(output_id)
    }

    fn parent_output_if_visible(&self, parent_id: WindowId) -> Option<OutputId> {
        let parent = self.windows.get(&parent_id)?;
        let p = parent.borrow();
        if p.hidden {
            return None;
        }
        self.output_for_window_rect(&p)
    }

    fn current_output_for_new_window(&self) -> Option<OutputId> {
        let focused_output = self
            .focused_window
            .and_then(|window_id| self.output_for_window_id(window_id));

        focused_output
            .or(self.last_focused_output)
            .or(self.current_output)
    }

    fn clear_keyboard_focus(&mut self) {
        self.focused_window = None;
        if let Some(seat_id) = self.current_seat {
            if let Some(seat) = self.seats.get(&seat_id) {
                seat.borrow().clear_focus();
            }
        }
    }

    /// Record that the session is locked, and the outputs there are, to
    /// get back to when it is unlocked.
    pub fn handle_session_locked(&mut self) {
        self.session_locked = true;
        self.remember_outputs_while_away();
    }

    /// Record whether monitors that went away may still come back (see
    /// `monitors_may_return`), and if so the outputs there are, to get back
    /// to once they did.
    pub fn set_monitors_may_return(&mut self, may: bool) {
        self.monitors_may_return = may;
        if may {
            self.remember_outputs_while_away();
        }
    }

    fn remember_outputs_while_away(&mut self) {
        if self.locked_outputs.is_some() {
            return;
        }
        let name = |id: Option<OutputId>| {
            id.and_then(|id| self.outputs.get(&id))
                .map(|output| OutputName::of(&output.borrow()))
        };
        self.locked_outputs = Some(LockedOutputs {
            names: self
                .outputs
                .values()
                .map(|output| OutputName::of(&output.borrow()))
                .collect(),
            current: name(self.current_output),
            last_focused: name(self.last_focused_output),
        });
    }

    /// Record that the session was unlocked. Focus is sent again in the next
    /// manage sequence, which the compositor starts right after the event.
    pub fn handle_session_unlocked(&mut self) {
        self.session_locked = false;
        self.pending_unlock_focus = true;
    }

    /// Outputs that went away and came back while the session was locked
    /// are the current one again if they were before. A primary output that
    /// was there all along doesn't take focus from where it was.
    fn restore_outputs_after_unlock(&mut self, locked: LockedOutputs) {
        if let Some(id) = locked.current.and_then(|name| self.output_named(&name)) {
            self.current_output = Some(id);
        }
        if let Some(id) = locked
            .last_focused
            .and_then(|name| self.output_named(&name))
        {
            self.last_focused_output = Some(id);
        }
        let primary_was_there = self.pending_primary_output.is_some_and(|primary| {
            locked
                .names
                .iter()
                .any(|name| self.output_named(name) == Some(primary))
        });
        if primary_was_there {
            self.pending_primary_output = None;
        }
    }

    /// Whether the monitor `name` names is back: shown by an output added
    /// since it went away, the first of which got `gone_before` as its ID.
    /// An identical monitor that was there all along isn't it.
    fn output_returned(&self, name: &OutputName, gone_before: OutputId) -> bool {
        self.output_named(name).is_some_and(|id| id >= gone_before)
    }

    /// The output showing the monitor `name` names, preferably on the same
    /// connector. Identical monitors are told apart by connector only.
    fn output_named(&self, name: &OutputName) -> Option<OutputId> {
        let same_connector =
            |output: &Output| name.connector.is_some() && output.name == name.connector;
        let candidates: Vec<(OutputId, bool)> = self
            .outputs
            .iter()
            .filter_map(|(&id, output)| {
                let output = output.borrow();
                let same = match (&name.monitor, &output.monitor) {
                    (Some(monitor), Some(theirs)) => monitor == theirs,
                    _ => same_connector(&output),
                };
                same.then(|| (id, same_connector(&output)))
            })
            .collect();
        let only = match candidates.as_slice() {
            [only] => Some(only),
            _ => None,
        };
        candidates
            .iter()
            .find(|(_, same_connector)| *same_connector)
            .or(only)
            .map(|&(id, _)| id)
    }

    /// River clears every seat's keyboard focus when the session is unlocked
    /// and leaves it to the window manager to pick a new target. Send focus to
    /// the window that had it before the lock, or to the next visible window
    /// if that one went away or was minimized in the meantime.
    fn restore_focus_after_unlock(&mut self) {
        // Unlocking switches the seat back to the default binding mode, so a
        // desktop icon selection from before the lock can't be driven anymore.
        if self.icon_focus_output.is_some() {
            if let Some(seat_id) = self.current_seat {
                self.exit_icon_focus(seat_id);
            }
        }

        let previous = self.focused_window.filter(|id| {
            self.windows
                .get(id)
                .is_some_and(|window| !window.borrow().hidden)
        });

        match previous {
            Some(window_id) => self.focus(window_id),
            None => {
                self.focused_window = None;
                self.restore_focus_from_stack();
            }
        }
    }

    fn restore_focus_from_stack(&mut self) {
        if self.focused_window.is_some() {
            return;
        }

        let preferred_output = self.current_output.or(self.last_focused_output);
        let mut candidate = None;

        if let Some(output_id) = preferred_output {
            for &window_id in &self.focus_stack {
                let Some(window) = self.windows.get(&window_id) else {
                    continue;
                };
                let w = window.borrow();
                if w.hidden {
                    continue;
                }
                let matches_output = w
                    .output
                    .as_ref()
                    .and_then(|output| output.upgrade())
                    .map(|output| output.borrow().id)
                    == Some(output_id);
                if matches_output {
                    candidate = Some(window_id);
                    break;
                }
            }
        }

        if candidate.is_none() {
            for &window_id in &self.focus_stack {
                let Some(window) = self.windows.get(&window_id) else {
                    continue;
                };
                if !window.borrow().hidden {
                    candidate = Some(window_id);
                    break;
                }
            }
        }

        if let Some(window_id) = candidate {
            self.focus(window_id);
        } else {
            self.clear_keyboard_focus();
        }
    }

    fn output_for_window_id(&self, window_id: WindowId) -> Option<OutputId> {
        let window = self.windows.get(&window_id)?;
        let w = window.borrow();
        if w.position_undefined || w.width <= 0 || w.height <= 0 {
            return w
                .output
                .as_ref()
                .and_then(|output| output.upgrade())
                .map(|output| output.borrow().id);
        }
        self.output_for_window_rect(&w)
    }

    // Debug helpers removed.

    /// Start pointer move operation
    fn start_pointer_move(&mut self, seat_id: SeatId) {
        // First, focus the window under the pointer; bail out if there is none
        // (e.g. clicking on the desktop) so we don't move an unrelated window.
        if let Some(seat) = self.seats.get(&seat_id) {
            let window_below = seat.borrow().window_below_pointer.clone();
            let Some(window) = window_below.and_then(|w| w.upgrade()) else {
                return;
            };
            let wid = window.borrow().id;
            self.focus(wid);
        }

        // Now move the focused window, unless it fills an output.
        if let Some(window_id) = self.focused_window {
            if let Some(window) = self.windows.get(&window_id) {
                if window.borrow().is_output_fullscreen() {
                    return;
                }
                if let Some(seat) = self.seats.get(&seat_id) {
                    let mut w = window.borrow_mut();
                    w.floating = true; // Make floating if not already
                    w.start_move(Rc::downgrade(seat), super::window::RestoreAnchor::Pointer);
                    seat.borrow().start_pointer_op();
                }
            }
        }
    }

    /// Super+right drag: resizes the window under the pointer by the corner
    /// of the quarter it is grabbed in.
    fn start_pointer_resize(&mut self, seat_id: SeatId) {
        // With no window under the pointer (e.g. on the desktop), there is
        // nothing to resize. Don't resize the focused window instead.
        let Some(seat) = self.seats.get(&seat_id).cloned() else {
            return;
        };
        let Some(window) = seat
            .borrow()
            .window_below_pointer
            .as_ref()
            .and_then(Weak::upgrade)
        else {
            return;
        };
        let window_id = window.borrow().id;
        self.focus(window_id);
        let edges = {
            let w = window.borrow();
            // A window that can't be resized still gets the focus.
            if !w.can_resize() {
                return;
            }
            resize_corner(&w, seat.borrow().pointer())
        };
        self.start_resize(&seat, &window, edges);
    }

    /// `button` went down on a window: on the edges of its frame it starts a
    /// resize, and on its titlebar a move.
    pub fn handle_window_interaction(&mut self, seat_id: SeatId, window_id: WindowId, button: u32) {
        let (Some(seat), Some(window)) = (
            self.seats.get(&seat_id).cloned(),
            self.windows.get(&window_id).cloned(),
        ) else {
            return;
        };
        let pointer = seat.borrow().pointer();
        let edges = self.resize_edges_at(&window.borrow(), pointer);
        if !edges.is_empty() {
            self.press_border(&seat, &window, edges, button);
        } else if self.grabs_titlebar(&window.borrow(), pointer) {
            press_titlebar(&seat, &window, button);
        }
    }

    /// The edges of `w`'s frame that a press at `(px, py)` resizes. None if
    /// `w` can't be resized now.
    fn resize_edges_at(&self, w: &Window, (px, py): (i32, i32)) -> Edges {
        if !w.can_resize() {
            return Edges::empty();
        }
        let border_width = self.config.ui.border_width;
        let titlebar_height = super::titlebar::titlebar_height(&self.config.ui);
        let swallow_top = w.swallow_top.max(0);
        Edges::from_bits_truncate(calculate_resize_edges_near_border(
            w.x - border_width,
            w.y - border_width - titlebar_height + swallow_top,
            w.width + border_width * 2,
            w.height + border_width * 2 + titlebar_height - swallow_top,
            border_width,
            px,
            py,
        ))
    }

    /// Whether a press at `(px, py)` grabs `w`'s titlebar to move it: it is
    /// on the titlebar, but not on one of its buttons.
    fn grabs_titlebar(&self, w: &Window, (px, py): (i32, i32)) -> bool {
        let Some(WindowDecoration::Ssd) = w.decoration else {
            return false;
        };
        let titlebar_height = super::titlebar::titlebar_height(&self.config.ui);
        let swallow_top = w.swallow_top.max(0);
        let on_button = super::titlebar::button_at(
            w.width,
            0,
            px - w.x,
            py - (w.y - titlebar_height + swallow_top),
            titlebar_height,
            w.has_minimize_button(),
            w.has_maximize_button(),
        )
        .is_some();
        point_in_titlebar(w.x, w.y + swallow_top, w.width, titlebar_height, px, py) && !on_button
    }

    /// `button` went down on the `edges` of a window's frame: a double-click
    /// grows the window to those edges of its output, anything else starts
    /// resizing it.
    fn press_border(
        &mut self,
        seat: &Rc<RefCell<Seat>>,
        window: &Rc<RefCell<Window>>,
        edges: Edges,
        button: u32,
    ) {
        let window_id = window.borrow().id;
        let now = std::time::Instant::now();
        let click = seat
            .borrow_mut()
            .edge_clicks
            .press((window_id, edges), button, now);
        match click {
            super::Click::Double => self.grow_to_output_edges(window_id, edges),
            super::Click::Single => self.start_resize(seat, window, edges),
        }
    }

    /// Starts resizing a window by the `edges` of its frame, following the
    /// pointer.
    fn start_resize(
        &mut self,
        seat: &Rc<RefCell<Seat>>,
        window: &Rc<RefCell<Window>>,
        edges: Edges,
    ) {
        {
            let mut w = window.borrow_mut();
            w.float_for_resize();
            w.start_resize(Rc::downgrade(seat), edges.bits());
        }
        seat.borrow().start_pointer_op();
        let seat_id = seat.borrow().id;
        self.update_cursor_for_seat(seat_id);
    }

    /// Restore a window being moved from maximized or snapped by `anchor`,
    /// now that the pointer has left `(press_x, press_y)`, where the move
    /// started. The move goes on from where the restored window is.
    pub(crate) fn restore_for_move(
        &self,
        w: &mut Window,
        anchor: super::window::RestoreAnchor,
        press_x: i32,
        press_y: i32,
    ) {
        let adjust_y = anchor == super::window::RestoreAnchor::Pointer;
        self.unmaximize_for_move(w, press_x, press_y, adjust_y);
        let (x, y) = (w.x, w.y);
        if let super::window::Operator::Move {
            start_x, start_y, ..
        } = &mut w.operator
        {
            (*start_x, *start_y) = (x, y);
        }
    }

    /// Applies edge resistance to the move or resize `w` is in.
    ///
    /// `(dx, dy)` is how far the pointer has moved since the operation
    /// began. Returns how far the window should move. Window edges stop at
    /// the edges of outputs and of the area left free by bars.
    /// See [`super::edge_resistance`].
    pub(crate) fn resist_op_delta(&self, w: &Window, dx: i32, dy: i32) -> (i32, i32) {
        let Some((was, to)) = w.operation_frames(&self.config.ui, (dx, dy)) else {
            return (dx, dy);
        };
        let areas = self
            .outputs
            .values()
            .map(|output| output.borrow())
            .filter(|output| output.width > 0 && output.height > 0)
            .flat_map(|output| output.edge_areas());
        let (back_x, back_y) =
            super::edge_resistance::resist(was, to, areas, self.config.edge_resistance);
        (dx + back_x, dy + back_y)
    }

    /// Minimize a window. If it had focus, the most recently focused window
    /// still shown on the output gets it.
    pub(crate) fn hide_window(&mut self, window_id: WindowId) {
        self.minimize_window(window_id, false);
    }

    /// Minimize a window. With `select_icon`, for key bindings, a window that
    /// had focus hands it to its desktop icon until the main modifier is
    /// released, so Super+Up brings it right back; the next window gets the
    /// focus only then.
    fn minimize_window(&mut self, window_id: WindowId, select_icon: bool) {
        let was_focused = self.focused_window == Some(window_id);
        if let Some(window) = self.windows.get(&window_id) {
            let mut w = window.borrow_mut();
            w.minimize_seq = self.next_minimize_seq;
            self.next_minimize_seq += 1;
            if !w.hidden {
                self.animate_iconify(&w);
            }
            w.hide();
        }
        self.sink_below_shown_windows(window_id);
        self.mark_all_desktops_dirty();
        if !was_focused {
            return;
        }

        if select_icon && self.select_icon_of_hidden_window(window_id) {
            self.icon_focus_until_release = true;
            return;
        }

        let output = self
            .current_output
            .and_then(|id| self.outputs.get(&id).cloned())
            .or_else(|| {
                self.windows
                    .get(&window_id)
                    .and_then(|w| w.borrow().output.as_ref().and_then(|o| o.upgrade()))
            });
        self.focus_next_visible_on(output);
    }

    /// Move a window just minimized below every shown window in the stack,
    /// but above the windows minimized before it, so switching windows
    /// reaches it only after all those still on screen.
    fn sink_below_shown_windows(&mut self, window_id: WindowId) {
        if !self.windows.contains_key(&window_id) {
            return;
        }
        self.focus_stack.retain(|&id| id != window_id);
        let shown = |id: &WindowId| self.windows.get(id).is_some_and(|w| !w.borrow().hidden);
        let at = self.focus_stack.iter().rposition(shown).map_or(0, |i| i + 1);
        self.focus_stack.insert(at, window_id);
    }

    /// Minimize every shown window of `window_id`'s application on all
    /// outputs, `window_id` last, so its icon is the one selected. A window
    /// without an app ID is minimized alone.
    fn minimize_app(&mut self, window_id: WindowId) {
        if let Some(app_id) = self.app_id_of(window_id) {
            let others = self.shown_windows_least_recent_first(|id, w| {
                id != window_id && w.app_id.as_deref() == Some(app_id.as_str())
            });
            for id in others {
                self.minimize_window(id, false);
            }
        }
        self.minimize_window(window_id, true);
    }

    /// Minimize every shown window on all outputs that isn't of
    /// `window_id`'s application, which keeps the focus. Only `window_id`
    /// itself stays when it has no app ID.
    fn minimize_other_apps(&mut self, window_id: WindowId) {
        let app_id = self.app_id_of(window_id);
        let others = self.shown_windows_least_recent_first(|id, w| {
            id != window_id && (app_id.is_none() || w.app_id != app_id)
        });
        for id in others {
            self.minimize_window(id, false);
        }
    }

    fn app_id_of(&self, window_id: WindowId) -> Option<String> {
        self.windows
            .get(&window_id)
            .and_then(|w| w.borrow().app_id.clone())
            .filter(|app_id| !app_id.is_empty())
    }

    /// The shown windows `filter` accepts, least recently focused first, so
    /// minimizing them in this order lines their icons up the way minimizing
    /// them one by one would.
    fn shown_windows_least_recent_first(
        &self,
        filter: impl Fn(WindowId, &Window) -> bool,
    ) -> Vec<WindowId> {
        let mut windows: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|&(&id, w)| {
                let w = w.borrow();
                !w.hidden && filter(id, &w)
            })
            .map(|(&id, _)| id)
            .collect();
        windows.sort_by_key(|id| {
            let recency = self.focus_stack.iter().position(|f| f == id);
            (std::cmp::Reverse(recency.unwrap_or(usize::MAX)), *id)
        });
        windows
    }

    /// End an icon selection made by minimizing with a key binding, now that
    /// the main modifier is released, and focus the most recently focused
    /// window shown on the icon's output.
    fn end_icon_focus_on_release(&mut self, seat_id: SeatId) {
        if !std::mem::take(&mut self.icon_focus_until_release) {
            return;
        }
        let Some(output_id) = self.icon_focus_output else {
            return;
        };
        self.exit_icon_focus(seat_id);
        let output = self.outputs.get(&output_id).cloned();
        self.focus_next_visible_on(output);
    }

    /// Focus the most recently focused window shown on `output`, or nothing.
    fn focus_next_visible_on(&mut self, output: Option<Rc<RefCell<Output>>>) {
        let visible: Vec<WindowId> = match &output {
            Some(output) => {
                let output_ref = output.borrow();
                self.windows
                    .iter()
                    .filter(|(_, w)| w.borrow().is_visible_on(&output_ref))
                    .map(|(&id, _)| id)
                    .collect()
            }
            None => Vec::new(),
        };

        if visible.is_empty() {
            self.focused_window = None;
            if let Some(seat_id) = self.current_seat {
                if let Some(seat) = self.seats.get(&seat_id) {
                    seat.borrow().clear_focus();
                }
            }
            return;
        }

        if let Some(next_id) = self
            .focus_stack
            .iter()
            .copied()
            .find(|id| visible.contains(id))
        {
            self.focus(next_id);
        } else {
            self.focus(visible[0]);
        }
    }

    /// Minimize every visible window on all outputs, or, when none is
    /// visible, bring back the windows the previous call minimized.
    pub(crate) fn toggle_show_desktop(&mut self) {
        if self.window_menu_mode.is_some() {
            self.close_window_menu();
        }

        // Most recently focused first, then windows that never had focus.
        let mut visible: Vec<WindowId> = self
            .focus_stack
            .iter()
            .copied()
            .filter(|id| self.windows.get(id).is_some_and(|w| !w.borrow().hidden))
            .collect();
        let mut unfocused: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(id, w)| !w.borrow().hidden && !visible.contains(id))
            .map(|(&id, _)| id)
            .collect();
        unfocused.sort_unstable();
        visible.extend(unfocused);

        if visible.is_empty() {
            self.restore_shown_desktop();
            return;
        }

        // Number the least recently focused window first, so the icons line
        // up the way minimizing the windows one by one would.
        let mut windows = Vec::with_capacity(visible.len());
        for &window_id in visible.iter().rev() {
            if let Some(window) = self.windows.get(&window_id) {
                let mut w = window.borrow_mut();
                w.minimize_seq = self.next_minimize_seq;
                self.next_minimize_seq += 1;
                self.animate_iconify(&w);
                w.hide();
                windows.push((window_id, w.minimize_seq));
            }
        }
        self.show_desktop = Some(ShowDesktop {
            windows,
            focused: self.focused_window,
        });
        self.mark_all_desktops_dirty();
        self.clear_keyboard_focus();
    }

    /// Bring back the windows Super+D minimized, in their old stacking order,
    /// and focus the one that had focus. Windows restored and minimized again
    /// in the meantime have a new minimize sequence number and stay minimized.
    fn restore_shown_desktop(&mut self) {
        let Some(saved) = self.show_desktop.take() else {
            return;
        };
        let restored: Vec<WindowId> = saved
            .windows
            .iter()
            .filter(|&&(id, seq)| {
                self.windows.get(&id).is_some_and(|w| {
                    let w = w.borrow();
                    w.hidden && w.minimize_seq == seq
                })
            })
            .map(|&(id, _)| id)
            .collect();
        // Hidden windows keep their place in the stacking order, so showing
        // them is enough to put them back where they were.
        for window_id in &restored {
            if let Some(window) = self.windows.get(window_id) {
                let mut w = window.borrow_mut();
                self.animate_iconify(&w);
                w.show();
            }
        }
        if restored.is_empty() {
            return;
        }
        self.mark_all_desktops_dirty();
        let focus = saved
            .focused
            .filter(|id| restored.contains(id))
            .or_else(|| restored.last().copied());
        if let Some(window_id) = focus {
            self.focus(window_id);
        }
    }

    pub(crate) fn maximize_window(&mut self, window_id: WindowId) {
        self.update_window_output_from_position(window_id);

        let output_id = self
            .windows
            .get(&window_id)
            .and_then(|window| {
                let w = window.borrow();
                self.output_for_window_rect(&w)
            })
            .or(self.current_output);

        let output = output_id.and_then(|oid| self.outputs.get(&oid).cloned());

        let Some(output) = output else {
            return;
        };

        let area = output.borrow().usable_area();
        let (content_x, content_y, content_w, content_h) =
            self.snapped_geometry(window_id, super::window::SnapState::Maximized, area);
        if let Some(window) = self.windows.get(&window_id) {
            let mut w = window.borrow_mut();
            if !w.maximized && w.pre_snap.is_none() {
                w.pre_snap = Some(super::window::SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                });
            }
            w.snap_state = Some(super::window::SnapState::Maximized);
            w.floating = true;
            self.animate_window_to(&w, content_x, content_y, content_w, content_h);
            w.set_position(content_x, content_y);
            w.propose_dimensions(content_w, content_h);
            w.maximized = true;
            w.inform_maximized();
        }
    }

    /// Grows a window to the `edges` of its output.
    ///
    /// Each edge of the window's frame in `edges` moves to the same edge of
    /// the output. The other edges stay where they are. Bars keep their
    /// space: the window stops at the edges of the area they leave free.
    fn grow_to_output_edges(&mut self, window_id: WindowId, edges: Edges) {
        self.update_window_output_from_position(window_id);
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        let mut w = window.borrow_mut();
        let Some(area) = self
            .output_for_window_rect(&w)
            .and_then(|output_id| self.outputs.get(&output_id))
            .map(|output| Rect::from(output.borrow().usable_area()))
        else {
            return;
        };
        // The decorations take up the edges of the area.
        let content_area = area.shrink_by(self.frame_insets(&w));
        let grown = Rect::from((w.x, w.y, w.width, w.height)).grow_to(&content_area, edges);
        // A size of 0 would let the window pick its own.
        let (x, y) = (grown.x, grown.y);
        let (width, height) = (grown.width.max(1), grown.height.max(1));
        w.float_for_resize();
        self.animate_window_to(&w, x, y, width, height);
        w.set_position(x, y);
        w.propose_dimensions(width, height);
    }

    fn unmaximize_for_move(&self, w: &mut Window, pointer_x: i32, pointer_y: i32, adjust_y: bool) {
        let was_maximized = w.maximized;
        let was_snapped = w.snap_state.is_some();
        if !was_maximized && !was_snapped {
            return;
        }

        let saved = w.pre_snap.take();
        let never_sized = saved
            .as_ref()
            .is_some_and(|s| s.width <= 0 || s.height <= 0);
        w.maximized = false;
        w.snap_state = None;

        if let Some(saved) = saved.filter(|_| !never_sized) {
            let swallow_top = w.swallow_top.max(0);
            let cur_w = w.width.max(1);
            let cur_h = w.height.max(1);
            let rel_x = (pointer_x - w.x) as f32 / cur_w as f32;
            let rel_y = (pointer_y - (w.y - swallow_top)) as f32 / cur_h as f32;
            w.propose_dimensions(saved.width, saved.height);
            let new_x = pointer_x - (rel_x * saved.width as f32).round() as i32;
            let new_y = if adjust_y {
                pointer_y - (rel_y * saved.height as f32).round() as i32
            } else {
                w.y
            };
            w.set_position(new_x, new_y);
        } else if never_sized {
            // Snapped before it had a size of its own: it picks one.
            w.propose_preferred_dimensions();
        }

        if was_maximized {
            w.inform_unmaximized();
        }
    }

    pub(crate) fn unmaximize_window(&mut self, window_id: WindowId) {
        if let Some(window) = self.windows.get(&window_id) {
            let mut w = window.borrow_mut();
            w.maximized = false;
            match w.pre_snap.take() {
                Some(saved) if saved.width > 0 && saved.height > 0 => {
                    self.animate_window_to(&w, saved.x, saved.y, saved.width, saved.height);
                    w.set_position(saved.x, saved.y);
                    w.propose_dimensions(saved.width, saved.height);
                }
                // Asked to start maximized, it never had a size of its own:
                // it picks one where it is, rather than being shrunk to its
                // minimum size.
                Some(_) => w.propose_preferred_dimensions(),
                None => {}
            }
            w.snap_state = None;
            w.inform_unmaximized();
        }
    }

    /// Let `w` glide and stretch to `x`, `y` and `width` x `height` if
    /// animations are on and that changes anything. Call it right before
    /// placing and sizing the window.
    fn animate_window_to(&self, w: &Window, x: i32, y: i32, width: i32, height: i32) {
        let Some(duration) = self.config.ui.animation_duration() else {
            return;
        };
        if (w.x, w.y, w.width, w.height) != (x, y, width, height) {
            w.animate_geometry(duration);
        }
    }

    /// Let `w` shrink into its desktop icon or grow out of it if animations
    /// are on. Call it right before hiding or showing the window.
    fn animate_iconify(&self, w: &Window) {
        if w.iconlet {
            return;
        }
        if let Some(duration) = self.config.ui.animation_duration() {
            w.animate_iconify(duration);
        }
    }

    /// Content geometry (x, y, width, height) of a window snapped to `snap`
    /// within the usable `area`, leaving room for server-side decorations.
    fn snapped_geometry(
        &self,
        window_id: WindowId,
        snap: super::window::SnapState,
        area: (i32, i32, i32, i32),
    ) -> (i32, i32, i32, i32) {
        use super::window::SnapState;

        let (ox, oy, ow, oh) = area;
        let ((left, top, right, bottom), (min_width, min_height)) = self
            .windows
            .get(&window_id)
            .map(|w| {
                let w = w.borrow();
                (self.frame_insets(&w), (w.min_width, w.min_height))
            })
            .unwrap_or_default();

        let left_width = ow / 2;
        let (side_x, side_width) = match snap {
            SnapState::Maximized => (ox, ow),
            SnapState::Left => (ox, left_width),
            SnapState::Right => (ox + left_width, ow - left_width),
        };

        // A window can't be made smaller than its minimum size. One snapped
        // to the right still ends at the right edge then, unless that would
        // push its left edge off the area.
        let width = (side_width - left - right).max(1).max(min_width);
        let height = (oh - top - bottom).max(1).max(min_height);
        let x = match snap {
            SnapState::Right => (ox + ow - right - width).max(ox + left),
            _ => side_x + left,
        };

        (x, oy + top, width, height)
    }

    /// How far server-side decorations extend past a window's content on each
    /// side: (left, top, right, bottom). Zero for client-side decorations.
    fn frame_insets(&self, window: &Window) -> (i32, i32, i32, i32) {
        if window.decoration != Some(WindowDecoration::Ssd) {
            return (0, 0, 0, 0);
        }
        let border = self.config.ui.border_width;
        let titlebar = super::titlebar::titlebar_height(&self.config.ui);
        (
            border,
            border + titlebar - window.swallow_top.max(0),
            border,
            border,
        )
    }

    fn smart_snap_half(&mut self, window_id: WindowId, side: crate::binding::action::SnapSide) {
        use super::window::{FullscreenState, SnapState};

        if self
            .windows
            .get(&window_id)
            .is_some_and(|w| w.borrow().is_pinned_maximized())
        {
            return;
        }

        self.update_window_output_from_position(window_id);

        let output_id = self
            .windows
            .get(&window_id)
            .and_then(|window| {
                let w = window.borrow();
                self.output_for_window_rect(&w)
            })
            .or(self.current_output);

        let output = output_id.and_then(|oid| self.outputs.get(&oid).cloned());

        let Some(output) = output else {
            return;
        };

        let target_snap = match side {
            crate::binding::action::SnapSide::Left => SnapState::Left,
            crate::binding::action::SnapSide::Right => SnapState::Right,
        };
        let area = output.borrow().usable_area();
        let (content_x, content_y, content_w, content_h) =
            self.snapped_geometry(window_id, target_snap, area);
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };

        let mut w = window.borrow_mut();

        if w.snap_state == Some(target_snap) {
            return;
        }

        // Snapping to the other side restores the window, see below.
        let target = if w.snap_state == Some(target_snap.opposite()) {
            w.pre_snap.map(|s| (s.x, s.y, s.width, s.height))
        } else {
            Some((content_x, content_y, content_w, content_h))
        };
        if let Some((x, y, width, height)) = target {
            self.animate_window_to(&w, x, y, width, height);
        }

        if w.snap_state == Some(target_snap.opposite()) {
            if let Some(saved) = w.pre_snap.take() {
                w.set_position(saved.x, saved.y);
                w.propose_dimensions(saved.width, saved.height);
            }
            w.snap_state = None;
            return;
        }

        if w.snap_state == Some(SnapState::Maximized) {
            if let Some(saved) = w.pre_snap {
                w.set_position(saved.x, saved.y);
                w.propose_dimensions(saved.width, saved.height);
            }
            w.maximized = false;
            w.inform_unmaximized();
            w.snap_state = None;
        }

        if w.pre_snap.is_none() {
            let saved = if !matches!(w.fullscreen, FullscreenState::None) {
                w.pre_fullscreen
            } else {
                None
            }
            .unwrap_or(super::window::SavedGeometry {
                x: w.x,
                y: w.y,
                width: w.width,
                height: w.height,
            });
            w.pre_snap = Some(saved);
        }

        if !matches!(w.fullscreen, FullscreenState::None) {
            w.exit_fullscreen();
            w.pending_unfullscreen_restore = false;
            if let Some(ref rwm) = self.rwm {
                rwm.manage_dirty();
            }
        }

        w.clear_maximized_without_restore();
        w.floating = true;
        w.set_position(content_x, content_y);
        w.propose_dimensions(content_w, content_h);
        w.snap_state = Some(target_snap);
    }

    /// Toggle fullscreen for focused window
    fn toggle_fullscreen(&mut self, _in_window: bool) {
        let window_id = match self.focused_window {
            Some(id) => id,
            None => return,
        };

        if let Some(window) = self.windows.get(&window_id) {
            let mut w = window.borrow_mut();
            match &w.fullscreen {
                super::window::FullscreenState::None => {
                    // Enter fullscreen
                    if w.pre_fullscreen.is_none() {
                        w.pre_fullscreen = Some(super::window::SavedGeometry {
                            x: w.x,
                            y: w.y,
                            width: w.width,
                            height: w.height,
                        });
                    }
                    w.pending_unfullscreen_restore = false;
                    if let Some(output_id) = self.current_output {
                        if let Some(output) = self.outputs.get(&output_id) {
                            let output_ref = output.borrow();
                            if let Some(ref rwm_output) = output_ref.rwm_output {
                                w.fullscreen_on(rwm_output);
                                w.fullscreen =
                                    super::window::FullscreenState::Output(Rc::downgrade(output));
                            }
                        }
                    }
                }
                _ => {
                    // Exit fullscreen
                    w.exit_fullscreen();
                    w.pending_unfullscreen_restore = true;
                    if let Some(ref rwm) = self.rwm {
                        rwm.manage_dirty();
                    }
                }
            }
        }

        if let Some(output_id) = self.current_output {
            self.arrange_output(output_id);
        }
    }

    /// Remember that the user picked `target` for sharing.
    pub fn record_share_choice(&mut self, target: super::share_picker::ShareTarget) {
        self.share_last_choice = Some(super::share_picker::LastChoice {
            target,
            at: std::time::Instant::now(),
        });
    }

    /// The candidate to answer a new request with without asking: the one the
    /// user picked moments ago, if it's offered again. See
    /// [`super::share_picker::REPEAT_CHOICE_WINDOW`]. Each pick is repeated at
    /// most once.
    pub fn repeat_share_choice(
        &mut self,
        candidates: &[super::share_picker::ShareCandidate],
    ) -> Option<super::share_picker::ShareCandidate> {
        let last = self.share_last_choice.take()?;
        if last.at.elapsed() > super::share_picker::REPEAT_CHOICE_WINDOW {
            return None;
        }
        candidates.iter().find(|c| c.target == last.target).cloned()
    }

    /// Don't repeat a choice of `target`, which went away.
    fn forget_share_choice(&mut self, target: super::share_picker::ShareTarget) {
        if self.share_last_choice.is_some_and(|c| c.target == target) {
            self.share_last_choice = None;
        }
    }

    /// Handle manage_start event - process pending window events and arrange windows
    pub fn handle_manage_start(&mut self) {
        // Re-apply window rules deferred from a config reload (SIGHUP). This is
        // the earliest point in a manage sequence, so the window-management
        // requests these issue (set_capabilities, swallow_top, ...) are valid.
        if self.pending_reapply_rules {
            self.pending_reapply_rules = false;
            let windows: Vec<_> = self.windows.values().cloned().collect();
            for window in &windows {
                let mut w = window.borrow_mut();
                self.apply_rules_to_window(&mut w);
            }
        }

        // Apply deferred fullscreen restores from the previous manage sequence.
        let restore_ids: Vec<WindowId> = self
            .windows
            .iter()
            .filter_map(|(&id, w)| {
                let w = w.borrow();
                if w.pending_unfullscreen_restore
                    && matches!(w.fullscreen, super::window::FullscreenState::None)
                    && w.pre_fullscreen.is_some()
                {
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        for window_id in restore_ids {
            if let Some(window) = self.windows.get(&window_id) {
                let mut w = window.borrow_mut();
                if let Some(saved) = w.pre_fullscreen {
                    w.set_position(saved.x, saved.y);
                    w.propose_dimensions(saved.width, saved.height);
                }
                w.pending_unfullscreen_restore = false;
            }
        }

        let shifts = std::mem::take(&mut self.pending_output_shifts);
        for (output_id, dx, dy) in shifts {
            self.apply_output_shift(output_id, dx, dy);
        }
        let resizes = std::mem::take(&mut self.pending_output_resizes);
        let mut area_changes = std::mem::take(&mut self.pending_usable_area_changes);
        for &(output_id, old_width, old_height) in &resizes {
            self.refit_output_windows(output_id, old_width, old_height);
        }
        // Refitting a resized output already snapped its windows again.
        area_changes.retain(|id| !resizes.iter().any(|&(resized, _, _)| resized == *id));
        area_changes.sort_unstable();
        area_changes.dedup();
        for output_id in area_changes {
            self.resnap_output_windows(output_id);
        }
        // Monitors go to sleep and wake up again behind the lock screen,
        // where nobody sees the windows anyway: those of outputs that went
        // away wait for the unlock, and go back if their output did. Many
        // monitors look unplugged while asleep, and take a while to come
        // back once woken: until then, their windows wait for them too.
        if !self.session_locked {
            let waiting = self.monitors_may_return;
            let orphans = std::mem::take(&mut self.pending_output_orphans);
            let mut moved = false;
            for orphan in orphans {
                if waiting && !self.output_returned(&orphan.output, orphan.gone_before) {
                    self.pending_output_orphans.push(orphan);
                    continue;
                }
                self.migrate_orphaned_window(orphan);
                moved = true;
            }
            if moved {
                self.mark_all_desktops_dirty(); // icons follow their window
            }
            for (window_id, output, gone_before) in
                std::mem::take(&mut self.pending_fullscreen_exits)
            {
                if waiting && !self.output_returned(&output, gone_before) {
                    self.pending_fullscreen_exits
                        .push((window_id, output, gone_before));
                    continue;
                }
                let returned = self.output_named(&output);
                if !returned.is_some_and(|id| self.fullscreen_again(window_id, id, None)) {
                    self.restore_from_stale_fullscreen(window_id);
                }
            }
            let settled = !waiting
                || (self.pending_output_orphans.is_empty()
                    && self.pending_fullscreen_exits.is_empty());
            if settled {
                if let Some(locked) = self.locked_outputs.take() {
                    self.restore_outputs_after_unlock(locked);
                }
                if std::mem::take(&mut self.pending_iconlet_move) {
                    self.move_iconlets_to_primary_output();
                }
            }
        }
        self.fit_oversized_new_windows();

        // Process seat actions
        let seat_ids: Vec<SeatId> = self.seats.keys().copied().collect();
        for seat_id in seat_ids {
            let actions = if let Some(seat) = self.seats.get(&seat_id) {
                seat.borrow_mut().drain_actions()
            } else {
                continue;
            };

            for action in actions {
                self.execute_action(action, seat_id);
            }
        }

        // Process window events
        let window_ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for window_id in window_ids {
            let events = if let Some(window) = self.windows.get(&window_id) {
                window.borrow_mut().handle_events()
            } else {
                continue;
            };

            let new_window = events
                .iter()
                .any(|event| matches!(event, super::window::WindowEvent::Init));
            for event in events {
                self.handle_window_event(window_id, event);
            }
            // A new window is focused once the requests it made before it
            // was mapped (fullscreen on some output, say) are applied, so
            // that focusing it accounts for where it really goes.
            if new_window {
                self.focus_new_window(window_id);
            }
        }

        if std::mem::take(&mut self.pending_unlock_focus) {
            self.restore_focus_after_unlock();
        }
        if !self.session_locked {
            if let Some(output_id) = self.pending_primary_output.take() {
                self.focus_output(output_id);
            }
        }

        // Keep window output association in sync with window positions.
        // Windows waiting for their output stay where they are.
        let window_ids: Vec<WindowId> = self
            .windows
            .keys()
            .copied()
            .filter(|&id| {
                !self
                    .pending_output_orphans
                    .iter()
                    .any(|orphan| orphan.window_id == id)
            })
            .collect();
        for window_id in window_ids {
            let output_id = {
                let Some(window) = self.windows.get(&window_id) else {
                    continue;
                };
                let w = window.borrow();
                if w.position_undefined || w.width <= 0 || w.height <= 0 {
                    continue;
                }
                self.output_for_window_rect(&w)
            };

            let Some(output_id) = output_id else {
                continue;
            };

            let current_output_id = self
                .windows
                .get(&window_id)
                .and_then(|window| {
                    window
                        .borrow()
                        .output
                        .as_ref()
                        .and_then(|output| output.upgrade())
                })
                .map(|output| output.borrow().id);

            if current_output_id == Some(output_id) {
                continue;
            }

            self.set_window_output(window_id, output_id);
        }

        // Arrange all outputs
        let output_ids: Vec<OutputId> = self.outputs.keys().copied().collect();
        for output_id in output_ids {
            self.arrange_output(output_id);
        }

        self.sync_layer_shell_default_output();
    }

    /// Handle a window event
    /// Focus a window that was just mapped; an iconlet starts out minimized
    /// instead, and one that asked to start minimized stays unfocused.
    fn focus_new_window(&mut self, window_id: WindowId) {
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        let (iconlet, hidden) = {
            let w = window.borrow();
            (w.iconlet, w.hidden)
        };
        if iconlet {
            self.hide_window(window_id);
        } else if !hidden {
            self.focus(window_id);
        }
    }

    fn handle_window_event(&mut self, window_id: WindowId, event: super::window::WindowEvent) {
        use super::window::WindowEvent;

        match event {
            WindowEvent::Init => {
                // Apply rules
                if let Some(window) = self.windows.get(&window_id) {
                    let mut w = window.borrow_mut();
                    self.apply_rules_to_window(&mut w);

                    // Rules applied before the window was handed over to
                    // the window manager could not send this yet.
                    if let Some(decoration) = w.decoration {
                        w.set_decoration(decoration);
                    }

                    // We must propose dimensions for the window to be displayed.
                    // Propose (0, 0), which tells River to let the window pick
                    // its own preferred size; River reports that size back via a
                    // dimensions event. This honors the size the application
                    // asked for instead of imposing one. Fixed-size windows
                    // (min == max) and dialogs naturally end up at their own
                    // requested size through the same path.
                    w.propose_preferred_dimensions();
                }

                // The window got the output new windows go to before it
                // could say it is an iconlet.
                if let Some(output_id) = self.iconlet_output(window_id) {
                    self.set_window_output(window_id, output_id);
                }

                // Ask the window to pick a size that fits where it will be
                // placed. Apps that ignore this hint get shrunk once they're
                // placed, see place_new_window.
                if let Some(window) = self.windows.get(&window_id) {
                    let bounds = {
                        let w = window.borrow();
                        self.placement_area(&w).map(|(_, _, area_w, area_h)| {
                            let (left, top, right, bottom) = self.frame_insets(&w);
                            (area_w - left - right, area_h - top - bottom)
                        })
                    };
                    if let Some((max_width, max_height)) = bounds {
                        window
                            .borrow()
                            .set_dimension_bounds(max_width.max(1), max_height.max(1));
                    }
                }
            }
            WindowEvent::Close => {
                if let Some(window) = self.windows.get(&window_id) {
                    window.borrow().close();
                }
            }
            WindowEvent::Fullscreen(output) => {
                // The xdg-shell `set_fullscreen` request allows the client to
                // pass a NULL output, meaning "let the compositor pick". River
                // forwards that as `Option<Weak<Output>> = None`, so we must
                // resolve a fallback target here instead of silently dropping
                // the request.
                let target = output
                    .and_then(|o| o.upgrade())
                    .or_else(|| {
                        self.windows
                            .get(&window_id)
                            .and_then(|w| w.borrow().output.as_ref().and_then(|o| o.upgrade()))
                    })
                    .or_else(|| {
                        self.current_output
                            .and_then(|id| self.outputs.get(&id).cloned())
                    })
                    .or_else(|| self.outputs.values().next().cloned());

                if let Some(window) = self.windows.get(&window_id) {
                    let mut w = window.borrow_mut();
                    if w.pre_fullscreen.is_none() {
                        // A client that requests fullscreen immediately on
                        // creation has w.width/height still at 0 (the windowed
                        // configure cycle never completed). Saving (0, 0) here
                        // would restore the window to nothing on unfullscreen,
                        // so fall back to half the target output's usable area
                        // and centre it within that area instead of pinning to
                        // the top-left corner.
                        let usable = target.as_ref().map(|out| out.borrow().usable_area());
                        let (saved_w, saved_h) = if w.width > 0 && w.height > 0 {
                            (w.width, w.height)
                        } else {
                            match usable {
                                Some((_, _, ow, oh)) if ow > 0 && oh > 0 => (ow / 2, oh / 2),
                                _ => (800, 600),
                            }
                        };
                        let (saved_x, saved_y) = if !w.position_undefined {
                            (w.x, w.y)
                        } else if let Some((ux, uy, ow, oh)) = usable {
                            (
                                ux + ((ow - saved_w) / 2).max(0),
                                uy + ((oh - saved_h) / 2).max(0),
                            )
                        } else {
                            (w.x, w.y)
                        };
                        w.pre_fullscreen = Some(super::window::SavedGeometry {
                            x: saved_x,
                            y: saved_y,
                            width: saved_w,
                            height: saved_h,
                        });
                    }
                    w.pending_unfullscreen_restore = false;
                    if let Some(output) = target {
                        if let Some(ref rwm_output) = output.borrow().rwm_output {
                            w.fullscreen_on(rwm_output);
                            w.fullscreen =
                                super::window::FullscreenState::Output(Rc::downgrade(&output));
                        }
                    }
                }
            }
            WindowEvent::Unfullscreen => {
                if let Some(window) = self.windows.get(&window_id) {
                    let mut w = window.borrow_mut();
                    w.exit_fullscreen();
                    w.pending_unfullscreen_restore = true;
                    if let Some(ref rwm) = self.rwm {
                        rwm.manage_dirty();
                    }
                }
            }
            WindowEvent::Maximize => {
                self.maximize_window(window_id);
            }
            WindowEvent::Unmaximize => {
                self.unmaximize_window(window_id);
            }
            WindowEvent::Minimize => {
                self.hide_window(window_id);
            }
            WindowEvent::Move(seat) => {
                if let Some(seat) = seat.upgrade() {
                    self.start_pointer_move(seat.borrow().id);
                }
            }
            WindowEvent::Resize(seat, edges) => {
                if let Some(window) = self.windows.get(&window_id) {
                    if let Some(seat) = seat.upgrade() {
                        let mut w = window.borrow_mut();
                        if !w.can_resize() {
                            return;
                        }
                        w.float_for_resize();
                        w.start_resize(Rc::downgrade(&seat), edges);
                        seat.borrow().start_pointer_op();
                    }
                }
            }
        }
    }

    /// Handle render_start event - position windows and set borders
    pub fn handle_render_start(&mut self) {
        self.apply_initial_positions();
        let unminimize_all = !self.startup_unminimize_done;
        if unminimize_all {
            for window in self.windows.values() {
                window.borrow_mut().show();
            }
            self.startup_unminimize_done = true;
        }

        // Process each window
        for window in self.windows.values() {
            let mut w = window.borrow_mut();

            // Check if window should be visible
            let mut visible = self
                .outputs
                .values()
                .any(|output| w.is_visible_on(&output.borrow()));
            if unminimize_all {
                visible = true;
            }

            let swallow_top = w.swallow_top;
            if swallow_top > 0 && w.width > 0 && w.height > 0 {
                let clip_w = w.width.max(1);
                let clip_h = (w.height - swallow_top).max(1);
                w.set_content_clip_box(0, swallow_top, clip_w, clip_h);
            } else {
                w.set_content_clip_box(0, 0, 0, 0);
            }

            if visible {
                w.show();

                // Disable compositor borders; custom decoration handles borders.
                let edges = Edges::all();
                w.set_borders(edges, 0, 0, 0, 0, 0);
            } else if !self.outputs.is_empty() {
                w.hide();
            }
            // With no output at all (the last monitor went, maybe just
            // while it wakes up) a window is visible on none, but hiding
            // it would minimize it for good: leave it as it is, so it comes
            // back on the first output that appears.
        }

        // Raise the focused window's root ancestor to the top. For a focused
        // dialog this lifts the whole parent chain so the chains-above-parents
        // pass below ends up stacking the focused child at the very top.
        if let Some(focused_id) = self.focused_window {
            let root_id = self.root_ancestor(focused_id);
            if let Some(root) = self.windows.get(&root_id) {
                let root = root.borrow();
                if !root.hidden {
                    root.place_top();
                }
            }
        }

        // Dialogs render directly above their parent (river-window-management-v1
        // recommends this for parented windows). Process by parent-chain depth
        // so nested dialogs end up stacked above their immediate parent without
        // disturbing the order established by deeper iterations.
        let mut chains: Vec<(WindowId, WindowId, usize)> = self
            .windows
            .iter()
            .filter_map(|(&id, w)| {
                w.borrow()
                    .parent
                    .map(|p| (id, p, self.parent_chain_depth(id)))
            })
            .collect();
        chains.sort_by_key(|&(_, _, depth)| depth);
        for (child_id, parent_id, _) in chains {
            let (Some(child), Some(parent)) =
                (self.windows.get(&child_id), self.windows.get(&parent_id))
            else {
                continue;
            };
            let c = child.borrow();
            if c.hidden {
                continue;
            }
            c.place_above(&parent.borrow());
        }
    }

    /// Number of ancestors a window has via its parent chain (0 if no parent).
    /// Cycles are not possible per the river protocol but we cap iteration
    /// defensively at the total window count.
    fn parent_chain_depth(&self, window_id: WindowId) -> usize {
        let mut depth = 0usize;
        let mut current = window_id;
        let limit = self.windows.len();
        while depth <= limit {
            let Some(window) = self.windows.get(&current) else {
                break;
            };
            let Some(parent) = window.borrow().parent else {
                break;
            };
            depth += 1;
            current = parent;
        }
        depth
    }

    /// Visible windows in stacking order, topmost first.
    ///
    /// Mirrors what `handle_render_start` asks River for: fullscreen windows
    /// cover everything, the most recently focused window's parent chain is
    /// raised, and dialogs sit directly above their parents.
    pub fn stacking_order(&self) -> Vec<WindowId> {
        let focus_index = |id: WindowId| {
            self.focus_stack
                .iter()
                .position(|&f| f == id)
                .unwrap_or(usize::MAX)
        };
        let mut ids: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| {
                let w = w.borrow();
                !w.hidden && w.width > 0 && w.height > 0
            })
            .map(|(&id, _)| id)
            .collect();
        ids.sort_by_key(|&id| {
            let fullscreen = self.windows.get(&id).is_some_and(|w| {
                !matches!(w.borrow().fullscreen, super::window::FullscreenState::None)
            });
            (
                !fullscreen,
                focus_index(self.root_ancestor(id)),
                std::cmp::Reverse(self.parent_chain_depth(id)),
                focus_index(id),
                id,
            )
        });
        ids
    }

    /// Match the portal's offer (see [`super::share_picker::resolve_candidates`])
    /// against the outputs and windows we manage.
    pub fn share_candidates(&self, lines: &[String]) -> Vec<super::share_picker::ShareCandidate> {
        // Outputs left to right, top to bottom.
        let mut outputs: Vec<(i32, i32, OutputId, String)> = self
            .outputs
            .iter()
            .filter_map(|(&id, o)| {
                let o = o.borrow();
                o.name.clone().map(|name| (o.x, o.y, id, name))
            })
            .collect();
        outputs.sort();
        let outputs: Vec<(OutputId, String)> = outputs
            .into_iter()
            .map(|(_, _, id, name)| (id, name))
            .collect();
        let windows: Vec<super::share_picker::WindowInfo> = self
            .stacking_order()
            .into_iter()
            .enumerate()
            .filter_map(|(stack_index, id)| {
                let w = self.windows.get(&id)?.borrow();
                Some(super::share_picker::WindowInfo {
                    id,
                    identifier: w.identifier.clone(),
                    title: w.title.clone(),
                    stack_index,
                })
            })
            .collect();
        super::share_picker::resolve_candidates(lines, &outputs, &windows)
    }

    /// The picker candidate at global point `(x, y)`: the topmost window there
    /// if it may be shared, else the output there if that may be.
    pub fn share_candidate_at(&self, x: i32, y: i32) -> Option<usize> {
        use super::share_picker::ShareTarget;
        let picker = self.share_picker.as_ref()?;
        let ui = &self.config.ui;
        for id in self.stacking_order() {
            let Some(window) = self.windows.get(&id) else {
                continue;
            };
            let (wx, wy, ww, wh) = window.borrow().frame_rect(ui);
            if x >= wx && x < wx + ww && y >= wy && y < wy + wh {
                if let Some(idx) = picker.index_of(ShareTarget::Window(id)) {
                    return Some(idx);
                }
                break;
            }
        }
        let output_id = self.output_at_point(x, y)?;
        picker.index_of(ShareTarget::Output(output_id))
    }

    /// The highlighted picker target's rectangle in global logical
    /// coordinates, and the text naming it.
    pub fn share_highlight(&self) -> Option<((i32, i32, i32, i32), String)> {
        use super::share_picker::ShareTarget;
        let picker = self.share_picker.as_ref()?;
        let candidate = picker.candidates.get(picker.hovered?)?;
        match candidate.target {
            ShareTarget::Window(id) => {
                let w = self.windows.get(&id)?.borrow();
                if w.hidden {
                    return None;
                }
                let name = w
                    .title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .or_else(|| w.app_id.clone())
                    .unwrap_or_else(|| "this window".to_string());
                let verb = capitalize(picker.request.verb());
                Some((
                    w.frame_rect(&self.config.ui),
                    format!("{verb} \u{201c}{name}\u{201d}"),
                ))
            }
            ShareTarget::Output(id) => {
                let o = self.outputs.get(&id)?.borrow();
                let name = o.name.clone().unwrap_or_else(|| "this screen".to_string());
                let verb = capitalize(picker.request.verb());
                Some((
                    (o.x, o.y, o.width, o.height),
                    format!("{verb} screen {name} ({}\u{d7}{})", o.width, o.height),
                ))
            }
        }
    }

    /// The topmost ancestor reachable via the parent chain, or the window
    /// itself if it has no (known) parent.
    fn root_ancestor(&self, window_id: WindowId) -> WindowId {
        let mut current = window_id;
        let limit = self.windows.len();
        for _ in 0..=limit {
            let parent = self
                .windows
                .get(&current)
                .and_then(|w| w.borrow().parent)
                .filter(|p| self.windows.contains_key(p));
            match parent {
                Some(p) => current = p,
                None => break,
            }
        }
        current
    }

    /// The area a new window is placed in: the usable area of the output it
    /// was assigned, its parent's, or the one new windows go to.
    fn placement_area(&self, window: &Window) -> Option<(i32, i32, i32, i32)> {
        let output = window
            .output
            .as_ref()
            .and_then(|o| o.upgrade())
            .or_else(|| {
                let parent = self.windows.get(&window.parent?)?.borrow();
                parent.output.as_ref().and_then(|o| o.upgrade())
            })
            .or_else(|| {
                let output_id = self
                    .preferred_output_for_window_id(window.id)
                    .or(self.current_output)?;
                self.outputs.get(&output_id).cloned()
            })?;
        let output = output.borrow();
        let output_rect = (output.x, output.y, output.width, output.height);
        intersect_rects(output.usable_area(), output_rect)
    }

    /// Give a new window its first position, near (`x`, `y`) but moved so its
    /// frame lies within its placement area. A window too large for the area
    /// is pinned to its top-left, keeping the titlebar reachable, and shrunk
    /// in the next manage sequence.
    fn place_new_window(&mut self, window_id: WindowId, x: i32, y: i32) {
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        let (x, y, oversized) = {
            let w = window.borrow();
            match self.placement_area(&w) {
                Some(area) => {
                    fit_new_window((x, y, w.width, w.height), self.frame_insets(&w), area)
                }
                None => (x, y, false),
            }
        };
        let mut w = window.borrow_mut();
        w.set_position(x, y);
        if oversized {
            w.pending_initial_fit = true;
            if let Some(ref rwm) = self.rwm {
                rwm.manage_dirty();
            }
        }
    }

    /// Shrink windows that were placed while larger than their area, as far
    /// as their minimum size allows.
    fn fit_oversized_new_windows(&mut self) {
        for window in self.windows.values() {
            if !window.borrow().pending_initial_fit {
                continue;
            }
            let (area, insets) = {
                let w = window.borrow();
                (self.placement_area(&w), self.frame_insets(&w))
            };
            let mut w = window.borrow_mut();
            w.pending_initial_fit = false;
            // Sized by other means since it was placed.
            let resized_since = w.maximized
                || w.snap_state.is_some()
                || !matches!(w.fullscreen, super::window::FullscreenState::None)
                || !matches!(w.operator, super::window::Operator::None);
            let Some((_, _, area_w, area_h)) = area.filter(|_| !resized_since) else {
                continue;
            };
            let (left, top, right, bottom) = insets;
            let width = w.width.min(area_w - left - right).max(w.min_width).max(1);
            let height = w.height.min(area_h - top - bottom).max(w.min_height).max(1);
            if (width, height) != (w.width, w.height) {
                w.propose_dimensions(width, height);
            }
        }
    }

    fn apply_initial_positions(&mut self) {
        // Dialogs (windows with a parent) get centred over their parent
        // rather than being cascaded along with regular toplevels.
        let dialog_positions: Vec<(WindowId, i32, i32)> = self
            .windows
            .iter()
            .filter_map(|(&id, window)| {
                let w = window.borrow();
                if !w.position_undefined || w.width <= 0 || w.height <= 0 {
                    return None;
                }
                let parent = self.windows.get(&w.parent?)?.borrow();
                if parent.position_undefined || parent.width <= 0 || parent.height <= 0 {
                    return None;
                }
                let cx = parent.x + (parent.width - w.width) / 2;
                let cy = parent.y + (parent.height - w.height) / 2;
                Some((id, cx, cy))
            })
            .collect();
        for (id, x, y) in dialog_positions {
            self.place_new_window(id, x, y);
        }

        let mut output_windows: HashMap<OutputId, Vec<WindowId>> = HashMap::new();

        for (&window_id, window) in &self.windows {
            let w = window.borrow();
            // Wait for the window's first size: placement needs it, and River
            // doesn't show the window before then anyway.
            if !w.position_undefined || w.width <= 0 || w.height <= 0 {
                continue;
            }

            let output_id = w
                .output
                .as_ref()
                .and_then(|output| output.upgrade())
                .map(|output| output.borrow().id)
                .or_else(|| self.preferred_output_for_window_id(window_id))
                .or(self.current_output);

            let output_id = match output_id {
                Some(output_id) => output_id,
                None => continue,
            };

            let output = match self.outputs.get(&output_id) {
                Some(output) => output.clone(),
                None => continue,
            };

            if !w.is_visible_on(&output.borrow()) {
                continue;
            }

            output_windows.entry(output_id).or_default().push(window_id);
        }

        for (output_id, mut window_ids) in output_windows {
            window_ids.sort_unstable();

            let output = match self.outputs.get(&output_id) {
                Some(output) => output.clone(),
                None => continue,
            };

            let (area_x, area_y, area_w, area_h) = output.borrow().usable_area();
            if area_w <= 0 || area_h <= 0 {
                continue;
            }

            let target_w = (area_w / 2).max(1);
            let target_h = (area_h / 2).max(1);
            let pad_x = 10 + self.config.ui.border_width;
            let pad_y = 10
                + self.config.ui.border_width
                + super::titlebar::titlebar_height(&self.config.ui);
            let start_x = area_x + pad_x;
            let start_y = area_y + pad_y;
            let mut end_x = area_x + area_w - target_w - pad_x;
            let mut end_y = area_y + area_h - target_h - pad_y;

            if end_x < start_x {
                end_x = start_x;
            }
            if end_y < start_y {
                end_y = start_y;
            }

            let denom = (window_ids.len().saturating_sub(1)) as i32;
            for (idx, window_id) in window_ids.iter().enumerate() {
                let x = if denom == 0 {
                    start_x
                } else {
                    start_x + (end_x - start_x) * idx as i32 / denom
                };
                let y = if denom == 0 {
                    start_y
                } else {
                    start_y + (end_y - start_y) * idx as i32 / denom
                };

                self.place_new_window(*window_id, x, y);
            }
        }
    }

    // Debug helpers removed.

    /// Finish manage sequence
    pub fn finish_manage(&self) {
        if let Some(ref rwm) = self.rwm {
            rwm.manage_finish();
            let needs_restore = self
                .windows
                .values()
                .any(|w| w.borrow().pending_unfullscreen_restore);
            if needs_restore {
                rwm.manage_dirty();
            }
        }
    }

    /// Finish render sequence
    pub fn finish_render(&self) {
        if let Some(ref rwm) = self.rwm {
            rwm.render_finish();
        }
    }

    /// The output Super+Tab and Super+` open their window list on: the
    /// focused window's, or the current one with no window focused.
    pub fn window_list_output(&self) -> Option<OutputId> {
        self.focused_window
            .and_then(|id| self.output_for_window_id(id))
            .or(self.current_output)
    }

    /// Whether a window belongs in a window list opened on `output_id`: it
    /// doesn't skip switchers and, unless the lists show every window, is
    /// on that output.
    fn in_window_list(&self, window_id: WindowId, w: &Window, output_id: OutputId) -> bool {
        !w.skips_switcher()
            && match self.config.window_list_scope {
                crate::config::WindowListScope::All => true,
                crate::config::WindowListScope::Output => {
                    self.output_for_window_id(window_id) == Some(output_id)
                }
            }
    }

    /// Build menu items for the window list opened on `output_id` (including
    /// hidden windows, but not those that skip switchers).
    pub fn collect_menu_items(&self, output_id: OutputId) -> Vec<MenuItem> {
        let focused = self.focused_window;

        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for window_id in &self.focus_stack {
            if let Some(window) = self.windows.get(window_id) {
                seen.insert(*window_id);
                let w = window.borrow();
                if self.in_window_list(*window_id, &w, output_id) {
                    items.push(menu_item_from_window(*window_id, focused, &w, true));
                }
            }
        }

        for (&window_id, window) in &self.windows {
            if seen.contains(&window_id) {
                continue;
            }
            let w = window.borrow();
            if self.in_window_list(window_id, &w, output_id) {
                items.push(menu_item_from_window(window_id, focused, &w, true));
            }
        }

        items
    }

    /// Build menu items for windows sharing the given app id in the window
    /// list opened on `output_id` (including hidden windows, but not those
    /// that skip switchers).
    pub fn collect_menu_items_for_app(&self, output_id: OutputId, app_id: &str) -> Vec<MenuItem> {
        let focused = self.focused_window;

        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for window_id in &self.focus_stack {
            if let Some(window) = self.windows.get(window_id) {
                let w = window.borrow();
                if w.app_id.as_deref() == Some(app_id)
                    && self.in_window_list(*window_id, &w, output_id)
                {
                    items.push(menu_item_from_window(*window_id, focused, &w, false));
                    seen.insert(*window_id);
                }
            }
        }

        for (&window_id, window) in &self.windows {
            if seen.contains(&window_id) {
                continue;
            }
            let w = window.borrow();
            if w.app_id.as_deref() == Some(app_id) && self.in_window_list(window_id, &w, output_id)
            {
                items.push(menu_item_from_window(window_id, focused, &w, false));
            }
        }

        items
    }

    /// Mark all desktop surfaces as needing re-render.
    pub fn mark_all_desktops_dirty(&self) {
        for output in self.outputs.values() {
            let mut out = output.borrow_mut();
            if let Some(desktop) = out.desktop_surface.as_mut() {
                desktop.dirty = true;
            }
            if let Some(background) = out.desktop_background.as_mut() {
                background.dirty = true;
            }
        }
    }

    /// Look up a cached desktop icon image, loading from disk on first access.
    fn get_icon(
        &mut self,
        source: IconSource,
        app_id: &str,
        size_px: i32,
    ) -> Option<Rc<tiny_skia::Pixmap>> {
        let key = (source, app_id.to_string(), size_px);
        self.icon_cache
            .entry(key)
            .or_insert_with(|| {
                match source {
                    IconSource::User => super::desktop::load_user_icon(app_id, size_px),
                    IconSource::DesktopEntry => {
                        super::desktop::load_desktop_entry_icon(app_id, size_px)
                    }
                }
                .map(Rc::new)
            })
            .clone()
    }

    /// The icon shown for a minimized window: the user's own icon for its
    /// app id, else the icon its client set, else its desktop entry's.
    fn window_icon(&mut self, window_id: WindowId, size_px: i32) -> Option<Rc<tiny_skia::Pixmap>> {
        let window = self.windows.get(&window_id)?.clone();
        let app_id = window.borrow().app_id.clone();
        if let Some(icon) = app_id
            .as_deref()
            .and_then(|id| self.get_icon(IconSource::User, id, size_px))
        {
            return Some(icon);
        }
        {
            let mut w = window.borrow_mut();
            if let Some(client_icon) = w.client_icon.clone() {
                let drawn = match &w.client_icon_pixmap {
                    Some((size, drawn)) if *size == size_px => drawn.clone(),
                    _ => {
                        let drawn = client_icon.render(size_px).map(Rc::new);
                        w.client_icon_pixmap = Some((size_px, drawn.clone()));
                        drawn
                    }
                };
                if drawn.is_some() {
                    return drawn;
                }
            }
        }
        app_id
            .as_deref()
            .and_then(|id| self.get_icon(IconSource::DesktopEntry, id, size_px))
    }

    /// Collect minimized windows for an output: iconlets first, then the
    /// others, each in minimize order, so iconlets keep their place when
    /// other windows are minimized and restored.
    pub fn collect_minimized_icons(
        &mut self,
        output_id: OutputId,
    ) -> Vec<super::desktop::DesktopIcon> {
        let output = match self.outputs.get(&output_id) {
            Some(o) => o,
            None => return Vec::new(),
        };
        let output_ref = output.borrow();

        let scale = output_ref.desktop_scale();
        let icon_size_px = scale.px(super::desktop::ICON_SIZE);

        // Collect window data into a temp vec to avoid holding borrow of self.windows
        // while calling self.get_icon.
        let now = std::time::Instant::now();
        #[allow(clippy::type_complexity)]
        let mut entries: Vec<((bool, u64), WindowId, String, Option<String>, bool, bool)> = self
            .windows
            .iter()
            .filter_map(|(&window_id, window)| {
                let w = window.borrow();
                if !w.hidden {
                    return None;
                }
                let matches = w
                    .output
                    .as_ref()
                    .and_then(|o| o.upgrade())
                    .map(|o| o.borrow().id == output_ref.id)
                    .unwrap_or(false);
                if !matches {
                    return None;
                }
                let title = w
                    .title
                    .as_ref()
                    .filter(|t| !t.is_empty())
                    .cloned()
                    .or_else(|| w.app_id.clone())
                    .unwrap_or_else(|| format!("Window {}", window_id));
                let app_id = w.app_id.clone();
                let order = (!w.iconlet, w.minimize_seq);
                Some((
                    order,
                    window_id,
                    title,
                    app_id,
                    w.icon_surface,
                    w.urgent_icon_lit(now),
                ))
            })
            .collect();
        drop(output_ref);

        entries.sort_by_key(|(order, ..)| *order);

        entries
            .into_iter()
            .map(|(_, window_id, title, app_id, client_drawn, lit)| {
                let icon = if client_drawn {
                    None
                } else {
                    self.window_icon(window_id, icon_size_px)
                };
                super::desktop::DesktopIcon {
                    window_id,
                    title,
                    app_id,
                    icon,
                    client_drawn,
                    lit,
                }
            })
            .collect()
    }

    /// Update menu hover based on surface-local pointer position.
    pub fn update_menu_hover(&mut self, x: i32, y: i32) -> bool {
        if let Some(menu) = self.window_menu.as_mut() {
            return menu.update_hover(x, y);
        }
        false
    }

    /// Activate the currently hovered menu item.
    pub fn activate_menu_hovered(&mut self) {
        let Some(menu) = self.window_menu.as_ref() else {
            return;
        };
        let Some(idx) = menu.hovered else {
            return;
        };
        let item = menu
            .items
            .get(idx)
            .map(|item| (item.window_id, item.action));
        self.clear_alt_tab_state();
        self.window_menu = None;
        self.window_menu_mode = None;
        self.window_menu_shield = None;

        match item {
            // An item of an icon's menu: its client hears of it.
            Some((window_id, Some(action))) => self.icon_menu_actions.push((window_id, action)),
            Some((window_id, None)) => self.activate_window(window_id),
            None => {}
        }
    }

    /// Restore a window if it is minimized, raise and focus it. An iconlet
    /// stays minimized: its client hears that it was activated.
    pub fn activate_window(&mut self, window_id: WindowId) {
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        if window.borrow().iconlet {
            self.iconlet_activations.push(window_id);
            return;
        }
        let was_hidden = {
            let mut w = window.borrow_mut();
            let was_hidden = w.hidden;
            if was_hidden {
                self.animate_iconify(&w);
            }
            w.show();
            w.place_top();
            was_hidden
        };
        if was_hidden {
            self.mark_all_desktops_dirty();
        }
        self.focus(window_id);
    }

    /// Whether the menu of `window_id`'s icon is open.
    pub fn icon_menu_open(&self, window_id: WindowId) -> bool {
        self.window_menu.as_ref().is_some_and(|menu| {
            menu.items
                .iter()
                .any(|item| item.window_id == window_id && item.action.is_some())
        })
    }

    /// Close the window menu if open.
    pub fn close_window_menu(&mut self) {
        if self.window_menu_mode == Some(WindowMenuMode::AltTab) {
            self.restore_alt_tab_state();
        } else {
            self.clear_alt_tab_state();
        }
        self.window_menu = None;
        self.window_menu_mode = None;
        self.window_menu_shield = None;
    }

    pub fn begin_alt_tab(&mut self) {
        if self.window_menu_alt_tab_stack.is_some() {
            return;
        }
        self.window_menu_alt_tab_stack = Some(self.focus_stack.clone());
        self.window_menu_alt_tab_focused = self.focused_window;
        self.window_menu_alt_tab_preview = None;
        self.window_menu_alt_tab_preview_was_hidden = false;
    }

    pub fn preview_alt_tab_window(&mut self, window_id: WindowId) {
        if self.window_menu_mode != Some(WindowMenuMode::AltTab) {
            return;
        }
        if self.window_menu_alt_tab_stack.is_none() {
            self.begin_alt_tab();
        }
        if self.window_menu_alt_tab_preview == Some(window_id) {
            return;
        }

        let mut visibility_changed = false;
        if let Some(prev_id) = self.window_menu_alt_tab_preview.take() {
            if self.window_menu_alt_tab_preview_was_hidden {
                if let Some(prev_window) = self.windows.get(&prev_id) {
                    prev_window.borrow_mut().hide();
                    visibility_changed = true;
                }
            }
        }
        self.window_menu_alt_tab_preview_was_hidden = false;

        if let Some(ref order) = self.window_menu_alt_tab_stack {
            self.restore_stack_order(order);
        }

        if let Some(window) = self.windows.get(&window_id) {
            let mut was_hidden = false;
            {
                let mut w = window.borrow_mut();
                if w.hidden {
                    was_hidden = true;
                    w.show();
                    visibility_changed = true;
                }
                w.place_top();
            }
            self.focus_preview_visual(window_id);
            self.window_menu_alt_tab_preview = Some(window_id);
            self.window_menu_alt_tab_preview_was_hidden = was_hidden;
        }
        if visibility_changed {
            self.mark_all_desktops_dirty();
        }
    }

    fn restore_alt_tab_state(&mut self) {
        let mut visibility_changed = false;
        if let Some(prev_id) = self.window_menu_alt_tab_preview.take() {
            if self.window_menu_alt_tab_preview_was_hidden {
                if let Some(prev_window) = self.windows.get(&prev_id) {
                    prev_window.borrow_mut().hide();
                    visibility_changed = true;
                }
            }
        }
        self.window_menu_alt_tab_preview_was_hidden = false;

        if let Some(ref order) = self.window_menu_alt_tab_stack {
            self.restore_stack_order(order);
        }

        match self.window_menu_alt_tab_focused {
            Some(window_id) if self.windows.contains_key(&window_id) => {
                self.focus_preview(window_id);
            }
            // Nothing had focus, e.g. while a desktop icon was selected:
            // the window last previewed doesn't keep it.
            None => self.focused_window = None,
            Some(_) => {}
        }

        self.clear_alt_tab_state();
        if visibility_changed {
            self.mark_all_desktops_dirty();
        }
    }

    fn restore_stack_order(&self, order: &[WindowId]) {
        for window_id in order.iter().rev() {
            if let Some(window) = self.windows.get(window_id) {
                window.borrow().place_top();
            }
        }
    }

    fn clear_alt_tab_state(&mut self) {
        self.window_menu_alt_tab_stack = None;
        self.window_menu_alt_tab_focused = None;
        self.window_menu_alt_tab_preview = None;
        self.window_menu_alt_tab_preview_was_hidden = false;
    }

    /// Enter desktop icon keyboard focus mode.
    ///
    /// Sets local selection state synchronously and queues the protocol-bound
    /// work (clear keyboard focus, switch seat mode) as actions so they run
    /// inside the next manage sequence. Callers must follow up with
    /// `manage_dirty` to trigger that sequence.
    pub fn enter_icon_focus(&mut self, output_id: OutputId, window_id: WindowId, seat_id: SeatId) {
        // Set the selected icon on the desktop surface
        if let Some(output) = self.outputs.get(&output_id) {
            if let Some(desktop) = output.borrow_mut().desktop_surface.as_mut() {
                desktop.selected_icon = Some(window_id);
                desktop.dirty = true;
            }
        }
        // Only one icon is selected: one on another output is no longer.
        if let Some(previous) = self.icon_focus_output.replace(output_id) {
            if previous != output_id {
                self.deselect_icon_on(previous);
            }
        }
        // A clicked icon stays selected until something else is.
        self.icon_focus_until_release = false;
        if let Some(seat) = self.seats.get(&seat_id) {
            let mut seat_ref = seat.borrow_mut();
            seat_ref.queue_action(Action::ClearFocus);
            seat_ref.queue_action(Action::SwitchMode {
                mode: crate::config::Mode::DesktopIcons,
            });
        }
    }

    /// Give the keyboard to the desktop icon of `window_id`, which was just
    /// minimized, right away. For use inside a manage sequence, where focus
    /// and the seat's mode may change. Returns false, leaving everything as
    /// it was, when the window's output has no desktop to show the icon on.
    fn select_icon_of_hidden_window(&mut self, window_id: WindowId) -> bool {
        let Some(output) = self
            .windows
            .get(&window_id)
            .and_then(|w| w.borrow().output.as_ref().and_then(|o| o.upgrade()))
        else {
            return false;
        };
        let output_id = {
            let mut out = output.borrow_mut();
            let output_id = out.id;
            let Some(desktop) = out.desktop_surface.as_mut() else {
                return false;
            };
            desktop.selected_icon = Some(window_id);
            desktop.dirty = true;
            output_id
        };
        if let Some(previous) = self.icon_focus_output.replace(output_id) {
            if previous != output_id {
                self.deselect_icon_on(previous);
            }
        }
        self.clear_keyboard_focus();
        if let Some(seat) = self.current_seat.and_then(|id| self.seats.get(&id)) {
            seat.borrow_mut()
                .switch_mode(crate::config::Mode::DesktopIcons);
        }
        true
    }

    /// The window whose desktop icon has the keyboard, if any.
    pub fn selected_icon_window(&self) -> Option<WindowId> {
        let output = self.outputs.get(&self.icon_focus_output?)?;
        let output = output.borrow();
        output.desktop_surface.as_ref()?.selected_icon
    }

    /// Exit desktop icon keyboard focus mode.
    pub fn exit_icon_focus(&mut self, seat_id: SeatId) {
        self.deselect_icon();
        if let Some(seat) = self.seats.get(&seat_id) {
            seat.borrow_mut().switch_mode(crate::config::Mode::Default);
        }
    }

    /// Clear the desktop icon selection, leaving the seat's mode alone.
    fn deselect_icon(&mut self) {
        self.icon_focus_until_release = false;
        if let Some(output_id) = self.icon_focus_output.take() {
            self.deselect_icon_on(output_id);
        }
    }

    fn deselect_icon_on(&self, output_id: OutputId) {
        if let Some(output) = self.outputs.get(&output_id) {
            if let Some(desktop) = output.borrow_mut().desktop_surface.as_mut() {
                desktop.selected_icon = None;
                desktop.dirty = true;
            }
        }
    }

    /// Navigate icon selection by (dx, dy) in the icon grid, negative dy
    /// being up.
    pub fn icon_navigate(&mut self, dx: i32, dy: i32) {
        let Some(output_id) = self.icon_focus_output else {
            return;
        };
        let Some(output) = self.outputs.get(&output_id) else {
            return;
        };
        let mut out = output.borrow_mut();
        let Some(desktop) = out.desktop_surface.as_mut() else {
            return;
        };
        let count = desktop.icon_count();
        if count == 0 {
            return;
        }
        let current = desktop.selected_icon_index().unwrap_or(0);
        let new_idx = icon_grid_step(current, count, desktop.icon_cols, dx, dy);

        if let Some(window_id) = desktop.icon_window_at_index(new_idx) {
            desktop.selected_icon = Some(window_id);
            desktop.dirty = true;
        }
    }

    /// Activate (restore) the selected desktop icon window.
    pub fn icon_activate(&mut self, seat_id: SeatId) {
        if self.icon_focus_output.is_none() {
            return;
        }
        let Some(window_id) = self.selected_icon_window() else {
            self.exit_icon_focus(seat_id);
            return;
        };
        // An iconlet stays an icon, and selected: its client hears that it
        // was activated.
        if self
            .windows
            .get(&window_id)
            .is_some_and(|w| w.borrow().iconlet)
        {
            self.iconlet_activations.push(window_id);
            return;
        }
        // Show and focus the window
        if let Some(window) = self.windows.get(&window_id) {
            {
                let mut w = window.borrow_mut();
                if w.hidden {
                    self.animate_iconify(&w);
                }
                w.show();
                w.place_top();
            }
        }
        self.mark_all_desktops_dirty();
        self.exit_icon_focus(seat_id);
        self.focus(window_id);
    }

    /// Update the cursor shape based on resize state or border hover.
    pub fn update_cursor_for_seat(&mut self, seat_id: SeatId) {
        if self.window_menu_mode == Some(WindowMenuMode::AltTab) {
            return;
        }
        let seat = match self.seats.get(&seat_id) {
            Some(seat) => seat.clone(),
            None => return,
        };

        // The picker overlay covers every window; their borders don't apply.
        if matches!(
            seat.borrow().pointer_target,
            super::PointerTarget::SharePicker(_)
        ) {
            seat.borrow_mut()
                .set_cursor_shape(Some(CursorShape::Crosshair));
            return;
        }

        let mut edges = 0u32;

        if let Some(window_id) = self.focused_window {
            if let Some(window) = self.windows.get(&window_id) {
                if let super::window::Operator::Resize {
                    edges: op_edges,
                    seat: Some(op_seat),
                    ..
                } = &window.borrow().operator
                {
                    if let Some(op_seat) = op_seat.upgrade() {
                        if op_seat.borrow().id == seat_id {
                            edges = *op_edges;
                        }
                    }
                }
            }
        }

        if edges == 0 {
            let window_below = seat.borrow().window_below_pointer.clone();
            if let Some(weak) = window_below {
                if let Some(window) = weak.upgrade() {
                    // Show the edges a press here would resize.
                    let pointer = seat.borrow().pointer();
                    edges = self.resize_edges_at(&window.borrow(), pointer).bits();
                }
            }
        }

        if edges != 0 {
            let shape = cursor_shape_for_edges(edges);
            seat.borrow_mut().set_cursor_shape(shape);
            return;
        }

        // For WM-owned surfaces, force a sensible cursor so the previous
        // application's cursor doesn't leak through. Over desktop icons we
        // show the pointer (hand); everywhere else on our surfaces, the
        // default arrow.
        let (target, surface_x, surface_y) = {
            let seat_ref = seat.borrow();
            (
                seat_ref.pointer_target,
                seat_ref.last_surface_x,
                seat_ref.last_surface_y,
            )
        };

        let shape = match target {
            super::PointerTarget::Desktop(output_id) => {
                let on_icon = self
                    .outputs
                    .get(&output_id)
                    .and_then(|o| {
                        let o = o.borrow();
                        o.desktop_surface
                            .as_ref()
                            .and_then(|d| d.icon_at(surface_x, surface_y))
                    })
                    .is_some();
                if on_icon {
                    Some(CursorShape::Pointer)
                } else {
                    Some(CursorShape::Default)
                }
            }
            super::PointerTarget::Menu | super::PointerTarget::Titlebar(_) => {
                Some(CursorShape::Default)
            }
            super::PointerTarget::SharePicker(_) => Some(CursorShape::Crosshair),
            // MenuShield hides the cursor itself, so don't touch it here.
            super::PointerTarget::MenuShield(_) | super::PointerTarget::None => None,
        };

        seat.borrow_mut().set_cursor_shape(shape);
    }

    /// Windows anchored to an output that moved keep their position relative
    /// to it (river re-anchors remaining outputs on unplug, which would
    /// otherwise strand them at stale global coordinates).
    fn apply_output_shift(&mut self, output_id: OutputId, dx: i32, dy: i32) {
        for window in self.windows.values() {
            let mut w = window.borrow_mut();
            // A window being moved or resized follows the pointer, whose
            // global position the layout change doesn't touch; shifting it
            // would only be undone by the next pointer motion.
            if w.position_undefined || !matches!(w.operator, super::window::Operator::None) {
                continue;
            }
            let anchored = w
                .output
                .as_ref()
                .and_then(|o| o.upgrade())
                .map(|o| o.borrow().id == output_id)
                .unwrap_or(false);
            if !anchored {
                continue;
            }
            // set_position() keeps pre_fullscreen in sync with the position
            // while the window is windowed; only shift it ourselves otherwise.
            let tracks_pre_fullscreen =
                matches!(w.fullscreen, super::window::FullscreenState::None)
                    && !w.pending_unfullscreen_restore;
            let (new_x, new_y) = (w.x + dx, w.y + dy);
            w.set_position(new_x, new_y);
            if let Some(ref mut saved) = w.pre_snap {
                saved.x += dx;
                saved.y += dy;
            }
            if !tracks_pre_fullscreen {
                if let Some(ref mut saved) = w.pre_fullscreen {
                    saved.x += dx;
                    saved.y += dy;
                }
            }
        }
    }

    /// The output other than `exclude` whose center is closest to the center
    /// of `rect` (x, y, width, height); ties go to the lowest id.
    fn nearest_output(&self, rect: (i32, i32, i32, i32), exclude: OutputId) -> Option<OutputId> {
        let center = |x: i32, y: i32, w: i32, h: i32| {
            (
                i64::from(x) * 2 + i64::from(w),
                i64::from(y) * 2 + i64::from(h),
            )
        };
        let (cx, cy) = center(rect.0, rect.1, rect.2, rect.3);
        self.outputs
            .iter()
            .filter(|(&id, _)| id != exclude)
            .map(|(&id, output)| {
                let output = output.borrow();
                let (ox, oy) = center(output.x, output.y, output.width, output.height);
                ((ox - cx).pow(2) + (oy - cy).pow(2), id)
            })
            .min()
            .map(|(_, id)| id)
    }

    /// Restore the windowed geometry of a window that was fullscreen on a
    /// removed output while anchored to a remaining one.
    fn restore_from_stale_fullscreen(&mut self, window_id: WindowId) {
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        let mut w = window.borrow_mut();
        if !w.clear_stale_fullscreen() {
            return;
        }
        // Leaving fullscreen leaves position and dimensions undefined until
        // both are proposed.
        if let Some(saved) = w.pre_fullscreen {
            w.set_position(saved.x, saved.y);
            w.propose_dimensions(saved.width, saved.height);
        } else {
            // No windowed geometry to go back to: let the client pick its
            // size, at the top-left of the output it's anchored to.
            let origin = w
                .output
                .as_ref()
                .and_then(|output| output.upgrade())
                .map(|output| {
                    let (x, y, _, _) = output.borrow().usable_area();
                    (x, y)
                });
            if let Some((x, y)) = origin {
                w.set_position(x, y);
            }
            w.propose_preferred_dimensions();
        }
    }

    /// Keep windows on an output that changed size (a new resolution or scale)
    /// usable: snapped and maximized windows are snapped again to the new
    /// size, and windows that fit the output before but not anymore are moved
    /// back onto it, shrunk as far as needed and their minimum size allows.
    /// Windows that already reached past the output's edges were put there
    /// on purpose and stay where they are.
    fn refit_output_windows(&mut self, output_id: OutputId, old_width: i32, old_height: i32) {
        use super::window::{FullscreenState, Operator, SavedGeometry, SnapState};

        let Some(output) = self.outputs.get(&output_id) else {
            return;
        };
        let (old_rect, new_rect, area) = {
            let out = output.borrow();
            let new_rect = (out.x, out.y, out.width, out.height);
            // The usable area may still reflect exclusive zones laid out for
            // the old size; never let it reach past the output.
            let area = intersect_rects(out.usable_area(), new_rect).unwrap_or(new_rect);
            ((out.x, out.y, old_width, old_height), new_rect, area)
        };
        if old_width <= 0 || old_height <= 0 || area.2 <= 0 || area.3 <= 0 {
            return;
        }

        let window_ids: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, window)| {
                let w = window.borrow();
                !w.position_undefined
                    && matches!(w.operator, Operator::None)
                    && w.output
                        .as_ref()
                        .and_then(|o| o.upgrade())
                        .is_some_and(|o| o.borrow().id == output_id)
            })
            .map(|(&id, _)| id)
            .collect();

        for window_id in window_ids {
            let Some(window) = self.windows.get(&window_id).cloned() else {
                continue;
            };
            let insets = self.frame_insets(&window.borrow());
            let min_size = {
                let w = window.borrow();
                (w.min_width, w.min_height)
            };
            let refit = |rect: SavedGeometry| {
                refit_rect(
                    (rect.x, rect.y, rect.width, rect.height),
                    insets,
                    min_size,
                    old_rect,
                    new_rect,
                    area,
                )
                .map(|(x, y, width, height)| SavedGeometry {
                    x,
                    y,
                    width,
                    height,
                })
            };

            let (fullscreen, snap, current, pre_snap, pre_fullscreen) = {
                let w = window.borrow();
                let snap = w.snap_state.or(w.maximized.then_some(SnapState::Maximized));
                let current = SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                };
                (
                    !matches!(w.fullscreen, FullscreenState::None),
                    snap,
                    current,
                    w.pre_snap,
                    w.pre_fullscreen,
                )
            };

            if fullscreen {
                // River sizes fullscreen windows; fix up where they go back to.
                if let Some(saved) = pre_fullscreen.and_then(refit) {
                    window.borrow_mut().pre_fullscreen = Some(saved);
                }
                continue;
            }

            let geometry = match snap {
                Some(snap) => {
                    let (x, y, width, height) = self.snapped_geometry(window_id, snap, area);
                    Some(SavedGeometry {
                        x,
                        y,
                        width,
                        height,
                    })
                }
                None => refit(current),
            };
            let pre_snap = snap.and(pre_snap).and_then(refit);

            let mut w = window.borrow_mut();
            if let Some(saved) = pre_snap {
                w.pre_snap = Some(saved);
            }
            if let Some(geometry) = geometry {
                w.set_position(geometry.x, geometry.y);
                if (geometry.width, geometry.height) != (current.width, current.height) {
                    w.propose_dimensions(geometry.width, geometry.height);
                }
            }
        }
    }

    /// Snap the snapped and maximized windows anchored to `output_id` again
    /// to its current usable area, so they follow bars that appear, go away
    /// or change size. Other windows stay where they are.
    fn resnap_output_windows(&mut self, output_id: OutputId) {
        use super::window::{FullscreenState, Operator, SnapState};

        let Some(output) = self.outputs.get(&output_id) else {
            return;
        };
        let area = {
            let out = output.borrow();
            let rect = (out.x, out.y, out.width, out.height);
            intersect_rects(out.usable_area(), rect).unwrap_or(rect)
        };
        if area.2 <= 0 || area.3 <= 0 {
            return;
        }

        let snapped: Vec<(WindowId, SnapState)> = self
            .windows
            .iter()
            .filter_map(|(&id, window)| {
                let w = window.borrow();
                let anchored = w
                    .output
                    .as_ref()
                    .and_then(|o| o.upgrade())
                    .is_some_and(|o| o.borrow().id == output_id);
                if !anchored
                    || w.position_undefined
                    || !matches!(w.operator, Operator::None)
                    || !matches!(w.fullscreen, FullscreenState::None)
                {
                    return None;
                }
                let snap = w
                    .snap_state
                    .or(w.maximized.then_some(SnapState::Maximized))?;
                Some((id, snap))
            })
            .collect();

        for (window_id, snap) in snapped {
            let (x, y, width, height) = self.snapped_geometry(window_id, snap, area);
            let Some(window) = self.windows.get(&window_id) else {
                continue;
            };
            let mut w = window.borrow_mut();
            if (w.x, w.y) != (x, y) {
                w.set_position(x, y);
            }
            if (w.width, w.height) != (width, height) {
                w.propose_dimensions(width, height);
            }
        }
    }

    /// Carry `rect`, a window's geometry within `old_area`, over to output
    /// `target_id`, keeping its position relative to the usable area. The
    /// window keeps its size unless it doesn't fit or `resize` is set. A
    /// snapped or maximized window is snapped the same way on the target, and
    /// its restore geometry moves along. Returns the geometry the window was
    /// given.
    fn relocate_window(
        &mut self,
        window_id: WindowId,
        rect: super::window::SavedGeometry,
        old_area: (i32, i32, i32, i32),
        target_id: OutputId,
        resize: bool,
    ) -> super::window::SavedGeometry {
        let new_area = self
            .outputs
            .get(&target_id)
            .map(|output| output.borrow().usable_area())
            .unwrap_or(old_area);
        let (snap_state, maximized, pre_snap) = self
            .windows
            .get(&window_id)
            .map(|window| {
                let w = window.borrow();
                (w.snap_state, w.maximized, w.pre_snap)
            })
            .unwrap_or_default();

        let snap_state = snap_state.or(maximized.then_some(super::window::SnapState::Maximized));
        let too_large = rect.width.max(1) > new_area.2 || rect.height.max(1) > new_area.3;
        let (x, y, width, height) = match snap_state {
            Some(snap) => self.snapped_geometry(window_id, snap, new_area),
            None => map_rect_between_areas(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                old_area,
                new_area,
                too_large,
            ),
        };
        let mapped_pre_snap = if snap_state.is_some() {
            pre_snap.map(|s| {
                let (x, y, width, height) =
                    map_rect_between_areas(s.x, s.y, s.width, s.height, old_area, new_area, true);
                super::window::SavedGeometry {
                    x,
                    y,
                    width,
                    height,
                }
            })
        } else {
            None
        };

        self.set_window_output(window_id, target_id);
        if let Some(window) = self.windows.get(&window_id) {
            let mut w = window.borrow_mut();
            if let Some(saved) = mapped_pre_snap {
                w.pre_snap = Some(saved);
            }
            w.set_position(x, y);
            if snap_state.is_some() || too_large || resize {
                w.propose_dimensions(width, height);
            }
        }
        super::window::SavedGeometry {
            x,
            y,
            width,
            height,
        }
    }

    /// Move a window from a removed output onto a remaining one, mapping its
    /// geometry proportionally. Maximized/snapped windows are snapped the same
    /// way on the target; fullscreen-on-the-dead-output degrades to
    /// its pre-fullscreen geometry per the protocol's implicit exit.
    ///
    /// If the output came back (while the session was locked), the window
    /// goes back onto it instead, where it was and fullscreen if it was.
    fn migrate_orphaned_window(&mut self, orphan: OutputOrphan) {
        let window_id = orphan.window_id;
        let dead_area = orphan.area;
        let home = self.output_named(&orphan.output);
        let target_id = home
            .or(self.current_output)
            .filter(|id| self.outputs.contains_key(id))
            .or_else(|| self.outputs.keys().min().copied());
        let Some(target_id) = target_id else {
            self.pending_output_orphans.push(orphan);
            return;
        };
        let Some(target) = self.outputs.get(&target_id).cloned() else {
            return;
        };
        let (new_area, target_rect) = {
            let target = target.borrow();
            (
                target.usable_area(),
                (target.x, target.y, target.width, target.height),
            )
        };
        if new_area.2 <= 0 || new_area.3 <= 0 {
            self.pending_output_orphans.push(orphan);
            return;
        }
        // Back on its output, which is where it was: the window stays put.
        // Bars on it may not be back yet, so it is not mapped from the area
        // they left to the one without them; snapped windows are snapped to
        // the area there is now, and again once they are back.
        let back_home = home == Some(target_id);
        let from_area = if back_home && target_rect == orphan.output_rect {
            new_area
        } else {
            dead_area
        };

        if back_home
            && orphan.fullscreen
            && self.fullscreen_again(window_id, target_id, Some(from_area))
        {
            self.set_window_output(window_id, target_id);
            return;
        }

        let (rect, stale_fullscreen, unplaced) = {
            let Some(window) = self.windows.get(&window_id) else {
                return;
            };
            let mut w = window.borrow_mut();

            // Use the pre-fullscreen geometry as migration base.
            let stale_fullscreen = w.clear_stale_fullscreen();
            let rect = if stale_fullscreen {
                w.pre_fullscreen.unwrap_or(super::window::SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                })
            } else {
                super::window::SavedGeometry {
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                }
            };
            (rect, stale_fullscreen, w.position_undefined)
        };

        // Not placed yet: there is no geometry to carry over, and the initial
        // placement will still happen once the window is set up.
        if unplaced && !stale_fullscreen {
            self.set_window_output(window_id, target_id);
            return;
        }

        // Leaving fullscreen leaves position and dimensions undefined until
        // both are proposed, so always propose the windowed size.
        let placed = self.relocate_window(window_id, rect, from_area, target_id, stale_fullscreen);
        if stale_fullscreen {
            if let Some(window) = self.windows.get(&window_id) {
                window.borrow_mut().pre_fullscreen = Some(placed);
            }
        }
    }

    /// Make a window fullscreen on a removed output fullscreen again on
    /// `output_id`, the output that came back in its place. Its windowed
    /// geometry is carried over from `old_area`, if given, to the output's
    /// usable area. Returns whether the window was fullscreen on a removed
    /// output.
    fn fullscreen_again(
        &mut self,
        window_id: WindowId,
        output_id: OutputId,
        old_area: Option<(i32, i32, i32, i32)>,
    ) -> bool {
        let (Some(window), Some(output_rc)) = (
            self.windows.get(&window_id).cloned(),
            self.outputs.get(&output_id).cloned(),
        ) else {
            return false;
        };
        let mut w = window.borrow_mut();
        let stale = match &w.fullscreen {
            super::window::FullscreenState::Output(output) => output.upgrade().is_none(),
            _ => false,
        };
        if !stale {
            return false;
        }
        let output = output_rc.borrow();
        let Some(rwm_output) = output.rwm_output.as_ref() else {
            return false;
        };
        let new_area = output.usable_area();
        if let (Some(saved), Some(old_area)) = (w.pre_fullscreen, old_area) {
            if old_area != new_area {
                let too_large = saved.width > new_area.2 || saved.height > new_area.3;
                let (x, y, width, height) = map_rect_between_areas(
                    saved.x,
                    saved.y,
                    saved.width,
                    saved.height,
                    old_area,
                    new_area,
                    too_large,
                );
                w.pre_fullscreen = Some(super::window::SavedGeometry {
                    x,
                    y,
                    width,
                    height,
                });
            }
        }
        w.fullscreen_on(rwm_output);
        w.fullscreen = super::window::FullscreenState::Output(Rc::downgrade(&output_rc));
        true
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new(false)
    }
}

fn shell_argv(cmd: &str) -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), cmd.to_string()]
}

/// The corner of `window` nearest `(px, py)`: the corner of the quarter of
/// the window that the point is in.
fn resize_corner(window: &Window, (px, py): (i32, i32)) -> Edges {
    let horizontal = if px < window.x + window.width / 2 {
        Edges::Left
    } else {
        Edges::Right
    };
    let vertical = if py < window.y + window.height / 2 {
        Edges::Top
    } else {
        Edges::Bottom
    };
    horizontal | vertical
}

fn calculate_resize_edges_near_border(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    border: i32,
    px: i32,
    py: i32,
) -> u32 {
    if width <= 0 || height <= 0 || border <= 0 {
        return 0;
    }

    let left_edge = x;
    let right_edge = x + width;
    let top_edge = y;
    let bottom_edge = y + height;

    let within_vert = py >= top_edge - border && py <= bottom_edge + border;
    let within_horiz = px >= left_edge - border && px <= right_edge + border;

    let dist_left = (px - left_edge).abs();
    let dist_right = (px - right_edge).abs();
    let dist_top = (py - top_edge).abs();
    let dist_bottom = (py - bottom_edge).abs();

    let mut edges = 0u32;

    if within_vert {
        let mut horiz = 0u32;
        if dist_left <= border {
            horiz = 4;
        }
        if dist_right <= border && (horiz == 0 || dist_right < dist_left) {
            horiz = 8;
        }
        edges |= horiz;
    }

    if within_horiz {
        let mut vert = 0u32;
        if dist_top <= border {
            vert = 1;
        }
        if dist_bottom <= border && (vert == 0 || dist_bottom < dist_top) {
            vert = 2;
        }
        edges |= vert;
    }

    edges
}

/// An output's rectangle in the global space: x, y, width, height.
type OutputRect = (i32, i32, i32, i32);

fn output_rect(output: &Rc<RefCell<Output>>) -> OutputRect {
    let o = output.borrow();
    (o.x, o.y, o.width, o.height)
}

/// Where a point on a window's `frame` (around its `content`) ends up
/// once its content has moved to `after`: at the same place relative to
/// the content, or on the same spot of the decorations, which keep their
/// size. None if the point is off the frame.
fn carried_point(
    (x, y): (i32, i32),
    frame: OutputRect,
    content: OutputRect,
    after: OutputRect,
) -> Option<(i32, i32)> {
    let (fx, fy, fw, fh) = frame;
    if x < fx || x >= fx + fw || y < fy || y >= fy + fh {
        return None;
    }
    // Along one axis: start and length of the content, before and after.
    let carry = |p: i32, (start, len): (i32, i32), (to, to_len): (i32, i32)| {
        if p < start {
            to - (start - p)
        } else if p >= start + len {
            to + to_len + (p - start - len)
        } else {
            to + ((p - start) as i64 * to_len as i64 / len as i64) as i32
        }
    };
    Some((
        carry(x, (content.0, content.2), (after.0, after.2)),
        carry(y, (content.1, content.3), (after.1, after.3)),
    ))
}

/// The output to go to from the output at `from` in `direction`, among
/// `others`.
///
/// An output lies in a direction when its center is past that edge of
/// `from`. Of those, the one closest along the direction wins, preferring
/// outputs that line up with `from` across it. Past the last output there
/// is none: it doesn't wrap around.
fn output_toward(
    from: OutputRect,
    others: &[(OutputId, OutputRect)],
    direction: OutputDirection,
) -> Option<OutputId> {
    // Work in a frame where the direction is to the right: each rectangle
    // as (start, end) along the direction and across it, doubled to keep
    // centers whole.
    let frame = |(x, y, w, h): OutputRect| {
        let (x, y, w, h) = (x as i64 * 2, y as i64 * 2, w as i64 * 2, h as i64 * 2);
        let (along, across) = match direction {
            OutputDirection::Right => ((x, x + w), (y, y + h)),
            OutputDirection::Left => ((-x - w, -x), (y, y + h)),
            OutputDirection::Down => ((y, y + h), (x, x + w)),
            OutputDirection::Up => ((-y - h, -y), (x, x + w)),
        };
        (along, across)
    };
    let center = |(start, end): (i64, i64)| (start + end) / 2;
    let ((_, from_end), from_across) = frame(from);
    others
        .iter()
        .map(|&(id, rect)| {
            let (along, across) = frame(rect);
            let overlaps = across.0 < from_across.1 && from_across.0 < across.1;
            let skew = (center(across) - center(from_across)).abs();
            (id, along, overlaps, skew)
        })
        .filter(|&(_, along, ..)| center(along) > from_end)
        .min_by_key(|&(id, along, overlaps, skew)| {
            (!overlaps, (along.0 - from_end).max(0), skew, id)
        })
        .map(|(id, ..)| id)
}

fn cursor_shape_for_edges(edges: u32) -> Option<CursorShape> {
    let horiz = edges & (4 | 8);
    let vert = edges & (1 | 2);

    if horiz == 4 && vert == 1 {
        return Some(CursorShape::NwResize);
    }
    if horiz == 8 && vert == 1 {
        return Some(CursorShape::NeResize);
    }
    if horiz == 4 && vert == 2 {
        return Some(CursorShape::SwResize);
    }
    if horiz == 8 && vert == 2 {
        return Some(CursorShape::SeResize);
    }
    if horiz == 4 && vert == 0 {
        return Some(CursorShape::WResize);
    }
    if horiz == 8 && vert == 0 {
        return Some(CursorShape::EResize);
    }
    if horiz == 0 && vert == 1 {
        return Some(CursorShape::NResize);
    }
    if horiz == 0 && vert == 2 {
        return Some(CursorShape::SResize);
    }
    if horiz == 12 && vert == 0 {
        return Some(CursorShape::EwResize);
    }
    if horiz == 0 && vert == 3 {
        return Some(CursorShape::NsResize);
    }
    if horiz == 12 && vert == 3 {
        return Some(CursorShape::AllResize);
    }

    None
}

/// `button` went down on a window's titlebar, away from its buttons: a
/// double-click (un)maximizes the window, anything else starts moving it.
fn press_titlebar(seat: &Rc<RefCell<Seat>>, window: &Rc<RefCell<Window>>, button: u32) {
    let mut w = window.borrow_mut();
    let now = std::time::Instant::now();
    let click = seat.borrow_mut().titlebar_clicks.press(w.id, button, now);
    match click {
        super::Click::Double => {
            if w.has_maximize_button() {
                let event = if w.maximized {
                    super::window::WindowEvent::Unmaximize
                } else {
                    super::window::WindowEvent::Maximize
                };
                w.queue_event(event);
            }
        }
        super::Click::Single => {
            w.floating = true;
            w.start_move(Rc::downgrade(seat), super::window::RestoreAnchor::Top);
            seat.borrow().start_pointer_op();
        }
    }
}

fn point_in_titlebar(x: i32, y: i32, width: i32, titlebar_height: i32, px: i32, py: i32) -> bool {
    if width <= 0 || titlebar_height <= 0 {
        return false;
    }

    px >= x && px <= x + width && py >= y - titlebar_height && py <= y
}

/// `with_app_name`: lead the title with the name of the window's
/// application, for lists that mix windows of different applications.
fn menu_item_from_window(
    window_id: WindowId,
    focused: Option<WindowId>,
    window: &Window,
    with_app_name: bool,
) -> MenuItem {
    let app_name = window.app_id.as_deref().and_then(super::app_info::app_name);
    let title = window
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let title = match (title, app_name) {
        (Some(title), Some(app_name)) if with_app_name => super::app_info::title_with_app_name(
            title,
            &app_name,
            window.app_id.as_deref().unwrap_or_default(),
        ),
        (Some(title), _) => title.to_string(),
        (None, Some(app_name)) => app_name,
        (None, None) => window
            .app_id
            .clone()
            .unwrap_or_else(|| format!("Window {}", window_id)),
    };

    MenuItem::window(window_id, title, window.hidden, focused == Some(window_id))
}

/// Proportionally map a rect from one output area to another, clamped to
/// fit. `resize = false` keeps the rect's size (clamped); `true` scales it
/// with the area ratio.
fn map_rect_between_areas(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    old_area: (i32, i32, i32, i32),
    new_area: (i32, i32, i32, i32),
    resize: bool,
) -> (i32, i32, i32, i32) {
    let (ox, oy, ow, oh) = old_area;
    let (nx, ny, nw, nh) = new_area;
    let rect_w = w.max(1);
    let rect_h = h.max(1);
    let ratio_w = rect_w as f32 / ow as f32;
    let ratio_h = rect_h as f32 / oh as f32;
    let mut new_w = if resize {
        (ratio_w * nw as f32).round() as i32
    } else {
        rect_w
    };
    let mut new_h = if resize {
        (ratio_h * nh as f32).round() as i32
    } else {
        rect_h
    };
    new_w = new_w.max(1).min(nw);
    new_h = new_h.max(1).min(nh);

    let rel_x = (x - ox) as f32 / ow as f32;
    let rel_y = (y - oy) as f32 / oh as f32;
    let mut new_x = nx + (rel_x * nw as f32).round() as i32;
    let mut new_y = ny + (rel_y * nh as f32).round() as i32;
    let max_x = nx + (nw - new_w).max(0);
    let max_y = ny + (nh - new_h).max(0);
    new_x = new_x.clamp(nx, max_x);
    new_y = new_y.clamp(ny, max_y);
    (new_x, new_y, new_w, new_h)
}

/// The overlap of two (x, y, width, height) rects, if any.
fn intersect_rects(
    a: (i32, i32, i32, i32),
    b: (i32, i32, i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let x1 = a.0.max(b.0);
    let y1 = a.1.max(b.1);
    let x2 = (a.0 + a.2).min(b.0 + b.2);
    let y2 = (a.1 + a.3).min(b.1 + b.3);
    (x2 > x1 && y2 > y1).then_some((x1, y1, x2 - x1, y2 - y1))
}

/// Move a new window's content `rect` so its frame (content plus `insets`:
/// left, top, right, bottom) lies within `area`, by as little as possible.
/// Returns the new position and whether the frame is too large to fit, in
/// which case it's pinned to the area's top-left.
fn fit_new_window(
    rect: (i32, i32, i32, i32),
    insets: (i32, i32, i32, i32),
    area: (i32, i32, i32, i32),
) -> (i32, i32, bool) {
    let (x, y, width, height) = rect;
    let (left, top, right, bottom) = insets;
    let (ax, ay, aw, ah) = area;
    let frame_w = width + left + right;
    let frame_h = height + top + bottom;
    let frame_x = (x - left).clamp(ax, (ax + aw - frame_w).max(ax));
    let frame_y = (y - top).clamp(ay, (ay + ah - frame_h).max(ay));
    (frame_x + left, frame_y + top, frame_w > aw || frame_h > ah)
}

/// Whether rect `inner` lies entirely within rect `outer`.
fn rect_contains(outer: (i32, i32, i32, i32), inner: (i32, i32, i32, i32)) -> bool {
    inner.0 >= outer.0
        && inner.1 >= outer.1
        && inner.0 + inner.2 <= outer.0 + outer.2
        && inner.1 + inner.3 <= outer.1 + outer.3
}

/// Refit a window's content `rect` after its output changed from `old_rect`
/// to `new_rect`. Only a window whose frame (content plus `insets`: left, top,
/// right, bottom) fit the old output but not the new one is touched: it is
/// moved into `area` by as little as possible, and shrunk to fit if needed but
/// no smaller than `min_size`. If it can't fit, it's pinned to the top-left
/// so its titlebar stays reachable. Returns the new content rect, or `None`
/// if the window should stay as it is.
fn refit_rect(
    rect: (i32, i32, i32, i32),
    insets: (i32, i32, i32, i32),
    min_size: (i32, i32),
    old_rect: (i32, i32, i32, i32),
    new_rect: (i32, i32, i32, i32),
    area: (i32, i32, i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let (left, top, right, bottom) = insets;
    let frame = (
        rect.0 - left,
        rect.1 - top,
        rect.2 + left + right,
        rect.3 + top + bottom,
    );
    if !rect_contains(old_rect, frame) || rect_contains(new_rect, frame) {
        return None;
    }

    let (ax, ay, aw, ah) = area;
    let width = rect.2.min(aw - left - right).max(min_size.0).max(1);
    let height = rect.3.min(ah - top - bottom).max(min_size.1).max(1);
    let frame_w = width + left + right;
    let frame_h = height + top + bottom;
    let frame_x = frame.0.clamp(ax, (ax + aw - frame_w).max(ax));
    let frame_y = frame.1.clamp(ay, (ay + ah - frame_h).max(ay));
    Some((frame_x + left, frame_y + top, width, height))
}

/// `word` with its first letter in upper case.
fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The index of the desktop icon (dx, dy) away from `current` among `count`
/// icons laid out `cols` to a row, negative dy being up. The first row is at
/// the bottom of the desktop and rows fill from left to right.
///
/// Up onto a row that ends before the current column goes to its last icon;
/// steps off the grid's top or bottom stay put. Sideways steps run on into
/// the next row and wrap around at the ends.
fn icon_grid_step(current: usize, count: usize, cols: i32, dx: i32, dy: i32) -> usize {
    if count == 0 {
        return current;
    }
    let (current, count, cols) = (current as i32, count as i32, cols.max(1));
    let next = if dy != 0 {
        let row = current / cols - dy;
        if row < 0 || row * cols >= count {
            current
        } else {
            (row * cols + current % cols).min(count - 1)
        }
    } else {
        (current + dx).rem_euclid(count)
    };
    next as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canoe::{IconMenuEntry, MenuMark};

    #[test]
    fn icon_grid_steps_up_into_the_rows_above() {
        // 7 icons, 3 to a row: 0 1 2 at the bottom, then 3 4 5, then 6.
        assert_eq!(icon_grid_step(1, 7, 3, 0, -1), 4);
        assert_eq!(icon_grid_step(4, 7, 3, 0, 1), 1);
        // Above 5 there is no icon in its column: the top row's last one.
        assert_eq!(icon_grid_step(5, 7, 3, 0, -1), 6);
        // Off the top and the bottom.
        assert_eq!(icon_grid_step(6, 7, 3, 0, -1), 6);
        assert_eq!(icon_grid_step(2, 7, 3, 0, 1), 2);
    }

    #[test]
    fn icon_grid_steps_sideways_wrap_around() {
        assert_eq!(icon_grid_step(2, 7, 3, 1, 0), 3);
        assert_eq!(icon_grid_step(6, 7, 3, 1, 0), 0);
        assert_eq!(icon_grid_step(0, 7, 3, -1, 0), 6);
    }

    #[test]
    fn minimizing_the_focused_window_without_a_desktop_focuses_the_next() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        add_stacked_window(&mut ctx, 12, 1, false);
        ctx.focus(10);

        // From a key binding: no desktop to select the icon on.
        ctx.execute_action(Action::HideFocused, 1);
        assert_eq!(ctx.focused_window, Some(11));
        assert_eq!(ctx.icon_focus_output, None);

        // From the minimize button.
        ctx.hide_window(11);
        assert_eq!(ctx.focused_window, Some(12));
        assert!(!ctx.icon_focus_until_release);
    }

    #[test]
    fn minimizing_sinks_a_window_below_the_shown_ones() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        add_stacked_window(&mut ctx, 12, 1, false);
        add_stacked_window(&mut ctx, 13, 1, true);
        ctx.focus(10);

        ctx.hide_window(10);
        assert_eq!(ctx.focus_stack, vec![11, 12, 10, 13]);

        // The latest minimized window is the topmost of them.
        ctx.hide_window(12);
        assert_eq!(ctx.focus_stack, vec![11, 12, 10, 13]);
        ctx.hide_window(11);
        assert_eq!(ctx.focus_stack, vec![11, 12, 10, 13]);
    }

    #[test]
    fn focusing_an_urgent_window_ends_its_urgency() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(10);
        ctx.windows[&11].borrow_mut().urgent_since = Some(std::time::Instant::now());

        ctx.focus(10);
        assert!(ctx.windows[&11].borrow().urgent_since.is_some());
        ctx.focus(11);
        assert!(ctx.windows[&11].borrow().urgent_since.is_none());
    }

    #[test]
    fn commands_the_user_starts_wait_for_an_activation_token() {
        let mut ctx = context_with_output_ids(&[1]);
        ctx.execute_action(
            Action::Spawn {
                argv: vec!["bitwarden-desktop".into()],
            },
            1,
        );
        ctx.execute_action(
            Action::SpawnShell {
                cmd: "fuzzel".into(),
            },
            1,
        );
        assert_eq!(
            ctx.launches,
            vec![vec!["bitwarden-desktop".to_string()], shell_argv("fuzzel"),]
        );
    }

    fn add_app_window(ctx: &mut Context, id: WindowId, output_id: OutputId, app_id: &str) {
        add_stacked_window(ctx, id, output_id, false);
        ctx.windows[&id].borrow_mut().app_id = Some(app_id.to_string());
    }

    #[test]
    fn hiding_the_app_minimizes_its_windows_on_all_outputs() {
        let mut ctx = context_with_output_ids(&[1, 2]);
        add_app_window(&mut ctx, 10, 1, "foot");
        add_app_window(&mut ctx, 11, 1, "firefox");
        add_app_window(&mut ctx, 12, 2, "foot");
        add_app_window(&mut ctx, 13, 1, "foot");
        ctx.focus(12);
        ctx.focus(10);

        ctx.execute_action(Action::HideFocusedApp, 1);

        assert!(hidden(&ctx, 10) && hidden(&ctx, 12) && hidden(&ctx, 13));
        assert!(!hidden(&ctx, 11));
        assert_eq!(ctx.focused_window, Some(11));
        // The focused window was minimized last, after the less recently
        // focused ones.
        let seq = |id| ctx.windows[&id].borrow().minimize_seq;
        assert!(seq(13) < seq(12) && seq(12) < seq(10));
    }

    #[test]
    fn hiding_an_app_without_an_app_id_minimizes_only_its_window() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(10);

        ctx.execute_action(Action::HideFocusedApp, 1);

        assert!(hidden(&ctx, 10));
        assert!(!hidden(&ctx, 11));
        assert_eq!(ctx.focused_window, Some(11));
    }

    #[test]
    fn hiding_other_apps_keeps_the_focused_apps_windows() {
        let mut ctx = context_with_output_ids(&[1, 2]);
        add_app_window(&mut ctx, 10, 1, "foot");
        add_app_window(&mut ctx, 11, 1, "firefox");
        add_app_window(&mut ctx, 12, 2, "foot");
        add_app_window(&mut ctx, 13, 2, "gimp");
        add_stacked_window(&mut ctx, 14, 1, false);
        ctx.focus(13);
        ctx.focus(11);
        ctx.focus(10);

        ctx.execute_action(Action::HideOtherApps, 1);

        assert!(!hidden(&ctx, 10) && !hidden(&ctx, 12));
        assert!(hidden(&ctx, 11) && hidden(&ctx, 13) && hidden(&ctx, 14));
        assert_eq!(ctx.focused_window, Some(10));
        let seq = |id| ctx.windows[&id].borrow().minimize_seq;
        assert!(seq(14) < seq(13) && seq(13) < seq(11));
    }

    #[test]
    fn hiding_other_apps_without_an_app_id_keeps_only_the_focused_window() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        add_app_window(&mut ctx, 12, 1, "foot");
        ctx.focus(10);

        ctx.execute_action(Action::HideOtherApps, 1);

        assert!(!hidden(&ctx, 10));
        assert!(hidden(&ctx, 11) && hidden(&ctx, 12));
        assert_eq!(ctx.focused_window, Some(10));
    }

    #[test]
    fn focusing_a_window_leaves_the_icon_selection() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        ctx.icon_focus_output = Some(1);

        ctx.focus(10);

        assert_eq!(ctx.icon_focus_output, None);
        assert_eq!(ctx.focused_window, Some(10));
    }

    #[test]
    fn default_bindings_stay_active_beside_the_icon_bindings() {
        use crate::binding::BindingEvent;
        use crate::config::{modifiers::SUPER, Mode};
        use xkbcommon::xkb::Keysym;

        let ctx = Context::new(true);
        let mut seat = Seat::new(1);
        ctx.setup_seat_bindings(&mut seat);
        seat.switch_mode(Mode::DesktopIcons);

        let enabled = |seat: &Seat, keysym: Keysym, mods: u32| -> Vec<Action> {
            seat.xkb_bindings
                .iter()
                .filter(|b| {
                    b.enabled
                        && b.keysym == keysym.raw()
                        && b.modifiers == mods
                        && b.event == BindingEvent::Pressed
                })
                .map(|b| b.action.clone())
                .collect()
        };
        assert!(matches!(
            enabled(&seat, Keysym::Up, SUPER).as_slice(),
            [Action::IconActivate]
        ));
        assert!(matches!(
            enabled(&seat, Keysym::Tab, SUPER).as_slice(),
            [Action::WindowMenuCycle { .. }]
        ));

        seat.switch_mode(Mode::Default);
        assert!(matches!(
            enabled(&seat, Keysym::Up, SUPER).as_slice(),
            [Action::MaximizeFocused]
        ));
    }

    /// A context with outputs `(id, x, y, width, height)`, no Wayland objects.
    fn context_with_outputs(outputs: &[(OutputId, i32, i32, i32, i32)]) -> Context {
        let mut ctx = Context::new(false);
        for &(id, x, y, width, height) in outputs {
            let mut output = Output::new(id);
            output.update_position(x, y);
            output.update_dimensions(width, height);
            ctx.outputs.insert(id, Rc::new(RefCell::new(output)));
        }
        ctx
    }

    /// Add a placed window `(x, y, width, height)` anchored to `output_id`.
    fn add_window(
        ctx: &mut Context,
        id: WindowId,
        output_id: OutputId,
        rect: (i32, i32, i32, i32),
    ) {
        let mut window = Window::new(id);
        window.output = ctx.outputs.get(&output_id).map(Rc::downgrade);
        window.set_position(rect.0, rect.1);
        window.update_dimensions(rect.2, rect.3);
        ctx.windows.insert(id, Rc::new(RefCell::new(window)));
    }

    #[test]
    fn map_rect_keeps_size_and_relative_position() {
        let old = (1920, 0, 1920, 1080);
        let new = (0, 0, 1280, 720);
        // Top-left at 25% / 50% of the old area, size fits the new one.
        assert_eq!(
            map_rect_between_areas(2400, 540, 400, 300, old, new, false),
            (320, 360, 400, 300)
        );
    }

    #[test]
    fn map_rect_scales_when_resizing() {
        let old = (0, 0, 2000, 1000);
        let new = (0, 0, 1000, 500);
        assert_eq!(
            map_rect_between_areas(1000, 0, 1000, 1000, old, new, true),
            (500, 0, 500, 500)
        );
    }

    #[test]
    fn map_rect_clamps_into_new_area() {
        let old = (0, 0, 2000, 1000);
        let new = (100, 50, 1000, 500);
        // Too large without resizing: clamped to the area and pinned to it.
        assert_eq!(
            map_rect_between_areas(1900, 900, 1500, 800, old, new, false),
            (100, 50, 1000, 500)
        );
        // Starting off the old area's right edge: kept inside the new one.
        assert_eq!(
            map_rect_between_areas(2500, 0, 200, 100, old, new, false),
            (900, 50, 200, 100)
        );
    }

    /// A window asked to start maximized, as Inkscape does.
    fn add_window_maximized_before_sized(ctx: &mut Context, id: WindowId, output_id: OutputId) {
        let mut window = Window::new(id);
        window.output = ctx.outputs.get(&output_id).map(Rc::downgrade);
        ctx.windows.insert(id, Rc::new(RefCell::new(window)));
        ctx.current_output = Some(output_id);
        ctx.maximize_window(id);
    }

    /// A window that maximized itself and then pinned its size to that,
    /// like Saudade's overlay, focused.
    fn add_pinned_maximized(ctx: &mut Context, id: WindowId, output_id: OutputId) {
        add_window(ctx, id, output_id, (2000, 100, 800, 600));
        ctx.current_output = Some(output_id);
        ctx.maximize_window(id);
        {
            let mut w = ctx.windows[&id].borrow_mut();
            let (width, height) = (w.width, w.height);
            (w.min_width, w.max_width) = (width, width);
            (w.min_height, w.max_height) = (height, height);
        }
        ctx.focused_window = Some(id);
    }

    fn rect_of(ctx: &Context, id: WindowId) -> (bool, i32, i32, i32, i32) {
        let w = ctx.windows[&id].borrow();
        (w.maximized, w.x, w.y, w.width, w.height)
    }

    #[test]
    fn a_pinned_maximized_window_does_not_snap() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_pinned_maximized(&mut ctx, 10, 1);
        let before = rect_of(&ctx, 10);

        for side in [
            crate::binding::action::SnapSide::Left,
            crate::binding::action::SnapSide::Right,
        ] {
            ctx.execute_action(Action::SmartSnapHalf { side }, 1);
            assert_eq!(rect_of(&ctx, 10), before);
        }
        assert_eq!(
            ctx.windows[&10].borrow().snap_state,
            Some(super::super::window::SnapState::Maximized)
        );
    }

    #[test]
    fn a_pinned_maximized_window_stays_put_when_dragged() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_pinned_maximized(&mut ctx, 10, 1);
        let before = rect_of(&ctx, 10);

        let mut w = ctx.windows[&10].borrow_mut();
        w.start_move(
            std::rc::Weak::new(),
            crate::canoe::window::RestoreAnchor::Pointer,
        );
        assert_eq!(w.take_move_restore(), None);
        w.apply_op_delta(300, 200);
        drop(w);
        assert_eq!(rect_of(&ctx, 10), before);
    }

    #[test]
    fn hiding_a_pinned_maximized_window_minimizes_it() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_pinned_maximized(&mut ctx, 10, 1);

        ctx.execute_action(Action::SmartHideFocused, 1);
        let w = ctx.windows[&10].borrow();
        assert!(w.hidden);
        assert!(w.maximized);
    }

    #[test]
    fn a_window_wider_than_half_snaps_flush_to_the_right_edge() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 1200, 600));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.decoration = Some(WindowDecoration::Ssd);
            w.min_width = 1200;
        }
        ctx.focused_window = Some(10);
        let b = ctx.config.ui.border_width;

        ctx.execute_action(
            Action::SmartSnapHalf {
                side: crate::binding::action::SnapSide::Right,
            },
            1,
        );
        let w = ctx.windows[&10].borrow();
        assert_eq!(w.x, 1920 + 1920 - b - 1200);
        assert_eq!(w.proposed_dimensions().0, 1200);
    }

    #[test]
    fn a_window_wider_than_the_output_snaps_with_its_left_edge_visible() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 2400, 600));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.decoration = Some(WindowDecoration::Ssd);
            w.min_width = 2400;
        }
        ctx.focused_window = Some(10);
        let b = ctx.config.ui.border_width;

        ctx.execute_action(
            Action::SmartSnapHalf {
                side: crate::binding::action::SnapSide::Right,
            },
            1,
        );
        assert_eq!(ctx.windows[&10].borrow().x, 1920 + b);
    }

    #[test]
    fn a_fixed_size_window_is_not_maximized_by_key() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 400, 300));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            (w.min_width, w.max_width, w.min_height, w.max_height) = (400, 400, 300, 300);
        }
        ctx.focused_window = Some(10);

        ctx.execute_action(Action::MaximizeFocused, 1);
        assert_eq!(rect_of(&ctx, 10), (false, 2000, 100, 400, 300));
    }

    #[test]
    fn a_maximized_window_that_is_not_pinned_still_restores() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 800, 600));
        ctx.current_output = Some(1);
        ctx.maximize_window(10);
        ctx.focused_window = Some(10);

        ctx.execute_action(
            Action::SmartSnapHalf {
                side: crate::binding::action::SnapSide::Left,
            },
            1,
        );
        assert!(!ctx.windows[&10].borrow().maximized);
        ctx.maximize_window(10);
        ctx.execute_action(Action::SmartHideFocused, 1);
        let w = ctx.windows[&10].borrow();
        assert!(!w.maximized);
        assert!(!w.hidden);
    }

    #[test]
    fn unmaximizing_a_window_that_started_maximized_lets_it_pick_its_size() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window_maximized_before_sized(&mut ctx, 10, 1);
        let maximized_at = {
            let w = ctx.windows[&10].borrow();
            (w.x, w.y)
        };

        ctx.unmaximize_window(10);

        // Not shrunk to its minimum size at a position it never had (0, 0,
        // which may be off every output), but where it is, at its own size.
        let w = ctx.windows[&10].borrow();
        assert!(!w.maximized);
        assert_eq!((w.x, w.y), maximized_at);
        assert_eq!(w.proposed_dimensions(), (0, 0));
    }

    #[test]
    fn resizing_a_maximized_window_forgets_its_old_geometry() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window_maximized_before_sized(&mut ctx, 10, 1);
        {
            // Resized with modifier+drag, ending up floating.
            let mut w = ctx.windows[&10].borrow_mut();
            w.float_for_resize();
            assert!(!w.maximized && w.pre_snap.is_none());
            w.set_position(2000, 100);
            w.update_dimensions(1200, 800);
        }

        ctx.maximize_window(10);
        ctx.unmaximize_window(10);

        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (2000, 100));
        assert_eq!(w.proposed_dimensions(), (1200, 800));
    }

    #[test]
    fn output_shift_moves_window_and_saved_geometry_once() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 800, 600));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.snap_state = Some(super::super::window::SnapState::Left);
            w.pre_snap = Some(super::super::window::SavedGeometry {
                x: 2100,
                y: 200,
                width: 640,
                height: 480,
            });
        }

        ctx.pending_output_shifts.push((1, -1920, 0));
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (80, 100));
        let pre_fullscreen = w.pre_fullscreen.unwrap();
        assert_eq!((pre_fullscreen.x, pre_fullscreen.y), (80, 100));
        let pre_snap = w.pre_snap.unwrap();
        assert_eq!((pre_snap.x, pre_snap.y), (180, 200));
    }

    #[test]
    fn output_shift_moves_fullscreen_restore_geometry() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 800, 600));
        {
            let output = Rc::downgrade(&ctx.outputs[&1]);
            let mut w = ctx.windows[&10].borrow_mut();
            w.fullscreen = super::super::window::FullscreenState::Output(output);
        }

        ctx.pending_output_shifts.push((1, -1920, 0));
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        let pre_fullscreen = w.pre_fullscreen.unwrap();
        assert_eq!((pre_fullscreen.x, pre_fullscreen.y), (80, 100));
    }

    #[test]
    fn removed_fullscreen_output_restores_windowed_geometry() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 3840, 2160)]);
        add_window(&mut ctx, 10, 2, (2100, 100, 800, 600));
        {
            let output = Rc::downgrade(&ctx.outputs[&2]);
            let mut w = ctx.windows[&10].borrow_mut();
            w.fullscreen = super::super::window::FullscreenState::Output(output);
            // River reports the fullscreen size while fullscreen.
            w.update_dimensions(3840, 2160);
        }

        ctx.destroy_output(2);
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert!(matches!(
            w.fullscreen,
            super::super::window::FullscreenState::None
        ));
        assert_eq!(w.proposed_dimensions(), (800, 600));
        let pre_fullscreen = w.pre_fullscreen.unwrap();
        assert_eq!((pre_fullscreen.width, pre_fullscreen.height), (800, 600));
        assert_eq!((w.x, w.y), (90, 50));
    }

    #[test]
    fn losing_the_last_output_minimizes_no_window() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080)]);
        ctx.startup_unminimize_done = true;
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 11, 1, (300, 200, 400, 300));
        ctx.windows[&11].borrow_mut().hidden = true;

        ctx.destroy_output(1);
        ctx.handle_manage_start();
        ctx.handle_render_start();
        assert!(!ctx.windows[&10].borrow().hidden);
        assert!(ctx.windows[&11].borrow().hidden);

        // The monitor is back: the window is on it, still not minimized.
        let mut output = Output::new(2);
        output.update_position(0, 0);
        output.update_dimensions(1920, 1080);
        ctx.outputs.insert(2, Rc::new(RefCell::new(output)));
        ctx.handle_manage_start();
        ctx.handle_render_start();
        let w = ctx.windows[&10].borrow();
        assert!(!w.hidden);
        assert_eq!((w.x, w.y), (100, 100));
        let on = w
            .output
            .as_ref()
            .and_then(|o| o.upgrade())
            .map(|o| o.borrow().id);
        assert_eq!(on, Some(2));
        assert!(ctx.windows[&11].borrow().hidden);
    }

    #[test]
    fn removed_output_exits_fullscreen_of_window_anchored_elsewhere() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 3840, 2160)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        {
            let output = Rc::downgrade(&ctx.outputs[&2]);
            let mut w = ctx.windows[&10].borrow_mut();
            w.fullscreen = super::super::window::FullscreenState::Output(output);
            w.update_dimensions(3840, 2160);
        }

        ctx.destroy_output(2);
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert!(matches!(
            w.fullscreen,
            super::super::window::FullscreenState::None
        ));
        assert_eq!((w.x, w.y), (100, 100));
        assert_eq!(w.proposed_dimensions(), (800, 600));
    }

    #[test]
    fn primary_output_takes_focus_and_new_windows() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 20, 2, (2000, 100, 800, 600));
        add_window(&mut ctx, 21, 2, (2100, 200, 800, 600));
        ctx.focus(20);
        ctx.focus(21);
        ctx.focus(10);
        ctx.current_output = Some(1);

        ctx.pending_primary_output = Some(2);
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, Some(21));
        assert_eq!(ctx.current_output, Some(2));
        assert_eq!(ctx.current_output_for_new_window(), Some(2));
    }

    #[test]
    fn empty_primary_output_leaves_no_window_focused() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        ctx.focus(10);

        ctx.pending_primary_output = Some(2);
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, None);
        assert_eq!(ctx.current_output_for_new_window(), Some(2));
    }

    #[test]
    fn primary_output_waits_for_unlock() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        ctx.focus(10);
        ctx.session_locked = true;

        ctx.pending_primary_output = Some(2);
        ctx.handle_manage_start();
        assert_eq!(ctx.current_output_for_new_window(), Some(1));

        ctx.handle_session_unlocked();
        ctx.handle_manage_start();
        assert_eq!(ctx.focused_window, None);
        assert_eq!(ctx.current_output_for_new_window(), Some(2));
    }

    #[test]
    fn iconlets_start_on_the_primary_output() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 11, 1, (100, 100, 800, 600));
        make_iconlet(&ctx, 11);
        ctx.focus(10);
        ctx.primary_output = Some(2);

        ctx.handle_window_event(11, super::super::window::WindowEvent::Init);

        assert_eq!(assigned_output(&ctx, 11), Some(2));
        assert_eq!(ctx.preferred_output_for_window_id(11), Some(2));
        assert_eq!(ctx.current_output, Some(1));
        // Other windows still open where the focus is.
        assert_eq!(ctx.preferred_output_for_window_id(10), Some(1));
    }

    #[test]
    fn iconlets_open_where_the_focus_is_without_a_primary_output() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 11, 1, (100, 100, 800, 600));
        make_iconlet(&ctx, 11);
        ctx.focus(10);
        ctx.primary_output = None;

        ctx.handle_window_event(11, super::super::window::WindowEvent::Init);

        assert_eq!(assigned_output(&ctx, 11), Some(1));
    }

    #[test]
    fn iconlets_follow_the_primary_output() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 11, 1, (100, 100, 800, 600));
        make_iconlet(&ctx, 11);
        ctx.hide_window(11);
        ctx.focus(10);

        assert!(ctx.set_primary_output(Some(2)));
        assert!(!ctx.set_primary_output(Some(2)));
        ctx.handle_manage_start();

        assert_eq!(assigned_output(&ctx, 11), Some(2));
        assert!(hidden(&ctx, 11));
        let x = ctx.windows[&11].borrow().x;
        assert!((1920..3840).contains(&x), "x = {x}");
        // Other windows and the focus stay.
        assert_eq!(assigned_output(&ctx, 10), Some(1));
        assert_eq!(ctx.focused_window, Some(10));

        // Without a primary output, iconlets stay where they are.
        assert!(ctx.set_primary_output(None));
        ctx.handle_manage_start();
        assert_eq!(assigned_output(&ctx, 11), Some(2));

        assert!(ctx.set_primary_output(Some(1)));
        ctx.handle_manage_start();
        assert_eq!(assigned_output(&ctx, 11), Some(1));
    }

    fn assigned_output(ctx: &Context, id: WindowId) -> Option<OutputId> {
        let w = ctx.windows[&id].borrow();
        w.output.as_ref()?.upgrade().map(|o| o.borrow().id)
    }

    #[test]
    fn removed_output_is_not_kept_as_last_focused() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        ctx.current_output = Some(1);
        ctx.last_focused_output = Some(2);

        ctx.destroy_output(2);

        assert_eq!(ctx.last_focused_output, Some(1));
        assert_eq!(ctx.current_output_for_new_window(), Some(1));
    }

    #[test]
    fn removed_output_only_reanchors_unplaced_windows() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        let mut window = Window::new(10);
        window.output = Some(Rc::downgrade(&ctx.outputs[&2]));
        ctx.windows.insert(10, Rc::new(RefCell::new(window)));

        ctx.destroy_output(2);
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert!(w.position_undefined);
        let anchor = w.output.as_ref().and_then(|o| o.upgrade()).unwrap();
        assert_eq!(anchor.borrow().id, 1);
    }

    #[test]
    fn removed_current_output_hands_over_to_nearest_output() {
        // Narrow output 1 on the left, removed output 2, output 3 on the right.
        let layout = [
            (1, 0, 0, 1280, 1024),
            (2, 1280, 0, 1920, 1080),
            (3, 3200, 0, 1920, 1080),
        ];
        let mut ctx = context_with_outputs(&layout);
        ctx.current_output = Some(2);
        add_window(&mut ctx, 10, 2, (1380, 100, 800, 600));
        ctx.destroy_output(2);
        ctx.handle_manage_start();
        assert_eq!(ctx.current_output, Some(1));
        let w = ctx.windows[&10].borrow();
        let anchor = w.output.as_ref().and_then(|o| o.upgrade()).unwrap();
        assert_eq!(anchor.borrow().id, 1);
        drop(anchor);
        drop(w);

        // Mirrored: now output 3 is closer.
        let layout = [
            (1, 0, 0, 1920, 1080),
            (2, 1920, 0, 1920, 1080),
            (3, 3840, 0, 1280, 1024),
        ];
        let mut ctx = context_with_outputs(&layout);
        ctx.current_output = Some(2);
        ctx.destroy_output(2);
        assert_eq!(ctx.current_output, Some(3));
    }

    #[test]
    fn orphans_follow_surviving_current_output() {
        let layout = [
            (1, 0, 0, 1920, 1080),
            (2, 1920, 0, 1920, 1080),
            (3, 3840, 0, 1920, 1080),
        ];
        let mut ctx = context_with_outputs(&layout);
        ctx.current_output = Some(3);
        add_window(&mut ctx, 10, 2, (2000, 100, 800, 600));
        ctx.destroy_output(2);
        ctx.handle_manage_start();
        let w = ctx.windows[&10].borrow();
        let anchor = w.output.as_ref().and_then(|o| o.upgrade()).unwrap();
        assert_eq!(anchor.borrow().id, 3);
    }

    #[test]
    fn output_shift_skips_window_under_pointer_operation() {
        let mut ctx = context_with_outputs(&[(1, 1920, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (2000, 100, 800, 600));
        ctx.windows[&10].borrow_mut().start_move(
            std::rc::Weak::new(),
            crate::canoe::window::RestoreAnchor::Top,
        );

        ctx.pending_output_shifts.push((1, -1920, 0));
        ctx.handle_manage_start();

        let mut w = ctx.windows[&10].borrow_mut();
        assert_eq!((w.x, w.y), (2000, 100));
        // The next pointer motion places it relative to where the drag began.
        w.apply_op_delta(10, 0);
        assert_eq!((w.x, w.y), (2010, 100));
    }

    #[test]
    fn removed_output_resnaps_window_exactly() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1280, 1024), (2, 1280, 0, 1920, 1080)]);
        let b = ctx.config.ui.border_width;
        let t = super::super::titlebar::titlebar_height(&ctx.config.ui);
        add_window(
            &mut ctx,
            10,
            2,
            (2240 + b, b + t, 960 - 2 * b, 1080 - 2 * b - t),
        );
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.decoration = Some(WindowDecoration::Ssd);
            w.snap_state = Some(super::super::window::SnapState::Right);
            w.pre_snap = Some(super::super::window::SavedGeometry {
                x: 1480,
                y: 100,
                width: 960,
                height: 540,
            });
        }

        ctx.destroy_output(2);
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (640 + b, b + t));
        assert_eq!(w.proposed_dimensions(), (640 - 2 * b, 1024 - 2 * b - t));
        assert_eq!(w.snap_state, Some(super::super::window::SnapState::Right));
        let pre_snap = w.pre_snap.unwrap();
        assert_eq!(
            (pre_snap.x, pre_snap.y, pre_snap.width, pre_snap.height),
            (133, 95, 640, 512)
        );
    }

    /// Outputs named `name` at (x, y, width, height), with handles that
    /// queue their requests in `requests`.
    fn context_with_named_outputs(
        outputs: &[(OutputId, &str, i32, i32, i32, i32)],
        requests: &crate::wm::Requests,
    ) -> Context {
        let mut ctx = Context::new(true);
        for &(id, name, x, y, width, height) in outputs {
            add_named_output(&mut ctx, id, name, (x, y, width, height), requests);
        }
        ctx.current_output = outputs.first().map(|o| o.0);
        ctx
    }

    fn add_named_output(
        ctx: &mut Context,
        id: OutputId,
        name: &str,
        rect: (i32, i32, i32, i32),
        requests: &crate::wm::Requests,
    ) {
        let mut output = Output::new(id);
        output.name = Some(name.to_string());
        output.rwm_output = Some(OutputHandle::new(100 + id as u64, requests.clone()));
        output.update_position(rect.0, rect.1);
        output.update_dimensions(rect.2, rect.3);
        ctx.outputs.insert(id, Rc::new(RefCell::new(output)));
    }

    fn anchor_of(ctx: &Context, window_id: WindowId) -> Option<OutputId> {
        ctx.windows[&window_id]
            .borrow()
            .output
            .as_ref()
            .and_then(|o| o.upgrade())
            .map(|o| o.borrow().id)
    }

    #[test]
    fn windows_wait_for_their_output_while_locked() {
        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1200),
            (2, "DP-1", 1920, 0, 2560, 1440),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        ctx.startup_unminimize_done = true;
        add_window(&mut ctx, 10, 2, (2100, 100, 800, 600));
        add_window(&mut ctx, 11, 2, (3000, 500, 1200, 800));
        ctx.windows[&11].borrow_mut().snap_state = Some(super::super::window::SnapState::Right);
        ctx.handle_session_locked();

        // The monitor goes to sleep: its windows stay as they are.
        ctx.destroy_output(2);
        ctx.handle_manage_start();
        ctx.handle_render_start();
        for id in [10, 11] {
            let w = ctx.windows[&id].borrow();
            assert!(!w.hidden);
            assert!(w.output.is_none());
        }
        assert_eq!(
            (ctx.windows[&10].borrow().x, ctx.windows[&10].borrow().y),
            (2100, 100)
        );

        // It wakes up, still locked: they still wait.
        add_named_output(&mut ctx, 3, "DP-1", (1920, 0, 2560, 1440), &requests);
        ctx.handle_manage_start();
        assert_eq!(anchor_of(&ctx, 10), None);

        // Unlocked: back on it, where they were.
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();
        assert_eq!(anchor_of(&ctx, 10), Some(3));
        assert_eq!(anchor_of(&ctx, 11), Some(3));
        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y, w.width, w.height), (2100, 100, 800, 600));
        assert_eq!(w.proposed_dimensions(), (0, 0));
        drop(w);
        let snapped = ctx.snapped_geometry(
            11,
            super::super::window::SnapState::Right,
            (1920, 0, 2560, 1440),
        );
        let w = ctx.windows[&11].borrow();
        assert_eq!((w.x, w.y), (snapped.0, snapped.1));
        assert_eq!(w.proposed_dimensions(), (snapped.2, snapped.3));
    }

    #[test]
    fn windows_move_on_at_unlock_if_their_output_stays_away() {
        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1080),
            (2, "DP-1", 1920, 0, 1920, 1080),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        add_window(&mut ctx, 10, 2, (2020, 100, 800, 600));
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        ctx.handle_manage_start();
        assert_eq!(anchor_of(&ctx, 10), None);

        ctx.handle_session_unlocked();
        ctx.handle_manage_start();
        assert_eq!(anchor_of(&ctx, 10), Some(1));
        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (100, 100));
    }

    #[test]
    fn window_returning_to_moved_output_keeps_its_relative_place() {
        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1080),
            (2, "DP-1", 1920, 0, 1920, 1080),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        add_window(&mut ctx, 10, 2, (2020, 100, 800, 600));
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        ctx.handle_manage_start();
        // Back, but on the left this time.
        add_named_output(&mut ctx, 3, "DP-1", (-1920, 0, 1920, 1080), &requests);
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(anchor_of(&ctx, 10), Some(3));
        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (-1820, 100));
    }

    #[test]
    fn windows_find_their_monitor_on_another_connector() {
        let requests = crate::wm::Requests::default();
        let mut ctx = context_with_named_outputs(&[(1, "eDP-1", 0, 0, 1920, 1080)], &requests);
        add_named_output(&mut ctx, 2, "DP-3-1", (1920, 0, 1920, 1080), &requests);
        add_named_output(&mut ctx, 3, "DP-3-2", (3840, 0, 1920, 1080), &requests);
        ctx.outputs[&2].borrow_mut().monitor = Some("Dell U24 A".into());
        ctx.outputs[&3].borrow_mut().monitor = Some("Dell U24 B".into());
        add_window(&mut ctx, 10, 2, (2020, 100, 800, 600));
        add_window(&mut ctx, 11, 3, (3940, 100, 800, 600));
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        ctx.destroy_output(3);
        ctx.handle_manage_start();
        // The dock numbers its connectors the other way round this time.
        add_named_output(&mut ctx, 4, "DP-3-1", (1920, 0, 1920, 1080), &requests);
        add_named_output(&mut ctx, 5, "DP-3-2", (3840, 0, 1920, 1080), &requests);
        ctx.outputs[&4].borrow_mut().monitor = Some("Dell U24 B".into());
        ctx.outputs[&5].borrow_mut().monitor = Some("Dell U24 A".into());
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(anchor_of(&ctx, 10), Some(5));
        assert_eq!(anchor_of(&ctx, 11), Some(4));
        assert_eq!(ctx.windows[&10].borrow().x, 3940);
        assert_eq!(ctx.windows[&11].borrow().x, 2020);
    }

    #[test]
    fn fullscreen_window_is_fullscreen_again_on_its_returning_output() {
        use super::super::window::FullscreenState;

        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1080),
            (2, "DP-1", 1920, 0, 2560, 1440),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        add_window(&mut ctx, 10, 2, (1920, 0, 2560, 1440));
        // Anchored to the panel, fullscreen on the monitor.
        add_window(&mut ctx, 11, 1, (100, 100, 800, 600));
        for id in [10, 11] {
            let output = Rc::downgrade(&ctx.outputs[&2]);
            let mut w = ctx.windows[&id].borrow_mut();
            w.rwm_window = Some(WindowHandle::new(id as u64, requests.clone()));
            w.fullscreen = FullscreenState::Output(output);
            w.pre_fullscreen = Some(super::super::window::SavedGeometry {
                x: 2020,
                y: 100,
                width: 800,
                height: 600,
            });
        }
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        ctx.handle_manage_start();
        add_named_output(&mut ctx, 3, "DP-1", (1920, 0, 2560, 1440), &requests);
        ctx.handle_manage_start();
        requests.drain();
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        let sent = requests.drain();
        for id in [10, 11] {
            let w = ctx.windows[&id].borrow();
            assert!(w.is_fullscreen_on(3), "window {id}");
            assert!(sent.contains(&crate::wm::Request::Fullscreen(id as u64, 103)));
            let saved = w.pre_fullscreen.unwrap();
            assert_eq!((saved.x, saved.y), (2020, 100));
        }
        assert_eq!(anchor_of(&ctx, 10), Some(3));
        assert_eq!(anchor_of(&ctx, 11), Some(1));
    }

    #[test]
    fn output_back_by_unlock_keeps_focus_where_it_was() {
        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1080),
            (2, "DP-1", 1920, 0, 1920, 1080),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        add_window(&mut ctx, 10, 1, (100, 100, 800, 600));
        add_window(&mut ctx, 20, 2, (2020, 100, 800, 600));
        ctx.focus(20);
        ctx.focus(10);
        assert_eq!(ctx.current_output, Some(1));
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        ctx.handle_manage_start();
        // The profile for both makes DP-1 primary again.
        add_named_output(&mut ctx, 3, "DP-1", (1920, 0, 1920, 1080), &requests);
        ctx.pending_primary_output = Some(3);
        ctx.handle_manage_start();
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, Some(10));
        assert_eq!(ctx.current_output, Some(1));
        assert_eq!(anchor_of(&ctx, 20), Some(3));
    }

    #[test]
    fn current_output_back_by_unlock_is_current_again() {
        let requests = crate::wm::Requests::default();
        let layout = [
            (1, "eDP-1", 0, 0, 1920, 1080),
            (2, "DP-1", 1920, 0, 1920, 1080),
        ];
        let mut ctx = context_with_named_outputs(&layout, &requests);
        ctx.current_output = Some(2);
        ctx.last_focused_output = Some(2);
        ctx.handle_session_locked();

        ctx.destroy_output(2);
        assert_eq!(ctx.current_output, Some(1));
        add_named_output(&mut ctx, 3, "DP-1", (1920, 0, 1920, 1080), &requests);
        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(ctx.current_output, Some(3));
        assert_eq!(ctx.current_output_for_new_window(), Some(3));
    }

    #[test]
    fn refit_rect_leaves_windows_that_still_fit_or_never_did() {
        let old = (0, 0, 2560, 1440);
        let new = (0, 0, 1920, 1080);
        // Still fits.
        assert_eq!(
            refit_rect((100, 100, 800, 600), (0, 0, 0, 0), (0, 0), old, new, new),
            None
        );
        // Reached past the old output's edge already.
        assert_eq!(
            refit_rect((2000, 100, 800, 600), (0, 0, 0, 0), (0, 0), old, new, new),
            None
        );
    }

    #[test]
    fn refit_rect_moves_and_shrinks_by_as_little_as_needed() {
        let old = (0, 0, 2560, 1440);
        let new = (0, 0, 1920, 1080);
        let insets = (2, 30, 2, 2);
        // Fits in size, only moved back in.
        assert_eq!(
            refit_rect((1500, 200, 800, 600), insets, (0, 0), old, new, new),
            Some((1118, 200, 800, 600))
        );
        // Too large: shrunk to the area, frame included.
        assert_eq!(
            refit_rect((100, 100, 2400, 1300), insets, (0, 0), old, new, new),
            Some((2, 30, 1916, 1048))
        );
        // Minimum size wins over fitting; pinned to the top-left.
        assert_eq!(
            refit_rect((100, 100, 2400, 1300), insets, (2000, 0), old, new, new),
            Some((2, 30, 2000, 1048))
        );
    }

    #[test]
    fn resized_output_refits_windows() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 2560, 1440)]);
        // Fits before, not after.
        add_window(&mut ctx, 10, 1, (1500, 800, 800, 600));
        // Already reaching past the edge: left alone.
        add_window(&mut ctx, 11, 1, (2200, 100, 800, 600));
        // Maximized: follows the new size.
        add_window(&mut ctx, 12, 1, (0, 0, 2560, 1440));
        {
            let mut w = ctx.windows[&12].borrow_mut();
            w.maximized = true;
            w.snap_state = Some(super::super::window::SnapState::Maximized);
        }

        ctx.outputs[&1].borrow_mut().update_dimensions(1920, 1080);
        ctx.pending_output_resizes.push((1, 2560, 1440));
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (1120, 480));
        drop(w);
        let w = ctx.windows[&11].borrow();
        assert_eq!((w.x, w.y), (2200, 100));
        drop(w);
        let w = ctx.windows[&12].borrow();
        assert_eq!((w.x, w.y), (0, 0));
        assert_eq!(w.proposed_dimensions(), (1920, 1080));
    }

    #[test]
    fn usable_area_change_resnaps_snapped_windows_only() {
        use super::super::window::SnapState;

        let mut ctx = context_with_outputs(&[(1, 0, 0, 2560, 1440)]);
        // Maximized and left-snapped: follow the new area.
        add_window(&mut ctx, 10, 1, (0, 0, 2560, 1440));
        add_window(&mut ctx, 11, 1, (0, 0, 1280, 1440));
        // Free-floating: left alone.
        add_window(&mut ctx, 12, 1, (100, 10, 800, 600));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.maximized = true;
            w.snap_state = Some(SnapState::Maximized);
        }
        ctx.windows[&11].borrow_mut().snap_state = Some(SnapState::Left);

        // A 32px bar appears at the top.
        ctx.outputs[&1]
            .borrow_mut()
            .update_non_exclusive_area(0, 32, 2560, 1408);
        ctx.pending_usable_area_changes.push(1);
        ctx.handle_manage_start();

        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.y), (0, 32));
        assert_eq!(w.proposed_dimensions(), (2560, 1408));
        drop(w);
        let w = ctx.windows[&11].borrow();
        assert_eq!((w.x, w.y), (0, 32));
        assert_eq!(w.proposed_dimensions(), (1280, 1408));
        drop(w);
        let w = ctx.windows[&12].borrow();
        assert_eq!((w.x, w.y), (100, 10));
    }

    #[test]
    fn fit_new_window_moves_or_pins_frame() {
        let area = (0, 0, 1366, 768);
        let insets = (2, 30, 2, 2);
        // Fits where it is.
        assert_eq!(
            fit_new_window((100, 100, 800, 600), insets, area),
            (100, 100, false)
        );
        // Fits, but placed across the bottom-right edge.
        assert_eq!(
            fit_new_window((700, 300, 800, 600), insets, area),
            (564, 166, false)
        );
        // Too large: pinned so the titlebar stays reachable.
        assert_eq!(
            fit_new_window((40, 60, 1920, 1080), insets, area),
            (2, 30, true)
        );
    }

    #[test]
    fn titlebar_is_grabbed_away_from_its_buttons() {
        let ctx = Context::new(false);
        let mut w = Window::new(10);
        w.decoration = Some(WindowDecoration::Ssd);
        w.set_position(100, 100);
        w.update_dimensions(400, 300);
        let titlebar = super::super::titlebar::titlebar_height(&ctx.config.ui);
        let middle = (300, 100 - titlebar / 2);
        assert!(ctx.grabs_titlebar(&w, middle));
        // The close button is at the left end of the titlebar.
        assert!(!ctx.grabs_titlebar(&w, (101, 100 - titlebar / 2)));
        assert!(!ctx.grabs_titlebar(&w, (300, 150)));
        w.decoration = Some(WindowDecoration::Csd);
        assert!(!ctx.grabs_titlebar(&w, middle));
    }

    /// A context with one 1920x1080 output, a seat with the pointer at
    /// `pointer`, and window 10 filling the output.
    fn context_with_window_under(pointer: (i32, i32)) -> Context {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080)]);
        add_window(&mut ctx, 10, 1, (0, 0, 1920, 1080));
        let mut seat = Seat::new(0);
        seat.update_pointer_position(pointer.0, pointer.1);
        seat.window_below_pointer = Some(Rc::downgrade(&ctx.windows[&10]));
        ctx.seats.insert(0, Rc::new(RefCell::new(seat)));
        ctx
    }

    /// The edges window 10 is being resized by, if it is.
    fn resizing_edges(ctx: &Context) -> Option<Edges> {
        match ctx.windows[&10].borrow().operator {
            super::super::window::Operator::Resize { edges, .. } => {
                Some(Edges::from_bits_truncate(edges))
            }
            _ => None,
        }
    }

    #[test]
    fn window_filling_its_output_is_not_resized_from_its_edge() {
        let mut ctx = context_with_window_under((0, 500));
        ctx.handle_window_interaction(0, 10, crate::config::button::LEFT);
        assert_eq!(resizing_edges(&ctx), Some(Edges::Left));

        let mut ctx = context_with_window_under((0, 500));
        ctx.windows[&10].borrow_mut().fullscreen =
            super::super::window::FullscreenState::Output(Rc::downgrade(&ctx.outputs[&1]));
        ctx.handle_window_interaction(0, 10, crate::config::button::LEFT);
        assert_eq!(resizing_edges(&ctx), None);
    }

    #[test]
    fn double_click_on_an_edge_grows_the_window_instead_of_resizing_it() {
        let mut ctx = context_with_window_under((0, 0));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.set_position(100, 100);
            w.update_dimensions(400, 300);
        }
        // On the left edge of the frame.
        let border = ctx.config.ui.border_width;
        ctx.seats[&0]
            .borrow_mut()
            .update_pointer_position(100 - border, 200);

        ctx.handle_window_interaction(0, 10, crate::config::button::LEFT);
        assert_eq!(resizing_edges(&ctx), Some(Edges::Left));
        ctx.windows[&10].borrow_mut().end_operation();

        ctx.handle_window_interaction(0, 10, crate::config::button::LEFT);
        assert_eq!(resizing_edges(&ctx), None);
        let w = ctx.windows[&10].borrow();
        assert_eq!((w.x, w.proposed_dimensions()), (0, (500, 300)));
    }

    #[test]
    fn pointer_resize_grabs_the_corner_of_the_quarter_under_the_pointer() {
        let mut ctx = context_with_window_under((1500, 900));
        ctx.start_pointer_resize(0);
        assert_eq!(resizing_edges(&ctx), Some(Edges::Bottom | Edges::Right));
        assert_eq!(ctx.focused_window, Some(10));

        let mut ctx = context_with_window_under((100, 100));
        ctx.start_pointer_resize(0);
        assert_eq!(resizing_edges(&ctx), Some(Edges::Top | Edges::Left));
    }

    #[test]
    fn double_clicked_edge_grows_window_to_its_output_edge() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1920, 1080), (2, 1920, 0, 1920, 1080)]);
        ctx.outputs[&2]
            .borrow_mut()
            .update_non_exclusive_area(1920, 30, 1920, 1050);
        add_window(&mut ctx, 10, 2, (2100, 200, 400, 300));
        {
            let mut w = ctx.windows[&10].borrow_mut();
            w.decoration = Some(WindowDecoration::Ssd);
            w.snap_state = Some(super::super::window::SnapState::Left);
        }
        let (left, top, right, _) = ctx.frame_insets(&ctx.windows[&10].borrow());

        ctx.grow_to_output_edges(10, Edges::Top | Edges::Right);
        let w = ctx.windows[&10].borrow();
        // The frame reaches from the bar at y = 30 to the right edge of the
        // output, at x = 3840.
        assert_eq!((w.x - left, w.y - top), (2100 - left, 30));
        let (width, height) = w.proposed_dimensions();
        assert_eq!((w.x + width + right, w.y + height), (3840, 500));
        // Grown, it floats at its new size.
        assert_eq!(w.snap_state, None);
    }

    #[test]
    fn oversized_new_window_is_pinned_then_shrunk() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1366, 768)]);
        let mut window = Window::new(10);
        window.output = Some(Rc::downgrade(&ctx.outputs[&1]));
        window.decoration = Some(WindowDecoration::Ssd);
        window.min_width = 400;
        window.update_dimensions(1920, 1080);
        ctx.windows.insert(10, Rc::new(RefCell::new(window)));
        let (left, top, right, bottom) = ctx.frame_insets(&ctx.windows[&10].borrow());

        ctx.apply_initial_positions();
        {
            let w = ctx.windows[&10].borrow();
            assert_eq!((w.x, w.y), (left, top));
            assert!(w.pending_initial_fit);
        }

        ctx.handle_manage_start();
        let w = ctx.windows[&10].borrow();
        assert!(!w.pending_initial_fit);
        assert_eq!(
            w.proposed_dimensions(),
            (1366 - left - right, 768 - top - bottom)
        );
    }

    #[test]
    fn new_windows_wait_for_their_size_and_cascade_within_the_area() {
        let mut ctx = context_with_outputs(&[(1, 0, 0, 1366, 768)]);
        for id in [10, 11] {
            let mut window = Window::new(id);
            window.output = Some(Rc::downgrade(&ctx.outputs[&1]));
            ctx.windows.insert(id, Rc::new(RefCell::new(window)));
        }

        // No size yet: not placed.
        ctx.apply_initial_positions();
        assert!(ctx.windows[&10].borrow().position_undefined);

        for id in [10, 11] {
            ctx.windows[&id].borrow_mut().update_dimensions(1200, 700);
        }
        ctx.apply_initial_positions();
        // The second cascade slot would reach past the right edge.
        for id in [10, 11] {
            let w = ctx.windows[&id].borrow();
            assert!(!w.position_undefined);
            assert!(!w.pending_initial_fit);
            assert!(w.x >= 0 && w.x + w.width <= 1366, "x = {}", w.x);
            assert!(w.y >= 0 && w.y + w.height <= 768, "y = {}", w.y);
        }
    }

    fn context_with_output_ids(output_ids: &[OutputId]) -> Context {
        let mut ctx = Context::new(true);
        for &id in output_ids {
            ctx.outputs
                .insert(id, Rc::new(RefCell::new(Output::new(id))));
        }
        ctx.current_output = output_ids.first().copied();
        ctx
    }

    /// Adds a window on `output_id` and pushes it to the back of the focus
    /// stack, so windows added later are less recently focused.
    fn add_stacked_window(ctx: &mut Context, id: WindowId, output_id: OutputId, hidden: bool) {
        let mut window = Window::new(id);
        window.output = Some(Rc::downgrade(&ctx.outputs[&output_id]));
        window.hidden = hidden;
        ctx.windows.insert(id, Rc::new(RefCell::new(window)));
        ctx.focus_stack.push(id);
    }

    #[test]
    fn destroying_focused_window_focuses_most_recent_remaining_window() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        add_stacked_window(&mut ctx, 12, 1, false);
        ctx.focus(10);

        ctx.destroy_window(10);

        assert_eq!(ctx.focused_window, Some(11));
        assert_eq!(ctx.focus_stack, vec![11, 12]);
        assert!(!ctx.windows.contains_key(&10));
    }

    #[test]
    fn destroying_focused_window_skips_minimized_windows() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, true);
        add_stacked_window(&mut ctx, 12, 1, false);
        ctx.focus(10);

        ctx.destroy_window(10);

        assert_eq!(ctx.focused_window, Some(12));
    }

    #[test]
    fn destroying_focused_window_prefers_windows_on_the_same_output() {
        let mut ctx = context_with_output_ids(&[1, 2]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 2, false);
        add_stacked_window(&mut ctx, 12, 1, false);
        ctx.focus(10);

        ctx.destroy_window(10);

        assert_eq!(ctx.focused_window, Some(12));
    }

    #[test]
    fn destroying_unfocused_window_keeps_focus() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(11);

        ctx.destroy_window(10);

        assert_eq!(ctx.focused_window, Some(11));
        assert_eq!(ctx.focus_stack, vec![11]);
    }

    #[test]
    fn destroying_last_visible_window_clears_focus() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, true);
        ctx.focus(10);

        ctx.destroy_window(10);

        assert_eq!(ctx.focused_window, None);
        assert_eq!(ctx.focus_stack, vec![11]);
    }

    #[test]
    fn unlocking_restores_focus_to_previously_focused_window() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(11);
        ctx.session_locked = true;

        ctx.handle_session_unlocked();
        assert!(!ctx.session_locked);
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, Some(11));
        assert_eq!(ctx.focus_stack, vec![11, 10]);
        assert!(!ctx.pending_unlock_focus);
    }

    #[test]
    fn unlocking_focuses_next_window_when_previous_was_minimized() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(10);
        ctx.windows[&10].borrow_mut().hidden = true;

        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, Some(11));
    }

    #[test]
    fn unlocking_focuses_most_recent_window_when_nothing_was_focused() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);

        ctx.handle_session_unlocked();
        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, Some(10));
    }

    #[test]
    fn manage_start_without_unlock_leaves_focus_alone() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);

        ctx.handle_manage_start();

        assert_eq!(ctx.focused_window, None);
    }

    #[test]
    fn only_windows_that_cannot_be_asked_or_ask_keep_their_own_decorations() {
        let mut ctx = Context::new(false);
        let decoration = |ctx: &Context, app_id: &str, hint: u32| {
            let mut window = Window::new(1);
            window.app_id = Some(app_id.to_string());
            window.decoration_hint = Some(hint);
            ctx.apply_rules_to_window(&mut window);
            window.decoration
        };

        // 0 only_supports_csd, 1 prefers_csd, 2 prefers_ssd, 3 no_preference
        assert_eq!(decoration(&ctx, "app", 0), Some(WindowDecoration::Csd));
        assert_eq!(decoration(&ctx, "app", 1), Some(WindowDecoration::Csd));
        for hint in 2..=3 {
            assert_eq!(decoration(&ctx, "app", hint), Some(WindowDecoration::Ssd));
        }

        ctx.config.rules.push(rule::Rule {
            app_id: Some(vec!["forced".to_string()]),
            force_ssd: true,
            ..Default::default()
        });
        assert_eq!(decoration(&ctx, "forced", 0), Some(WindowDecoration::Ssd));
        assert_eq!(decoration(&ctx, "forced", 1), Some(WindowDecoration::Ssd));
        assert_eq!(decoration(&ctx, "app", 0), Some(WindowDecoration::Csd));
    }

    #[test]
    fn windows_changing_their_decorations_once_shown_get_them() {
        let ctx = Context::new(false);
        let mut window = Window::new(1);
        window.app_id = Some("app".to_string());
        window.decoration_hint = Some(2);
        ctx.apply_rules_to_window(&mut window);
        assert_eq!(window.decoration, Some(WindowDecoration::Ssd));

        // Hiding its titlebar, say. It's told to keep its size, as some
        // (Chromium) don't take in their new decorations otherwise.
        window.width = 300;
        window.height = 200;
        window.decoration_hint = Some(1);
        ctx.apply_rules_to_window(&mut window);
        assert_eq!(window.decoration, Some(WindowDecoration::Csd));
        assert_eq!(window.proposed_dimensions(), (300, 200));

        // And back, again keeping its size.
        window.width = 320;
        window.decoration_hint = Some(2);
        ctx.apply_rules_to_window(&mut window);
        assert_eq!(window.decoration, Some(WindowDecoration::Ssd));
        assert_eq!(window.proposed_dimensions(), (320, 200));
    }

    #[test]
    fn maximized_windows_getting_decorations_late_make_room_for_them() {
        // GTK commits a toplevel it wants maximized before asking for
        // server-side decorations: it was maximized drawing its own.
        let ctx = Context::new(false);
        let mut window = Window::new(1);
        window.app_id = Some("app".to_string());
        window.decoration_hint = Some(0);
        ctx.apply_rules_to_window(&mut window);
        window.maximized = true;
        window.set_position(0, 0);
        window.propose_dimensions(1536, 864);

        window.decoration_hint = Some(2);
        ctx.apply_rules_to_window(&mut window);
        let (left, top, right, bottom) = ctx.frame_insets(&window);
        assert!(top > 0);
        assert_eq!((window.x, window.y), (left, top));
        assert_eq!(
            window.proposed_dimensions(),
            (1536 - left - right, 864 - top - bottom)
        );
    }

    fn hidden(ctx: &Context, id: WindowId) -> bool {
        ctx.windows[&id].borrow().hidden
    }

    #[test]
    fn show_desktop_minimizes_all_windows_on_all_outputs() {
        let mut ctx = context_with_output_ids(&[1, 2]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 2, false);
        add_stacked_window(&mut ctx, 12, 1, true);
        ctx.focus(11);

        ctx.toggle_show_desktop();

        assert!(hidden(&ctx, 10) && hidden(&ctx, 11) && hidden(&ctx, 12));
        assert_eq!(ctx.focused_window, None);
    }

    #[test]
    fn show_desktop_again_restores_only_the_windows_it_minimized() {
        let mut ctx = context_with_output_ids(&[1, 2]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 2, false);
        add_stacked_window(&mut ctx, 12, 1, true);
        ctx.focus(11);
        ctx.focus(10);

        ctx.toggle_show_desktop();
        ctx.toggle_show_desktop();

        assert!(!hidden(&ctx, 10) && !hidden(&ctx, 11));
        assert!(hidden(&ctx, 12));
        assert_eq!(ctx.focused_window, Some(10));
    }

    #[test]
    fn show_desktop_with_a_window_shown_again_minimizes_it() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(10);

        ctx.toggle_show_desktop();
        ctx.activate_window(11);
        ctx.toggle_show_desktop();
        assert!(hidden(&ctx, 10) && hidden(&ctx, 11));

        // The second press only minimized 11, so only 11 comes back.
        ctx.toggle_show_desktop();
        assert!(hidden(&ctx, 10));
        assert!(!hidden(&ctx, 11));
        assert_eq!(ctx.focused_window, Some(11));
    }

    #[test]
    fn show_desktop_leaves_windows_minimized_again_in_between_alone() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        ctx.focus(10);

        ctx.toggle_show_desktop();
        ctx.activate_window(10);
        ctx.hide_window(10);
        ctx.toggle_show_desktop();

        assert!(hidden(&ctx, 10));
        assert!(!hidden(&ctx, 11));
        assert_eq!(ctx.focused_window, Some(11));
    }

    #[test]
    fn show_desktop_restores_nothing_after_its_windows_closed() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        ctx.focus(10);

        ctx.toggle_show_desktop();
        ctx.destroy_window(10);
        ctx.toggle_show_desktop();

        assert_eq!(ctx.focused_window, None);
        assert!(ctx.show_desktop.is_none());
    }

    // Outputs for the tests below: (id, x, y, width, height).
    fn rects(outputs: &[(OutputId, i32, i32, i32, i32)]) -> Vec<(OutputId, OutputRect)> {
        outputs
            .iter()
            .map(|&(id, x, y, w, h)| (id, (x, y, w, h)))
            .collect()
    }

    fn toward(
        outputs: &[(OutputId, i32, i32, i32, i32)],
        from: OutputId,
        direction: OutputDirection,
    ) -> Option<OutputId> {
        let all = rects(outputs);
        let rect = all.iter().find(|(id, _)| *id == from).unwrap().1;
        let others: Vec<_> = all.into_iter().filter(|(id, _)| *id != from).collect();
        output_toward(rect, &others, direction)
    }

    #[test]
    fn output_toward_goes_to_the_neighbor_without_wrapping_around() {
        // Three outputs in a row, the middle one taller.
        let outputs = [
            (1, 0, 0, 1920, 1080),
            (2, 1920, 0, 2560, 1440),
            (3, 4480, 0, 1920, 1080),
        ];
        assert_eq!(toward(&outputs, 1, OutputDirection::Right), Some(2));
        assert_eq!(toward(&outputs, 2, OutputDirection::Right), Some(3));
        assert_eq!(toward(&outputs, 2, OutputDirection::Left), Some(1));
        // Nothing past the last one.
        assert_eq!(toward(&outputs, 3, OutputDirection::Right), None);
        assert_eq!(toward(&outputs, 1, OutputDirection::Left), None);
        // Nothing above or below.
        assert_eq!(toward(&outputs, 2, OutputDirection::Up), None);
        assert_eq!(toward(&outputs, 2, OutputDirection::Down), None);
    }

    #[test]
    fn output_toward_ignores_outputs_mostly_across() {
        // A laptop below a monitor, a little to the right of its middle.
        let outputs = [(1, 0, 0, 2560, 1440), (2, 1000, 1440, 1920, 1200)];
        assert_eq!(toward(&outputs, 2, OutputDirection::Up), Some(1));
        assert_eq!(toward(&outputs, 1, OutputDirection::Down), Some(2));
        assert_eq!(toward(&outputs, 1, OutputDirection::Right), None);
        assert_eq!(toward(&outputs, 2, OutputDirection::Left), None);
    }

    #[test]
    fn output_toward_prefers_outputs_lined_up() {
        // Two outputs stacked on the right of the first: the lower one
        // lines up with it, the upper one is closer but sits above it.
        let outputs = [
            (1, 0, 1080, 1920, 1080),
            (2, 1920, 0, 1920, 1080),
            (3, 1920, 1080, 1920, 1080),
        ];
        assert_eq!(toward(&outputs, 1, OutputDirection::Right), Some(3));
        assert_eq!(toward(&outputs, 2, OutputDirection::Left), Some(1));
        assert_eq!(toward(&outputs, 3, OutputDirection::Up), Some(2));
    }

    fn two_outputs_with_windows() -> Context {
        let mut ctx = Context::new(true);
        for (id, x) in [(1, 0), (2, 1920)] {
            let mut output = Output::new(id);
            output.update_position(x, 0);
            output.update_dimensions(1920, 1080);
            ctx.outputs.insert(id, Rc::new(RefCell::new(output)));
        }
        // Most recently focused first: 10 on output 1, then 21 and 20 on
        // output 2.
        for (id, output_id, x) in [(10, 1, 100), (21, 2, 2000), (20, 2, 2100)] {
            add_window(&mut ctx, id, output_id, (x, 100, 800, 600));
            ctx.focus_stack.push(id);
        }
        ctx.focus(10);
        ctx
    }

    #[test]
    fn focusing_an_output_focuses_its_last_focused_window() {
        let mut ctx = two_outputs_with_windows();

        ctx.focus_output_toward(OutputDirection::Right, 0);

        assert_eq!(ctx.focused_window, Some(21));
        assert_eq!(ctx.current_output, Some(2));

        ctx.focus_output_toward(OutputDirection::Left, 0);

        assert_eq!(ctx.focused_window, Some(10));
        assert_eq!(ctx.current_output, Some(1));
    }

    #[test]
    fn focusing_an_output_without_visible_windows_clears_focus() {
        let mut ctx = two_outputs_with_windows();
        for id in [20, 21] {
            ctx.windows[&id].borrow_mut().hidden = true;
        }

        ctx.focus_output_toward(OutputDirection::Right, 0);

        assert_eq!(ctx.focused_window, None);
        assert_eq!(ctx.current_output, Some(2));
    }

    #[test]
    fn sending_a_window_uses_the_output_in_that_direction() {
        let mut ctx = two_outputs_with_windows();
        let output_of = |ctx: &Context, id: WindowId| {
            let w = ctx.windows[&id].borrow();
            let output = w.output.as_ref().and_then(|o| o.upgrade());
            (output.map(|o| o.borrow().id), w.x)
        };

        // Nothing above or below.
        ctx.send_to_output(OutputDirection::Up, 0);
        assert_eq!(output_of(&ctx, 10), (Some(1), 100));

        ctx.send_to_output(OutputDirection::Right, 0);
        assert_eq!(output_of(&ctx, 10), (Some(2), 2020));

        // Nothing past the last output.
        ctx.send_to_output(OutputDirection::Right, 0);
        assert_eq!(output_of(&ctx, 10), (Some(2), 2020));

        ctx.send_to_output(OutputDirection::Left, 0);
        assert_eq!(output_of(&ctx, 10), (Some(1), 100));
    }

    #[test]
    fn a_pointer_on_a_sent_window_keeps_its_place_on_it() {
        // Content at (100, 130) 800x600 under a 30px titlebar and no border,
        // moved to the next output and to twice the size.
        let frame = (100, 100, 800, 630);
        let content = (100, 130, 800, 600);
        let after = (2020, 130, 1600, 1200);

        // The middle of the content, and of the titlebar.
        assert_eq!(
            carried_point((500, 430), frame, content, after),
            Some((2820, 730))
        );
        assert_eq!(
            carried_point((500, 115), frame, content, after),
            Some((2820, 115))
        );
        // Off the window.
        assert_eq!(carried_point((50, 430), frame, content, after), None);
        assert_eq!(carried_point((900, 430), frame, content, after), None);
    }

    #[test]
    fn window_list_shows_the_windows_of_its_output_by_default() {
        let mut ctx = two_outputs_with_windows();
        ctx.windows[&20].borrow_mut().hidden = true;
        let ids = |items: Vec<MenuItem>| items.iter().map(|i| i.window_id).collect::<Vec<_>>();

        assert_eq!(ids(ctx.collect_menu_items(2)), vec![21, 20]);
        assert_eq!(ids(ctx.collect_menu_items(1)), vec![10]);

        ctx.config.window_list_scope = crate::config::WindowListScope::All;
        assert_eq!(ids(ctx.collect_menu_items(1)), vec![10, 21, 20]);
    }

    fn make_iconlet(ctx: &Context, id: WindowId) {
        ctx.windows[&id].borrow_mut().iconlet = true;
    }

    #[test]
    fn activating_an_iconlet_tells_its_client_instead_of_showing_it() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, true);
        make_iconlet(&ctx, 11);
        ctx.focus(10);

        ctx.activate_window(11);

        assert!(hidden(&ctx, 11));
        assert_eq!(ctx.focused_window, Some(10));
        assert_eq!(ctx.iconlet_activations, vec![11]);
        // Nothing else shows it either.
        ctx.windows[&11].borrow_mut().show();
        assert!(hidden(&ctx, 11));
    }

    #[test]
    fn picking_an_icon_menu_item_tells_the_client_instead_of_showing_the_window() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 7, 1, true);
        let mut menu = super::super::menu::tests::icon_menu(&[
            IconMenuEntry::Separator,
            IconMenuEntry::Item {
                id: 42,
                label: "Do it".into(),
                mark: MenuMark::None,
                disabled: false,
            },
        ]);
        menu.hovered = Some(1);
        ctx.window_menu = Some(menu);
        ctx.window_menu_mode = Some(WindowMenuMode::Pointer);
        assert!(ctx.icon_menu_open(7));

        ctx.activate_menu_hovered();

        assert!(ctx.window_menu.is_none());
        assert_eq!(ctx.icon_menu_actions, vec![(7, 42)]);
        assert!(hidden(&ctx, 7));
    }

    #[test]
    fn iconlets_stay_out_of_the_window_menu_and_come_first_among_icons() {
        let mut ctx = context_with_output_ids(&[1]);
        add_stacked_window(&mut ctx, 10, 1, false);
        add_stacked_window(&mut ctx, 11, 1, false);
        add_stacked_window(&mut ctx, 12, 1, true);
        make_iconlet(&ctx, 12);
        ctx.hide_window(10);
        ctx.hide_window(11);
        // Minimized last, but an iconlet.
        ctx.windows[&12].borrow_mut().minimize_seq = 100;

        let menu: Vec<WindowId> = ctx
            .collect_menu_items(1)
            .iter()
            .map(|item| item.window_id)
            .collect();
        assert!(!menu.contains(&12) && menu.contains(&10) && menu.contains(&11));
        let icons: Vec<WindowId> = ctx
            .collect_minimized_icons(1)
            .iter()
            .map(|icon| icon.window_id)
            .collect();
        assert_eq!(icons, vec![12, 10, 11]);
    }
}
