//! Canoe's part in its login session, through systemd-logind.
//!
//! Canoe tells logind when the session is idle (`IdleHint`), see
//! [`super::idle`]. With that, `loginctl show-session` reports it, and
//! logind's `IdleAction` (in logind.conf) can e.g. suspend the computer
//! once all sessions have been idle for `IdleActionSec`.
//!
//! The session is the one named by `XDG_SESSION_ID`, the one libseat took
//! the seat for. Without it, or if logind doesn't know it, logind picks the
//! caller's session, or the user's graphical one ("auto").
//!
//! The bus connection brings zbus's executor thread, as the KWin emulation's
//! does, and everything on the bus happens there: calls are spawned onto it
//! and never awaited by the event loop, and answers come back to the event
//! loop through a channel.

use smithay::reexports::calloop::channel::{self, Channel, Event, Sender};
use smithay::reexports::calloop::LoopHandle;
use zbus::zvariant::OwnedObjectPath;

use super::State;

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// The connection to logind.
pub struct Logind {
    connection: zbus::Connection,
    /// The session's object, once logind told it.
    session: Option<OwnedObjectPath>,
    /// Whether the session is idle, as logind should say.
    idle: bool,
    /// What logind was last told.
    told_idle: Option<bool>,
}

impl Logind {
    /// Connect to logind and look up canoe's session.
    fn start(handle: &LoopHandle<'static, State>, idle: bool) -> Result<Self, String> {
        let connection = zbus::blocking::Connection::system()
            .map_err(|e| format!("can't connect to the system bus: {e}"))?
            .into_inner();
        let (sender, receiver): (Sender<OwnedObjectPath>, Channel<OwnedObjectPath>) =
            channel::channel();
        handle
            .insert_source(receiver, |event, _, state| {
                if let Event::Msg(session) = event {
                    state.logind_session_found(session);
                }
            })
            .map_err(|e| e.to_string())?;

        let id = std::env::var("XDG_SESSION_ID")
            .ok()
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| "auto".to_string());
        let task = find_session(connection.clone(), id, sender);
        connection
            .executor()
            .spawn(task, "canoe logind session")
            .detach();

        Ok(Logind {
            connection,
            session: None,
            idle,
            told_idle: None,
        })
    }

    /// Tell logind what changed of the session since it was last told.
    fn update(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.told_idle != Some(self.idle) {
            self.told_idle = Some(self.idle);
            self.call(session, SESSION, "SetIdleHint", self.idle);
        }
    }

    /// Call `method` without waiting for the answer.
    fn call(
        &self,
        path: OwnedObjectPath,
        interface: &'static str,
        method: &'static str,
        arg: bool,
    ) {
        let connection = self.connection.clone();
        let task = async move {
            let reply = connection
                .call_method(Some(LOGIND), &path, Some(interface), method, &(arg,))
                .await;
            if let Err(e) = reply {
                eprintln!("canoe: logind {method}({arg}) failed: {e}");
            }
        };
        self.connection.executor().spawn(task, method).detach();
    }
}

/// Ask logind for the object of the session `id`, or of the "auto" one if
/// it doesn't know that, e.g. as `XDG_SESSION_ID` was left over from an
/// earlier session, and pass it on.
async fn find_session(connection: zbus::Connection, id: String, sender: Sender<OwnedObjectPath>) {
    let mut ids = vec![id];
    if ids[0] != "auto" {
        ids.push("auto".to_string());
    }
    for id in ids {
        let reply = connection
            .call_method(
                Some(LOGIND),
                MANAGER_PATH,
                Some(MANAGER),
                "GetSession",
                &(id.as_str(),),
            )
            .await;
        match reply.and_then(|r| r.body().deserialize::<OwnedObjectPath>()) {
            Ok(session) => {
                let _ = sender.send(session);
                return;
            }
            Err(e) => eprintln!("canoe: logind doesn't know session {id}: {e}"),
        }
    }
}

impl State {
    /// Connect to logind, if not connected yet.
    pub fn start_logind(&mut self) {
        if self.logind.is_some() {
            return;
        }
        match Logind::start(&self.loop_handle, self.idle.is_idle()) {
            Ok(logind) => self.logind = Some(logind),
            Err(e) => eprintln!("canoe: logind unavailable: {e}"),
        }
    }

    fn logind_session_found(&mut self, session: OwnedObjectPath) {
        if let Some(logind) = self.logind.as_mut() {
            logind.session = Some(session);
            logind.update();
        }
    }

    /// The session went idle or stopped being idle: tell logind.
    pub fn logind_idle(&mut self, idle: bool) {
        if let Some(logind) = self.logind.as_mut() {
            logind.idle = idle;
            logind.update();
        }
    }
}
