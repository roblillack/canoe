//! Window management

#![allow(dead_code)]

use super::titlebar::TitlebarButton;
use super::Rect;
use super::WindowShadow;
use crate::config::WindowDecoration;
use crate::wm::{Capabilities, Edges, NodeHandle, OutputHandle, WindowHandle};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long an urgent window blinks: its titlebar, and its desktop icon
/// while minimized, which stays lit afterwards.
pub const URGENT_BLINK: Duration = Duration::from_secs(5);
/// How long each blink is lit, and dark.
pub const URGENT_BLINK_HALF: Duration = Duration::from_millis(500);

/// Window identifier
pub type WindowId = usize;

/// Fullscreen state
#[derive(Debug, Clone)]
pub enum FullscreenState {
    None,
    /// Fullscreen within window bounds
    Window,
    /// Fullscreen on a specific output
    Output(Weak<RefCell<super::Output>>),
}

/// Window snap state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapState {
    Left,
    Right,
    Maximized,
}

impl SnapState {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Maximized => Self::Maximized,
        }
    }
}

/// Window clip state
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipState {
    #[default]
    Unknown,
    Normal,
    Clipped,
}

/// Saved geometry for restoring after maximize
#[derive(Debug, Clone, Copy)]
pub struct SavedGeometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where a maximized or snapped window that is being moved ends up when the
/// move restores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreAnchor {
    /// The window keeps its top edge: moves by the titlebar
    Top,
    /// The pointer stays at the same spot in the window, vertically too:
    /// moves by Super+drag
    Pointer,
}

/// Operator state for move/resize operations
#[derive(Debug, Clone, Default)]
pub enum Operator {
    #[default]
    None,
    Move {
        start_x: i32,
        start_y: i32,
        seat: Option<Weak<RefCell<super::Seat>>>,
        /// The window is maximized or snapped and gets restored once the
        /// pointer moves, not on the press, so that a click alone leaves it
        /// be and a double-click on the titlebar can unmaximize it.
        restore: Option<RestoreAnchor>,
        /// The delta last applied to the window, after edge resistance.
        applied: (i32, i32),
    },
    Resize {
        start_x: i32,
        start_y: i32,
        start_width: i32,
        start_height: i32,
        edges: u32,
        seat: Option<Weak<RefCell<super::Seat>>>,
        /// The delta last applied to the window, after edge resistance.
        applied: (i32, i32),
    },
}

/// Window event types
#[derive(Debug, Clone)]
pub enum WindowEvent {
    Init,
    Close,
    Fullscreen(Option<Weak<RefCell<super::Output>>>),
    Unfullscreen,
    Maximize,
    Unmaximize,
    Minimize,
    Move(Weak<RefCell<super::Seat>>),
    Resize(Weak<RefCell<super::Seat>>, u32), // seat, edges
}

/// A managed window
pub struct Window {
    /// Unique window ID
    pub id: WindowId,
    /// The compositor's window
    pub rwm_window: Option<WindowHandle>,
    /// The window's place in the compositor's layout and rendering order
    pub rwm_node: Option<NodeHandle>,

    /// Associated output
    pub output: Option<Weak<RefCell<super::Output>>>,
    /// Process ID
    pub pid: i32,
    /// Application ID
    pub app_id: Option<String>,
    /// Window title
    pub title: Option<String>,
    /// The icon the client set for this window (xdg-toplevel-icon), if any
    pub client_icon: Option<Arc<super::ClientIcon>>,
    /// `client_icon` drawn at a size in pixels; cleared when it changes
    pub client_icon_pixmap: Option<(i32, Option<Rc<resvg::tiny_skia::Pixmap>>)>,
    /// The client asked for the window to be left out of the window menu,
    /// Super+Tab and focus cycling (org_kde_plasma_surface.set_skip_switcher)
    pub skip_switcher: bool,
    /// The client declared the window an iconlet (xx-iconlet-v1): it stays
    /// minimized, its icon is all there is to it
    pub iconlet: bool,
    /// The client draws the window's desktop icon itself (xx-iconlet-v1)
    pub icon_surface: bool,
    /// Compositor-assigned identifier, shared with ext-foreign-toplevel-list-v1
    /// (river_window_v1 version 4 and later)
    pub identifier: Option<String>,
    /// Parent window (if any)
    pub parent: Option<WindowId>,
    /// Swallow top pixels from window content
    pub swallow_top: i32,

