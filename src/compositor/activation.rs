//! xdg-activation: windows come up when the user asked for them, by
//! starting a program or clicking something in one, and blink otherwise.
//!
//! A program asking for its own window to be activated, as a messenger does
//! on every message, only marks it urgent. A token counts as the user's
//! when canoe made it (for a command it started, or an iconlet's
//! activation) or when its client got a key or button press just before
//! making it: a launcher such as fuzzel, a notification clicked, a link
//! opened. A single-instance program started again, such as Bitwarden,
//! passes the launcher's token on to the running instance.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};

use super::{LockState, State};
use crate::canoe;

/// How long a token stays good, and how long after a key or button press
/// its client may still make one for the user.
const ACTIVATION_WINDOW: Duration = Duration::from_secs(10);

/// Marks a token a client made right after the user pressed something in
/// it.
struct UserRequested;

impl State {
    /// A key or button press went to `surface`'s client.
    pub fn note_user_input(&mut self, surface: &WlSurface) {
        let Some(client) = surface.client() else {
            return;
        };
        let now = Instant::now();
        self.recent_input
            .retain(|_, at| now.duration_since(*at) < ACTIVATION_WINDOW);
        self.recent_input.insert(client.id(), now);
    }

    fn pressed_recently(&self, client: &ClientId) -> bool {
        self.recent_input
            .get(client)
            .is_some_and(|at| at.elapsed() < ACTIVATION_WINDOW)
    }

    /// Run the commands the user started, each with a token for the window
    /// it opens or asks to be brought back.
    pub fn launch_user_commands(&mut self) {
        let launches = std::mem::take(&mut self.context.borrow_mut().launches);
        for argv in launches {
            let token = self
                .xdg_activation_state
                .create_external_token(None)
                .0
                .to_string();
            self.context.borrow().spawn_with_token(&argv, Some(&token));
        }
    }

    /// The program of window `id` wants attention: its titlebar blinks,
    /// and its desktop icon while minimized, until the user focuses it.
    pub(super) fn mark_urgent(&mut self, id: canoe::WindowId) {
        {
            let context = self.context.borrow();
            if context.focused_window == Some(id) {
                return;
            }
            let Some(window) = context.windows.get(&id) else {
                return;
            };
            let mut w = window.borrow_mut();
            if w.iconlet {
                return;
            }
            w.urgent_since = Some(Instant::now());
            if w.hidden {
                drop(w);
                context.mark_all_desktops_dirty();
            }
        }
        self.schedule_urgent_blink();
        self.schedule_wm();
    }

    /// The program of window `id` no longer wants attention.
    pub(super) fn clear_urgent(&mut self, id: canoe::WindowId) {
        {
            let context = self.context.borrow();
            let Some(window) = context.windows.get(&id) else {
                return;
            };
            let mut w = window.borrow_mut();
            if w.urgent_since.take().is_none() {
                return;
            }
            if w.hidden {
                drop(w);
                context.mark_all_desktops_dirty();
            }
        }
        self.schedule_urgent_blink();
        self.schedule_wm();
    }

    /// Wake up when an urgent window next turns on or off.
    fn schedule_urgent_blink(&mut self) {
        if let Some(timer) = self.urgent_blink.take() {
            self.loop_handle.remove(timer);
        }
        let Some(next) = self.next_urgent_blink() else {
            return;
        };
        self.urgent_blink = self
            .loop_handle
            .insert_source(Timer::from_deadline(next), |_, _, state| {
                state.urgent_blink_tick()
            })
            .ok();
    }

    fn next_urgent_blink(&self) -> Option<Instant> {
        let now = Instant::now();
        self.context
            .borrow()
            .windows
            .values()
            .filter_map(|w| w.borrow().next_urgent_blink(now))
            .min()
    }

    fn urgent_blink_tick(&mut self) -> TimeoutAction {
        {
            let context = self.context.borrow();
            let icons = context.windows.values().any(|w| {
                let w = w.borrow();
                w.hidden && w.urgent_since.is_some()
            });
            if icons {
                context.mark_all_desktops_dirty();
            }
        }
        self.schedule_wm();
        match self.next_urgent_blink() {
            Some(next) => TimeoutAction::ToInstant(next),
            None => {
                self.urgent_blink = None;
                TimeoutAction::Drop
            }
        }
    }
}

impl XdgActivationHandler for State {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        // Tokens nobody used are forgotten after a while.
        self.xdg_activation_state
            .retain_tokens(|_, data| data.timestamp.elapsed() < ACTIVATION_WINDOW);
        if data
            .client_id
            .as_ref()
            .is_some_and(|client| self.pressed_recently(client))
        {
            data.user_data.insert_if_missing(|| UserRequested);
        }
        true
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // A token is good once: one a launched program left in its
        // environment doesn't bring windows up later.
        self.xdg_activation_state.remove_token(&token);
        let Some(id) = self.window_for_surface(&surface).map(|w| w.id) else {
            return;
        };
        let users =
            token_data.client_id.is_none() || token_data.user_data.get::<UserRequested>().is_some();
        if !users || token_data.timestamp.elapsed() >= ACTIVATION_WINDOW {
            self.mark_urgent(id);
            return;
        }
        {
            let mut context = self.context.borrow_mut();
            let Some((hidden, iconlet)) = context.windows.get(&id).map(|w| {
                let w = w.borrow();
                (w.hidden, w.iconlet)
            }) else {
                return;
            };
            if !hidden {
                context.focus(id);
            } else if !iconlet && self.lock_state == LockState::Unlocked {
                // A minimized window comes back, as from its icon, e.g. when
                // a single-instance app is started again. Iconlets stay
                // minimized, and nothing comes up in front of the lock screen.
                context.activate_window(id);
            } else {
                return;
            }
        }
        self.schedule_wm();
    }
}
