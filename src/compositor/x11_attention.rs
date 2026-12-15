//! X11 programs asking for attention with `_NET_WM_STATE_DEMANDS_ATTENTION`,
//! as Chromium and Electron do to flash a window. Their windows blink, as
//! Wayland ones that ask to be activated without the user asking do.
//!
//! Smithay's window manager drops such requests, so canoe listens for them
//! through a connection of its own: a program sends them to the root
//! window for whoever selected substructure events on it. On a thread of
//! its own, so a busy Xwayland doesn't hold up the compositor.

use smithay::reexports::calloop::channel::{self, Event};
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::x11rb::connection::Connection;
use smithay::reexports::x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt, EventMask,
};
use smithay::reexports::x11rb::protocol::Event as XEvent;
use smithay::reexports::x11rb::rust_connection::RustConnection;

use super::State;

/// What a `_NET_WM_STATE` request does with a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateAction {
    Remove,
    Add,
    Toggle,
}

/// Start listening to the X11 programs on display `display_number`.
pub fn start(display_number: u32, handle: &LoopHandle<'static, State>) {
    let (requests, received) = channel::channel::<(u32, StateAction)>();
    let inserted = handle.insert_source(received, |event, _, state| {
        if let Event::Msg((window, action)) = event {
            state.x11_demands_attention(window, action);
        }
    });
    if let Err(err) = inserted {
        eprintln!("canoe: X11 programs can't ask for attention: {err}");
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("xwayland-attention".into())
        .spawn(move || {
            if let Err(err) = listen(display_number, &requests) {
                eprintln!("canoe: X11 programs can't ask for attention: {err}");
            }
        });
    if let Err(err) = spawned {
        eprintln!("canoe: X11 programs can't ask for attention: {err}");
    }
}

/// Until Xwayland or the compositor goes away, pass on the requests to add,
/// remove or toggle `_NET_WM_STATE_DEMANDS_ATTENTION`.
fn listen(
    display_number: u32,
    requests: &channel::Sender<(u32, StateAction)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = RustConnection::connect(Some(&format!(":{display_number}")))?;
    let intern = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    };
    let net_wm_state = intern("_NET_WM_STATE")?;
    let demands_attention = intern("_NET_WM_STATE_DEMANDS_ATTENTION")?;
    let root = conn.setup().roots[screen].root;
    let mask = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    conn.change_window_attributes(root, &mask)?.check()?;
    loop {
        let XEvent::ClientMessage(msg) = conn.wait_for_event()? else {
            continue;
        };
        if msg.type_ != net_wm_state || msg.format != 32 {
            continue;
        }
        let data = msg.data.as_data32();
        if data[1] != demands_attention && data[2] != demands_attention {
            continue;
        }
        let action = match data[0] {
            0 => StateAction::Remove,
            1 => StateAction::Add,
            2 => StateAction::Toggle,
            _ => continue,
        };
        if requests.send((msg.window, action)).is_err() {
            return Ok(());
        }
    }
}