    /// Position X
    pub x: i32,
    /// Position Y
    pub y: i32,
    /// Width
    pub width: i32,
    /// Height
    pub height: i32,
    /// Minimum width
    pub min_width: i32,
    /// Minimum height
    pub min_height: i32,
    /// Maximum width hint (0 = no preference)
    pub max_width: i32,
    /// Maximum height hint (0 = no preference)
    pub max_height: i32,

    /// Fullscreen state
    pub fullscreen: FullscreenState,
    /// Maximized state
    pub maximized: bool,
    /// Geometry to restore when exiting fullscreen
    pub pre_fullscreen: Option<SavedGeometry>,
    /// Geometry to restore when unsnapping
    pub pre_snap: Option<SavedGeometry>,
    /// Current snap state
    pub snap_state: Option<SnapState>,
    /// Restore geometry on the next manage sequence after exiting fullscreen
    pub pending_unfullscreen_restore: bool,
    /// Floating state
    pub floating: bool,
    /// Hidden state
    pub hidden: bool,
    /// Sequence number assigned when minimized (for ordering icons)
    pub minimize_seq: u64,
    /// When the program last asked for attention, without the user asking
    /// for the window; until the window is focused.
    pub urgent_since: Option<Instant>,
    /// Clip state
    pub clip_state: ClipState,

    /// Decoration mode
    pub decoration: Option<WindowDecoration>,
    /// Decoration hint from client (None = not received yet)
    pub decoration_hint: Option<u32>,
    /// The client draws beyond its window geometry, as toolkits that
    /// decorate themselves do to cast their own shadow.
    pub draws_outside: bool,

    /// Current operator (move/resize)
    pub operator: Operator,
    /// Pending events queue
    pub unhandled_events: VecDeque<WindowEvent>,
    /// Position is undefined (newly created)
    pub position_undefined: bool,
    /// Placed while larger than its output's usable area; propose a size
    /// that fits in the next manage sequence
    pub pending_initial_fit: bool,
    /// Titlebar for server-side decoration
    pub titlebar: Option<super::Titlebar>,
    /// Shadow decoration surface
    pub shadow: Option<WindowShadow>,
    /// Hovered titlebar button (if any)
    pub titlebar_hovered: Option<TitlebarButton>,
    /// Pressed titlebar button (if any)
    pub titlebar_pressed: Option<TitlebarButton>,
    /// Whether left mouse is currently held on the titlebar surface
    pub titlebar_left_down: bool,

    /// Window needs to be configured (propose_dimensions)
    pub needs_configure: bool,

    /// Proposed dimensions (for sizing)
    proposed_width: i32,
    proposed_height: i32,
}

impl Window {
    /// Create a new window
    pub fn new(id: WindowId) -> Self {
        Self {
            id,
            rwm_window: None,
            rwm_node: None,
            output: None,
            pid: 0,
            app_id: None,
            title: None,
            client_icon: None,
            client_icon_pixmap: None,
            skip_switcher: false,
            iconlet: false,
            icon_surface: false,
            identifier: None,
            parent: None,
            swallow_top: 0,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            min_width: 0,
            min_height: 0,
            max_width: 0,
            max_height: 0,
            fullscreen: FullscreenState::None,
            maximized: false,
            pre_fullscreen: None,
            pre_snap: None,
            snap_state: None,
            pending_unfullscreen_restore: false,
            floating: false,
            hidden: false,
            minimize_seq: 0,
            urgent_since: None,
            clip_state: ClipState::Unknown,
            decoration: None,
            decoration_hint: None,
            draws_outside: false,
            operator: Operator::None,
            unhandled_events: VecDeque::new(),
            position_undefined: true,
            pending_initial_fit: false,
            titlebar: None,
            shadow: None,
            titlebar_hovered: None,
            titlebar_pressed: None,
            titlebar_left_down: false,
            needs_configure: true,
            proposed_width: 0,
            proposed_height: 0,
        }
    }

