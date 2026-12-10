//! Commands for the running canoe from the command line (`canoe reload`,
//! ...), which arrive over the socket in [`crate::ipc`]. Each one is
//! answered with what to print, or with what went wrong.

use std::sync::atomic::Ordering;

use super::protocols::primary_output::PrimaryOutputHandler;
use super::{LockState, State};

/// A command, as understood from its arguments.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Version,
    Reload,
    Lock,
    Quit,
    Outputs,
    PrimaryOutput,
    SetPrimaryOutput(String),
}

/// Understand the arguments `args` (e.g. `["outputs", "primary", "eDP-1"]`).
fn parse(args: &[String]) -> Result<Command, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["version"] => Ok(Command::Version),
        ["reload"] => Ok(Command::Reload),
        ["lock"] => Ok(Command::Lock),
        ["quit"] => Ok(Command::Quit),
        ["outputs"] | ["outputs", "list"] => Ok(Command::Outputs),
        ["outputs", "primary"] => Ok(Command::PrimaryOutput),
        ["outputs", "primary", name] => Ok(Command::SetPrimaryOutput(name.to_string())),
        [] => Err("no command given; see `canoe --help`".to_string()),
        _ => Err(format!(
            "unknown command `{}`; see `canoe --help`",
            args.join(" ")
        )),
    }
}

/// Run the command `args` (e.g. `["outputs", "primary", "eDP-1"]`).
pub fn run(state: &mut State, args: &[String]) -> Result<String, String> {
    match parse(args)? {
        Command::Version => Ok(format!("canoe {}", env!("CARGO_PKG_VERSION"))),
        Command::Reload => reload(state),
        Command::Lock => lock(state),
        Command::Quit => {
            // The answer goes out before the loop gets to stop.
            state.loop_signal.stop();
            Ok(String::new())
        }
        Command::Outputs => Ok(state.describe_outputs()),
        Command::PrimaryOutput => state
            .primary_output_state
            .primary()
            .map(|name| format!("{name}\n"))
            .ok_or_else(|| "no output is primary".to_string()),
        Command::SetPrimaryOutput(name) => set_primary_output(state, &name),
    }
}

/// Re-read the configuration, unless it has errors: then say what they are
/// and keep the one in use (SIGHUP would fall back to the defaults).
fn reload(state: &mut State) -> Result<String, String> {
    state
        .context
        .borrow()
        .check_config_file()
        .map_err(|e| format!("{e}\nThe configuration in use stays as it is."))?;
    state.reload_config();
    Ok(String::new())
}

fn lock(state: &mut State) -> Result<String, String> {
    if !matches!(state.lock_state, LockState::Unlocked) {
        return Err("the screen is already locked".to_string());
    }
    let context = state.context.borrow();
    context.spawn(&context.config.lock_cmd);
    Ok(String::new())
}

fn set_primary_output(state: &mut State, name: &str) -> Result<String, String> {
    let Some(output) = state.outputs.iter().find(|o| o.output.name() == name) else {
        let names: Vec<String> = state.outputs.iter().map(|o| o.output.name()).collect();
        return Err(format!(
            "there is no output `{name}`; there are: {}",
            names.join(", ")
        ));
    };
    if !output.enabled {
        return Err(format!("{name} is disabled"));
    }
    state.choose_primary_output(Some(name.to_string()));
    Ok(String::new())
}

impl State {
    /// Re-read the configuration file and apply it (SIGHUP, `canoe reload`).
    pub fn reload_config(&mut self) {
        self.context.borrow_mut().reload_config();
        self.apply_keyboard_config();
        self.apply_pointer_config();
        self.apply_sway_emulation();
        self.apply_kwin_emulation();
        self.update_x11_settings();
        self.apply_render_config();
        self.schedule_wm();
    }

    /// Offer explicit sync to programs started from now on, or stop offering
    /// it. Programs that already use it keep it: taking the global away
    /// would disconnect them or leave them waiting on buffers forever.
    fn apply_render_config(&mut self) {
        let on = self.context.borrow().config.render.explicit_sync;
        let was = self.syncobj_offered.swap(on, Ordering::Relaxed);
        if self.syncobj_state.is_some() && on != was {
            if on {
                eprintln!("canoe: explicit sync is turned on for programs started from now on");
            } else {
                eprintln!("canoe: explicit sync is turned off for programs started from now on");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Command, String> {
        let args: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        parse(&args)
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_words(&["version"]), Ok(Command::Version));
        assert_eq!(parse_words(&["reload"]), Ok(Command::Reload));
        assert_eq!(parse_words(&["lock"]), Ok(Command::Lock));
        assert_eq!(parse_words(&["quit"]), Ok(Command::Quit));
        assert_eq!(parse_words(&["outputs"]), Ok(Command::Outputs));
        assert_eq!(parse_words(&["outputs", "list"]), Ok(Command::Outputs));
        assert_eq!(
            parse_words(&["outputs", "primary"]),
            Ok(Command::PrimaryOutput)
        );
        assert_eq!(
            parse_words(&["outputs", "primary", "eDP-1"]),
            Ok(Command::SetPrimaryOutput("eDP-1".to_string()))
        );
        // Not the primary output's name: no output has an empty one.
        assert_eq!(
            parse_words(&["outputs", "primary", ""]),
            Ok(Command::SetPrimaryOutput(String::new()))
        );
    }

    #[test]
    fn rejects_unknown_commands() {
        assert_eq!(
            parse_words(&[]),
            Err("no command given; see `canoe --help`".to_string())
        );
        assert_eq!(
            parse_words(&["frobnicate", "now"]),
            Err("unknown command `frobnicate now`; see `canoe --help`".to_string())
        );
        // Extra arguments aren't ignored.
        assert!(parse_words(&["reload", "now"]).is_err());
        assert!(parse_words(&["outputs", "list", "all"]).is_err());
        assert!(parse_words(&["outputs", "primary", "DP-1", "DP-2"]).is_err());
        assert!(parse_words(&["outputs", "secondary"]).is_err());
    }
}