    /// True when the window is a dialog-like child of another window. We use
    /// the parent relationship as the only available signal, since the River
    /// window-management protocol does not surface xdg-dialog-v1's modal flag.
    pub fn is_dialog(&self) -> bool {
        self.parent.is_some()
    }

    /// Whether an urgent window's titlebar is lit at `now`: it blinks for
    /// [`URGENT_BLINK`], starting lit.
    pub fn urgent_blink_lit(&self, now: Instant) -> bool {
        self.urgent_since.is_some_and(|since| {
            let elapsed = now.saturating_duration_since(since);
            elapsed < URGENT_BLINK
                && (elapsed.as_millis() / URGENT_BLINK_HALF.as_millis()).is_multiple_of(2)
        })
    }

    /// Whether an urgent window's desktop icon is lit at `now`: as its
    /// titlebar while blinking, then for good.
    pub fn urgent_icon_lit(&self, now: Instant) -> bool {
        self.urgent_since
            .is_some_and(|since| now.saturating_duration_since(since) >= URGENT_BLINK)
            || self.urgent_blink_lit(now)
    }

    /// When an urgent window next turns on or off, while it blinks.
    pub fn next_urgent_blink(&self, now: Instant) -> Option<Instant> {
        let since = self.urgent_since?;
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= URGENT_BLINK {
            return None;
        }
        let halves = elapsed.as_millis() / URGENT_BLINK_HALF.as_millis() + 1;
        Some(since + URGENT_BLINK_HALF * halves as u32)
    }

    /// True when the client pinned the window to a fixed size: min == max on
    /// both axes, both nonzero. This is the canonical Wayland signal for a
    /// non-resizable toplevel.
    pub fn is_fixed_size(&self) -> bool {
        self.min_width > 0
            && self.max_width == self.min_width
            && self.min_height > 0
            && self.max_height == self.min_height
    }

    /// True when the window is maximized and pinned to a fixed size, as an
    /// overlay covering the display is: the client takes no other size, so
    /// the user can't snap it, restore it or drag it off its place.
    pub fn is_pinned_maximized(&self) -> bool {
        self.maximized && self.is_fixed_size()
    }

    /// Whether the user may resize this window by dragging its borders.
    pub fn is_resizable(&self) -> bool {
        !self.is_fixed_size()
    }

    /// Whether the user may resize this window now. A window that fills an
    /// output has the output's size, so it can't be resized until it leaves
    /// fullscreen.
    pub fn can_resize(&self) -> bool {
        self.is_resizable() && !self.is_output_fullscreen()
    }

    /// Whether the SSD titlebar should expose a minimize button.
    pub fn has_minimize_button(&self) -> bool {
        !self.is_dialog()
    }

    /// Whether the SSD titlebar should expose a maximize button.
    pub fn has_maximize_button(&self) -> bool {
        !self.is_dialog() && !self.is_fixed_size()
    }

    /// The frame style to render for this window's SSD decoration.
    pub fn frame_style(&self) -> super::titlebar::FrameStyle {
        if self.is_dialog() {
            super::titlebar::FrameStyle::Dialog
        } else if self.is_fixed_size() {
            super::titlebar::FrameStyle::FixedSize
        } else {
            super::titlebar::FrameStyle::Normal
        }
    }

    /// How this window's frame takes up fractional-scale rounding: tiled
    /// windows meet the screen edges and each other exactly; floating ones
    /// keep their border and titlebar a constant size as they move.
    pub fn frame_fit(&self) -> super::titlebar::FrameFit {
        if self.maximized || self.snap_state.is_some() {
            super::titlebar::FrameFit::Tiled
        } else {
            super::titlebar::FrameFit::Floating
        }
    }

    /// The rectangle the window covers on screen, decorations included, in
    /// global logical coordinates: `(x, y, width, height)`.
    pub fn frame_rect(&self, ui: &crate::config::UiConfig) -> (i32, i32, i32, i32) {
        let fullscreen = !matches!(self.fullscreen, FullscreenState::None);
        if fullscreen || self.decoration == Some(WindowDecoration::Csd) {
            return (self.x, self.y, self.width, self.height);
        }
        let border = super::titlebar::border_width(ui, self.frame_style());
        let titlebar = super::titlebar::titlebar_height(ui);
        let swallow_top = self.swallow_top.clamp(0, self.height);
        (
            self.x - border,
            self.y - border - titlebar + swallow_top,
            self.width + border * 2,
            self.height - swallow_top + titlebar + border * 2,
        )
    }

    /// The window's frame after the last step of its current move or
    /// resize, and where a pointer moved by `d` since the operation began
    /// would put it. `None` when there is no operation.
    pub fn operation_frames(
        &self,
        ui: &crate::config::UiConfig,
        d: (i32, i32),
    ) -> Option<(Rect, Rect)> {
        // The size of the decorations on each side: how far the frame
        // reaches past the content.
        let (fx, fy, fw, fh) = self.frame_rect(ui);
        let (left, top) = (self.x - fx, self.y - fy);
        let insets = (left, top, fw - self.width - left, fh - self.height - top);
        let (content, edges, applied) = match self.operator {
            Operator::Move {
                start_x,
                start_y,
                applied,
                ..
            } => (
                (start_x, start_y, self.width, self.height),
                Edges::all(),
                applied,
            ),
            Operator::Resize {
                start_x,
                start_y,
                start_width,
                start_height,
                edges,
                applied,
                ..
            } => (
                (start_x, start_y, start_width, start_height),
                Edges::from_bits_truncate(edges),
                applied,
            ),
            Operator::None => return None,
        };
        let start = Rect::from(content).grow_by(insets);
        Some((start.drag(edges, applied), start.drag(edges, d)))
    }

    /// Check if window is visible on the given output
    pub fn is_visible_on(&self, output: &super::Output) -> bool {
        if self.hidden {
            return false;
        }

        // Check if window has the same output
        if let Some(ref win_output) = self.output {
            if let Some(win_output) = win_output.upgrade() {
                if win_output.borrow().id != output.id {
                    return false;
                }
            }
        }

        true
    }

    /// Propose dimensions for the window
    pub fn propose_dimensions(&mut self, width: i32, height: i32) {
        self.proposed_width = width.max(self.min_width);
        self.proposed_height = height.max(self.min_height);

        // Send to compositor via protocol
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.propose_dimensions(self.proposed_width, self.proposed_height);
        }
    }

    /// Let the window pick its own preferred size.
    ///
    /// Per the river-window-management protocol, proposing (0, 0) means "let
    /// the window decide its own dimensions". River then asks the client (via
    /// an xdg_toplevel configure of 0x0) to choose, and reports the size the
    /// window picks back to us in a `dimensions` event. This is how a client's
    /// preferred/default geometry reaches us — there is no other event that
    /// surfaces it. We must propose *something* for the window to be displayed,
    /// so this is the request to use for the initial configure when we want to
    /// honor the app's own size rather than imposing one.
    ///
    /// Note we deliberately bypass the `propose_dimensions` min-size clamp: the
    /// zeros must reach River verbatim, otherwise a client that advertises a
    /// minimum (e.g. a terminal's 1-cell minimum) would be pinned to that
    /// minimum instead of its preferred size.
    pub fn propose_preferred_dimensions(&mut self) {
        self.proposed_width = 0;
        self.proposed_height = 0;
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.propose_dimensions(0, 0);
        }
    }

    /// The dimensions last proposed to the compositor
    pub fn proposed_dimensions(&self) -> (i32, i32) {
        (self.proposed_width, self.proposed_height)
    }

    /// Recommend that the window keep within the given size when it picks
    /// its own dimensions. Only a hint; ignored by River before version 4.
    pub fn set_dimension_bounds(&self, max_width: i32, max_height: i32) {
        if let Some(ref rwm_window) = self.rwm_window {
            if rwm_window.version() >= 4 {
                rwm_window.set_dimension_bounds(max_width.max(0), max_height.max(0));
            }
        }
    }

    /// Set window position
    pub fn set_position(&mut self, x: i32, y: i32) {
        self.x = x;
        self.y = y;
        self.position_undefined = false;
        if matches!(self.fullscreen, FullscreenState::None) && !self.pending_unfullscreen_restore {
            let saved = self.pre_fullscreen.get_or_insert(SavedGeometry {
                x,
                y,
                width: self.width,
                height: self.height,
            });
            saved.x = x;
            saved.y = y;
        }

        if let Some(ref rwm_node) = self.rwm_node {
            rwm_node.set_position(x, y);
        }
    }

    /// Update the window's position without moving it (called when the
    /// compositor kept an edge in place because the client took another
    /// size than proposed)
    pub fn update_position(&mut self, x: i32, y: i32) {
        self.x = x;
        self.y = y;
        if matches!(self.fullscreen, FullscreenState::None) && !self.pending_unfullscreen_restore {
            if let Some(ref mut saved) = self.pre_fullscreen {
                saved.x = x;
                saved.y = y;
            }
        }
    }

    /// Update window dimensions (called when compositor confirms dimensions)
    pub fn update_dimensions(&mut self, width: i32, height: i32) {
        self.width = width;
        self.height = height;
        if matches!(self.fullscreen, FullscreenState::None) && !self.pending_unfullscreen_restore {
            let saved = self.pre_fullscreen.get_or_insert(SavedGeometry {
                x: self.x,
                y: self.y,
                width,
                height,
            });
            saved.x = self.x;
            saved.y = self.y;
            saved.width = width;
            saved.height = height;
        }
    }

    /// Set the number of pixels to swallow from the top of the window
    pub fn set_swallow_top(&mut self, swallow_top: i32) {
        self.swallow_top = swallow_top.max(0);
    }

    /// Hide the window
    pub fn hide(&mut self) {
        if !self.hidden {
            self.hidden = true;
            if let Some(ref rwm_window) = self.rwm_window {
                rwm_window.hide();
            }
        }
    }

    /// Whether the window stays out of the window menu, Super+Tab and focus
    /// cycling.
    pub fn skips_switcher(&self) -> bool {
        self.skip_switcher || self.iconlet
    }

    /// Show the window, unless it is an iconlet, which stays minimized
    pub fn show(&mut self) {
        if self.hidden && !self.iconlet {
            self.hidden = false;
            if let Some(ref rwm_window) = self.rwm_window {
                rwm_window.show();
            }
            // Force the titlebar to re-render + commit on the next render
            // sequence. Without a fresh commit the decoration surface stays
            // unmapped after rwm_window.show() and no wl_pointer.Enter
            // event fires for it, so titlebar clicks never reach us.
            if let Some(ref mut titlebar) = self.titlebar {
                titlebar.dirty = true;
            }
        }
    }

    /// Request window close
    pub fn close(&self) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.close();
        }
    }

    /// Set window borders
    pub fn set_borders(&self, edges: Edges, width: i32, r: u32, g: u32, b: u32, a: u32) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.set_borders(edges, width, r, g, b, a);
        }
    }

    /// Set window tiled edges
    pub fn set_tiled(&self, edges: Edges) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.set_tiled(edges);
        }
    }

    /// Request fullscreen on output
    pub fn fullscreen_on(&mut self, output: &OutputHandle) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.fullscreen(output);
            rwm_window.inform_fullscreen();
        }
    }

    /// Exit fullscreen
    pub fn exit_fullscreen(&mut self) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.exit_fullscreen();
            rwm_window.inform_not_fullscreen();
        }
        self.fullscreen = FullscreenState::None;
    }

    /// Whether the window is fullscreen on the output with the given id
    /// Fullscreen on an output (as opposed to within the window's frame),
    /// where moving or resizing it makes no sense.
    pub fn is_output_fullscreen(&self) -> bool {
        matches!(self.fullscreen, FullscreenState::Output(_))
    }

    pub fn is_fullscreen_on(&self, output_id: super::OutputId) -> bool {
        match &self.fullscreen {
            FullscreenState::Output(output) => output
                .upgrade()
                .is_some_and(|output| output.borrow().id == output_id),
            _ => false,
        }
    }

    /// River implicitly exits fullscreen when the fullscreen output is
    /// removed (see river_window_v1.fullscreen). Sync our state and tell the
    /// client. Returns whether the window was fullscreen on a removed output;
    /// the caller must then propose a position and dimensions.
    pub fn clear_stale_fullscreen(&mut self) -> bool {
        let FullscreenState::Output(ref output) = self.fullscreen else {
            return false;
        };
        if output.upgrade().is_some() {
            return false;
        }
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.inform_not_fullscreen();
        }
        self.fullscreen = FullscreenState::None;
        self.pending_unfullscreen_restore = false;
        true
    }

    /// Inform window it's maximized
    pub fn inform_maximized(&self) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.inform_maximized();
        }
    }

    /// Inform window it's unmaximized
    pub fn inform_unmaximized(&self) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.inform_unmaximized();
        }
    }

    /// Animate the change of position and size that follows (see
    /// [`crate::wm::WindowHandle::animate_geometry`]).
    pub fn animate_geometry(&self, duration: std::time::Duration) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.animate_geometry(duration);
        }
    }

    /// Animate minimizing the window into its desktop icon, or bringing it
    /// back from there, as it is hidden or shown next (see
    /// [`crate::wm::WindowHandle::animate_iconify`]).
    pub fn animate_iconify(&self, duration: std::time::Duration) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.animate_iconify(duration);
        }
    }

    pub fn clear_maximized_without_restore(&mut self) {
        if self.maximized {
            self.maximized = false;
            self.inform_unmaximized();
        }
    }

    /// Leave the maximized or snapped state for a resize. The window then
    /// floats at the size it is resized to, which is what maximizing it
    /// again saves: the geometry it had before it was maximized is stale.
    pub fn float_for_resize(&mut self) {
        self.clear_maximized_without_restore();
        self.snap_state = None;
        self.pre_snap = None;
        self.floating = true;
    }

    pub fn unmaximize_restore_size_only(&mut self) {
        if self.maximized {
            self.maximized = false;
            self.snap_state = None;
            if let Some(saved) = self.pre_snap.take() {
                self.propose_dimensions(saved.width, saved.height);
            }
            self.inform_unmaximized();
        }
    }

    /// Set decoration mode
    pub fn set_decoration(&self, decoration: WindowDecoration) {
        if let Some(ref rwm_window) = self.rwm_window {
            match decoration {
                WindowDecoration::Csd => rwm_window.use_csd(),
                WindowDecoration::Ssd => rwm_window.use_ssd(),
            }
        }
    }

    /// Inform the client which window-management capabilities are supported.
    /// Only callable inside a manage sequence.
    pub fn set_capabilities(&self, caps: Capabilities) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.set_capabilities(caps);
        }
    }

    /// Set clip box for rendering
    pub fn set_clip_box(&mut self, x: i32, y: i32, width: i32, height: i32) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.set_clip_box(x, y, width, height);
        }
        self.clip_state = if width > 0 && height > 0 {
            ClipState::Clipped
        } else {
            ClipState::Normal
        };
    }

    /// Set clip box for content rendering (excludes decorations)
    pub fn set_content_clip_box(&mut self, x: i32, y: i32, width: i32, height: i32) {
        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.set_content_clip_box(x, y, width, height);
        }
    }

    /// Clear clip box
    pub fn clear_clip_box(&mut self) {
        self.set_clip_box(0, 0, 0, 0);
    }

    /// Place this window's node above another
    pub fn place_above(&self, other: &Window) {
        if let (Some(ref node), Some(ref other_node)) = (&self.rwm_node, &other.rwm_node) {
            node.place_above(other_node);
        }
    }

    /// Place this window's node below another
    pub fn place_below(&self, other: &Window) {
        if let (Some(ref node), Some(ref other_node)) = (&self.rwm_node, &other.rwm_node) {
            node.place_below(other_node);
        }
    }

    /// Place this window at top of render list
    pub fn place_top(&self) {
        if let Some(ref node) = self.rwm_node {
            node.place_top();
        }
    }

    /// Place this window at bottom of render list
    pub fn place_bottom(&self) {
        if let Some(ref node) = self.rwm_node {
            node.place_bottom();
        }
    }

    /// Queue an event for processing during manage phase
    pub fn queue_event(&mut self, event: WindowEvent) {
        self.unhandled_events.push_back(event);
    }

    /// Process queued events
    pub fn handle_events(&mut self) -> Vec<WindowEvent> {
        self.unhandled_events.drain(..).collect()
    }

    /// Start a move operation, which restores a maximized or snapped window
    /// by `anchor` once the pointer moves. A pinned maximized window isn't
    /// restored, and so stays put (see `apply_op_delta`).
    pub fn start_move(&mut self, seat: Weak<RefCell<super::Seat>>, anchor: RestoreAnchor) {
        let restore = (self.maximized || self.snap_state.is_some()) && !self.is_pinned_maximized();
        self.operator = Operator::Move {
            start_x: self.x,
            start_y: self.y,
            seat: Some(seat),
            restore: restore.then_some(anchor),
            applied: (0, 0),
        };
    }

    /// How a move still has to restore the window from maximized or
    /// snapped, if it has to; clears it.
    pub fn take_move_restore(&mut self) -> Option<RestoreAnchor> {
        match &mut self.operator {
            Operator::Move { restore, .. } => restore.take(),
            _ => None,
        }
    }

    /// Start a resize operation
    pub fn start_resize(&mut self, seat: Weak<RefCell<super::Seat>>, edges: u32) {
        self.operator = Operator::Resize {
            start_x: self.x,
            start_y: self.y,
            start_width: self.width,
            start_height: self.height,
            edges,
            seat: Some(seat),
            applied: (0, 0),
        };

        if let Some(ref rwm_window) = self.rwm_window {
            rwm_window.inform_resize_start();
        }
    }

    /// End current operation
    pub fn end_operation(&mut self) {
        if matches!(self.operator, Operator::Resize { .. }) {
            if let Some(ref rwm_window) = self.rwm_window {
                rwm_window.inform_resize_end();
            }
        }
        self.operator = Operator::None;
    }

    /// Apply operation delta
    pub fn apply_op_delta(&mut self, dx: i32, dy: i32) {
        if let Operator::Move { applied, .. } | Operator::Resize { applied, .. } =
            &mut self.operator
        {
            *applied = (dx, dy);
        }
        match &self.operator {
            // Maximized or snapped again while being moved — by a key, or by
            // a client that wants to stay maximized — the window keeps its
            // place. (The restore a move starts with comes before any delta.)
            Operator::Move { .. } if self.maximized || self.snap_state.is_some() => {}
            Operator::Move {
                start_x, start_y, ..
            } => {
                self.set_position(*start_x + dx, *start_y + dy);
            }
            Operator::Resize {
                start_x,
                start_y,
                start_width,
                start_height,
                edges,
                ..
            } => {
                let edges = *edges;
                let mut new_width = *start_width;
                let mut new_height = *start_height;
                let mut new_x = *start_x;
                let mut new_y = *start_y;

                // Apply resize based on edges
                if edges & 4 != 0 {
                    // Left edge
                    new_width = (*start_width - dx).max(self.min_width);
                    new_x = *start_x + (*start_width - new_width);
                }
                if edges & 8 != 0 {
                    // Right edge
                    new_width = (*start_width + dx).max(self.min_width);
                }
                if edges & 1 != 0 {
                    // Top edge
                    new_height = (*start_height - dy).max(self.min_height);
                    new_y = *start_y + (*start_height - new_height);
                }
                if edges & 2 != 0 {
                    // Bottom edge
                    new_height = (*start_height + dy).max(self.min_height);
                }

                if new_x != self.x || new_y != self.y {
                    self.set_position(new_x, new_y);
                }
                self.propose_dimensions(new_width, new_height);
            }
            Operator::None => {}
        }
    }
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Window")
            .field("id", &self.id)
            .field("app_id", &self.app_id)
            .field("title", &self.title)
            .field("x", &self.x)
            .field("y", &self.y)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("floating", &self.floating)
            .field("hidden", &self.hidden)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UiConfig;

    /// A window with server-side decorations at (100, 100), 400x300.
    fn window() -> Window {
        let mut w = Window::new(1);
        w.decoration = Some(WindowDecoration::Ssd);
        w.set_position(100, 100);
        w.width = 400;
        w.height = 300;
        w
    }

    #[test]
    fn a_window_maximized_during_a_move_stays_put() {
        let mut w = Window::new(1);
        w.set_position(100, 100);
        w.start_move(Weak::new(), RestoreAnchor::Pointer);
        w.apply_op_delta(50, 20);
        assert_eq!((w.x, w.y), (150, 120));

        w.maximized = true;
        w.set_position(0, 0);
        w.apply_op_delta(80, 40);
        assert_eq!((w.x, w.y), (0, 0));
    }

    #[test]
    fn an_urgent_window_blinks_then_its_icon_stays_lit() {
        let mut w = Window::new(1);
        let t0 = Instant::now();
        assert!(!w.urgent_blink_lit(t0) && !w.urgent_icon_lit(t0));
        assert_eq!(w.next_urgent_blink(t0), None);

        w.urgent_since = Some(t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        assert!(w.urgent_blink_lit(at(0)) && w.urgent_icon_lit(at(0)));
        assert!(!w.urgent_blink_lit(at(600)) && !w.urgent_icon_lit(at(600)));
        assert!(w.urgent_blink_lit(at(1000)));
        assert_eq!(w.next_urgent_blink(at(0)), Some(at(500)));
        assert_eq!(w.next_urgent_blink(at(1200)), Some(at(1500)));

        let after = t0 + URGENT_BLINK;
        assert!(!w.urgent_blink_lit(after));
        assert!(w.urgent_icon_lit(after));
        assert_eq!(w.next_urgent_blink(after), None);
    }

    #[test]
    fn operation_frames_of_a_move_go_from_the_last_step() {
        let ui = UiConfig::default();
        let mut w = window();
        assert_eq!(w.operation_frames(&ui, (0, 0)), None);

        let start = Rect::from(w.frame_rect(&ui));
        w.start_move(Weak::new(), RestoreAnchor::Pointer);
        w.apply_op_delta(50, 20);
        assert_eq!(
            w.operation_frames(&ui, (60, 30)),
            Some((start.translate(50, 20), start.translate(60, 30)))
        );
    }

    #[test]
    fn operation_frames_of_a_resize_drag_the_grabbed_edges() {
        let ui = UiConfig::default();
        let mut w = window();
        let start = Rect::from(w.frame_rect(&ui));
        w.start_resize(Weak::new(), Edges::Right.bits());
        assert_eq!(
            w.operation_frames(&ui, (10, 5)),
            Some((start, start.drag(Edges::Right, (10, 5))))
        );
    }
}
