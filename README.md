# Canoe 🛶 - Stacking Wayland Compositor

![Canoe screenshot](./assets/canoe-screenshot-1.png)

A stacking Wayland compositor and window manager, written in Rust on top of
[Smithay](https://github.com/Smithay/smithay).

## Features

- Stacking window management
- Server-side decorations with classic window borders & titlebars, for every
  app that leaves its decorations to the window manager (apps that only draw
  their own, like libadwaita's, keep them; so do apps that ask to, like
  Chromium without the system titlebar)
- Two styles for frames, menus and desktop icons: Windows 3.x (the default)
  and the Motif window manager's
- Titlebar/edge window movement and resizing (Super+Drag anywhere)
- Multihead support (focus/send windows across outputs, windows follow
  output layout and resolution changes, and move off unplugged outputs)
- New windows open fully on screen; apps that ask for more room than the
  screen has are shrunk to fit, as far as their minimum size allows
- Window switcher (keyboard cycle + desktop right-click menu)
- Window focus follows click
- Minimized windows shown as icons on the desktop (can be disabled)
- Optional forcing server-side decorations via per-window rules
- Optional "swallowing" of client-side decoration via per-window rules
- Screen sharing of whole screens or individual windows, picked by clicking them
- Shaped text with font fallback and color emoji in titles, menus and icon labels

## Installation

```bash
cargo install canoe
```

## Running

From a text console (VT), with seatd or systemd-logind managing the seat:

```bash
canoe
```

Inside a running Wayland or X11 session, `canoe` opens a window instead
(`--backend winit`; built with the default `winit` feature), which is handy
for trying it out. `--backend headless` runs without any monitor, for
automated tests (see `tools/e2e`).

X11 programs run through Xwayland, which Canoe starts if it is installed
(programs it launches find it through `DISPLAY`); `--no-xwayland` turns that
off. An X11 window's app id, as window rules match it, is its `WM_CLASS`
class (e.g. `XTerm`).

To start Canoe from a display manager (GDM, SDDM, LightDM, greetd with
tuigreet, …), install the session file and the portal configurations:

```bash
sudo install -Dm644 contrib/canoe.desktop /usr/share/wayland-sessions/canoe.desktop
sudo install -Dm644 contrib/canoe-portals.conf /usr/share/xdg-desktop-portal/canoe-portals.conf
sudo install -Dm644 contrib/xdg-desktop-portal-wlr/canoe /etc/xdg/xdg-desktop-portal-wlr/canoe
```

The session sets `XDG_CURRENT_DESKTOP` to `canoe`; `canoe-portals.conf` picks
the portal backends for that desktop, and `xdg-desktop-portal-wlr/canoe` makes
Canoe the screen-sharing chooser in it (see [Screen Sharing](#screen-sharing)).

The display manager looks up `canoe` in its own `PATH`, which does not include
your home directory, so changes in `~/.profile` or `~/.config/environment.d/`
don't help. If `canoe` lives in your home directory (e.g. after
`cargo install`), link it somewhere on the system `PATH`:

```bash
sudo ln -s ~/.cargo/bin/canoe /usr/local/bin/
```

## Building From Source

```bash
cargo build --release
```


## Keyboard Shortcuts

| Shortcut | Action |
|----------|--------|
| `Super+Shift+Return` | Open terminal (foot) |
| `Super+Space` | Open application launcher (fuzzel) |
| `Super+l` | Lock the screen (swaylock) |
| Volume, mute and mic mute keys | Change the volume, mute (wpctl) |
| Brightness keys | Change the screen brightness (brightnessctl) |
| Play, next and previous keys | Control media players (playerctl) |
| `Super+w` | Close focused window |
| `Super+Tab` | Focus next window |
| `Super+Shift+Tab` | Focus previous window |
| ``Super+` `` | Focus next window of the same application |
| `Super+Enter` | Toggle fullscreen |
| `Super+Down` | Unfullscreen/unmaximize, otherwise minimize focused window |
| `Super+Up` | Maximize focused window |
| `Super+h` | Minimize focused window |
| `Super+m` | Minimize focused window |
| `Super+d` | Minimize all windows; press again to bring them back |
| `Super+Left` | Snap focused window to left half; restore if snapped right |
| `Super+Right` | Snap focused window to right half; restore if snapped left |
| `Super+Shift+Arrow` | Focus the output in that direction |
| `Super+Alt+Arrow` | Send focused window (or selected icon) to the output in that direction |

Minimizing the focused window with `Super+Down`, `Super+h` or `Super+m`
selects its desktop icon for as long as `Super` stays pressed, so
`Super+Up` brings the window right back and `Super+Alt+Arrow` sends the icon
to another output. Releasing `Super` focuses the next window. A clicked
desktop icon stays selected and has the keyboard:

| Shortcut | Action |
|----------|--------|
| `Arrow`, `Tab`, `Shift+Tab` | Select the icon next to it |
| `Super+Up`, `Return` | Bring the selected icon's window back |
| `Super+Alt+Arrow` | Send the selected icon to the output in that direction |
| `Escape` | Deselect the icon and focus the last window again |

The other shortcuts keep working while an icon is selected.

## Mouse Actions

| Action | Result |
|--------|--------|
| Click on window | Focus window |
| Drag titlebar | Move window |
| Double-click titlebar | Maximize/restore window |
| Drag window edges | Resize window |
| `Super+Left Drag` | Move window (anywhere) |
| `Super+Right Drag` | Resize window (anywhere) |

While you move or resize a window, its edges stop at the edges of the screen
until you drag them 20 pixels further. They only stop as they leave a monitor
or go under a bar, so a window moved from one monitor to another stops at the
edge of the one it leaves.
The `edge_resistance` setting controls the amount of resistance, or turns it off.

```toml
edge_resistance = 40  # logical pixels
edge_resistance = 0   # off
```

## Multiple Outputs

Windows belong to the output they were opened or last moved on, and keep
their place on it when the output layout changes:

- When an output moves, e.g. because one next to it was unplugged or
  rearranged with a tool like `wdisplays` or `kanshi`, its windows move with it.
- When an output is unplugged, its windows move to the output you are working
  on, or to the nearest remaining one if you were working on the unplugged
  output. They keep their relative position and are shrunk only if they don't
  fit. Snapped and maximized windows are snapped the same way on their new
  output, and fullscreen windows go back to their windowed size.
- When an output's resolution or scale changes, snapped and maximized windows
  follow the new size. Windows that fit on the output before but are now cut
  off are moved back onto it, and shrunk if needed and their minimum size
  allows. Windows you placed partly off-screen yourself stay where they are.

Sending a window to another output with `Super+Alt+Arrow` works the same way.

`Super+Shift+Arrow` moves to the output in that direction: the window you last
used there gets the focus, or none if it shows no windows, and the pointer jumps
to the middle of the output. `Super+Alt+Arrow` sends the focused window to the
output in that direction, and the pointer along: it stays on the same spot of
the window, or goes to the middle of the output if it wasn't on it. Neither
wraps around past the last output.

`Super+Tab`, ``Super+` `` and the window menu of the desktop list the windows
on the output they open on. To list the windows on every output instead, set:

```toml
window_list_scope = "all"
```

### Remembered layouts and the primary output

Canoe remembers how the outputs are set up for each combination of connected
monitors, and sets them up that way again when that combination comes back,
e.g. when you dock your laptop. Set them up once with any tool that speaks
wlr-output-management, such as `wdisplays` or `wlr-randr`: which outputs are
on, their modes, positions, scales and transforms are saved as they are
applied. kanshi isn't needed, though it still works: whatever it applies is
remembered just the same.

Monitors are recognized by make, model and serial number, so a layout follows
a monitor to another port. Two identical monitors without serial numbers are
told apart by their ports.

A monitor that goes away and comes back, e.g. turned off and on with its
power button, which many monitors make look like unplugging, comes back in
the mode it had, rather than its preferred one. Failing that, it gets its
mode from the latest layout with it.

On a laptop the lid counts too: the laptop's panel with an external monitor
and the lid open is another combination than with the lid closed, and each
has its own layout. Until the lid closed has a layout of its own, the one for
the lid open is used with the panel off, and the other way round with the
panel on, left of the other outputs. Closing the lid with nothing else
connected leaves the panel as it is, and a panel that is off stays off when
the other monitors go, e.g. while they wake up. To keep the panel on with the
lid closed, turn it on again while the lid is closed; that is remembered like
any other change.

Each combination can have a primary output: the one new windows open on when
monitors come or go, and the one launchers and other panels without an output
of their own appear on. Iconlets always start there, wherever the focus is,
and move along when another output becomes primary.
Choosing it moves the focus there. Canoe starts with the pointer in the middle
of the primary output (or, without one, of the output at the top left).

```sh
canoe outputs                  # list the outputs; the primary one says so
canoe outputs primary          # print the primary output
canoe outputs primary eDP-1    # make eDP-1 primary for the monitors connected now
```

Output tools choose it through Canoe's experimental `xx-primary-output-v1`
protocol; `tools/wlinput` has a small client for it, which can also unset it
and follow changes:

```sh
wlprimary              # print the primary output
wlprimary set DP-1     # make DP-1 primary for the monitors connected now
wlprimary unset
wlprimary lids         # print each laptop panel and whether its lid is closed
wlprimary watch        # print the primary output and lids as they change
```

The same protocol tells which outputs are a laptop's panel and whether the
lid is closed over them, so a configuration tool can show them asleep.

The layouts are kept in `~/.local/state/canoe/outputs.toml` (under
`$XDG_STATE_HOME` if set). `remember_outputs = false` in the configuration
file turns all of this off; new outputs are then lined up left to right.

## Screen Sharing

Apps share the screen through the screencast portal. For Canoe that portal is
[xdg-desktop-portal-wlr](https://github.com/emersion/xdg-desktop-portal-wlr)
(0.8 or newer for sharing single windows). It asks a *chooser* program what to
share, and Canoe is one: when an app wants to share, Canoe dims all screens and
highlights the window or screen under the pointer. Click to share it, or use
`Tab`/arrow keys and `Return`; `Esc` or a right click cancels.

Chrome asks twice per share: once for the preview in its own dialog, and again
when you confirm there. A request within 10 seconds of your pick that offers the
same window or screen gets the same answer without asking, once.

1. Install `xdg-desktop-portal-wlr` (e.g. `apt install xdg-desktop-portal-wlr`).

2. Route screen sharing to it with [`contrib/canoe-portals.conf`](contrib/canoe-portals.conf),
   installed as `/usr/share/xdg-desktop-portal/canoe-portals.conf` or
   `~/.config/xdg-desktop-portal/canoe-portals.conf`. It contains:

   ```ini
   [preferred]
   default=gtk
   org.freedesktop.impl.portal.ScreenCast=wlr
   org.freedesktop.impl.portal.Screenshot=wlr
   ```

3. Make Canoe its chooser with
   [`contrib/xdg-desktop-portal-wlr/canoe`](contrib/xdg-desktop-portal-wlr/canoe),
   installed as `/etc/xdg/xdg-desktop-portal-wlr/canoe` or
   `~/.config/xdg-desktop-portal-wlr/canoe` (`make install` does the former).
   The portal reads it only in Canoe sessions, so other desktops keep their
   own chooser. It contains:

   ```ini
   [screencast]
   chooser_type=dmenu
   chooser_cmd=canoe share-picker
   ```

   The portal reads only the first configuration file it finds, and
   `~/.config/xdg-desktop-portal-wlr/config` comes before
   `/etc/xdg/xdg-desktop-portal-wlr/canoe`. If you have one, add these lines
   to it or create `~/.config/xdg-desktop-portal-wlr/canoe`. On NixOS, set
   `xdg.portal.wlr.settings.screencast` to the same values instead.

   The portal runs as a systemd user service, whose `PATH` may not include
   `~/.cargo/bin`; give the full path to `canoe` if it lives there.

4. Restart the portals (or log in again):
   `systemctl --user restart xdg-desktop-portal xdg-desktop-portal-wlr`.

The portal needs to know which Wayland display to capture. On startup Canoe
exports `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP` (defaulting to `canoe`) and
`XDG_SESSION_TYPE` (`wayland`) to the systemd user manager and D-Bus activation
environment, using the same values as the programs it launches (see
[Environment variables](#environment-variables)). `XCURSOR_THEME` and `XCURSOR_SIZE` are
exported too if set, so services started this way use the same cursors. If you
manage the session environment yourself (or run Canoe nested), turn that off:

```toml
update_activation_environment = false
```

The headless backend never exports anything, so test sessions don't redirect
the portals of the session you're working in.

## Screenshots

Tools that capture through the wlroots screencopy or ext-image-copy-capture
protocols work as they are: grim (with slurp to pick an area),
xfce4-screenshooter (full screen and region; it has no window mode on
Wayland) and cosmic-screenshot.

Tools that use the screenshot portal need it set up as in
[Screen Sharing](#screen-sharing). xdg-desktop-portal-wlr takes full-screen
shots itself, but answers every *interactive* request by letting you drag a
region with slurp (it runs `grim -g "$(slurp)"`, so both must be installed),
whatever the app asked for. ksnip, for example, captures the full screen
directly, while its monitor, window and region modes all become that region
selection.

Some tools only work on the compositor they were made for. Canoe can pretend
to be sway or KWin for them:

```toml
emulate_sway = true   # shotman, grimshot
emulate_kwin = true   # Spectacle
```

- `emulate_sway` answers sway's IPC on the socket `SWAYSOCK` names, which is set
  for the programs Canoe launches (if you turn it on with a reload, for those
  launched after). It tells where outputs and windows are and which one is
  focused, so shotman can capture the focused window and grimshot its
  `active`, `window` and `output` targets. Commands and events aren't supported:
  `swaymsg` commands and bars' sway modules still don't work.
- `emulate_kwin` takes the names `org.kde.KWin` and `org.kde.KWin.ScreenShot2` on
  the session bus and offers KWin's screenshot interface. Spectacle then works
  in all its modes: full screen, current monitor, active window, rectangular
  region, and window under the cursor, which you pick with Canoe's picker
  (click a window; `Esc` or a right click cancels). KDE programs may then take
  Canoe for KWin and try other KWin interfaces, which fail.

## Configuration

Canoe reads `$XDG_CONFIG_HOME/canoe/canoe.toml`, which is
`~/.config/canoe/canoe.toml` when `XDG_CONFIG_HOME` isn't set. Without that
file, Canoe reads the system-wide one: the first `canoe/canoe.toml` in the
directories of `XDG_CONFIG_DIRS`, which is `/etc/xdg` by default. The two are
not merged. A user's own file replaces the system-wide one entirely, and what
it leaves out is the built-in default.

After editing the configuration, run `canoe reload` to re-read it without
restarting; this refreshes the theme, desktop, window rules, and key bindings.
If the file has errors, they are printed and the configuration in use stays as
it is. (`SIGHUP`, e.g. `pkill -HUP canoe`, reloads too, but falls back to the
defaults on errors.) Pass `--no-config` to ignore the file and use the
built-in defaults (reloads keep honoring this).

[`contrib/canoe.toml`](contrib/canoe.toml) lists every setting with its
default and is a good starting point for your own configuration;
[`contrib/themes/`](contrib/themes) has an example theme.

The main modifier defaults to `super`, but you can change it:

```toml
main_modifier = "alt"
```

The launcher defaults to `fuzzel`. You can override it with a command or argv:

```toml
launcher_cmd = "fuzzel"
# Or with arguments:
launcher_cmd = ["fuzzel", "--dmenu"]
```

The terminal defaults to `foot`. Override it the same way:

```toml
terminal_cmd = "alacritty"
# Or with arguments:
terminal_cmd = ["wezterm", "start"]
```

The screen locker defaults to `swaylock`. Override it the same way, or set it
empty for no locker at all, so nothing locks the screen:

```toml
lock_cmd = "swaylock"
# Or with arguments:
lock_cmd = ["swaylock", "-f", "-c", "000000"]
# Or never lock:
lock_cmd = []
```

### Startup commands

`startup_cmds` lists programs Canoe launches when it starts, e.g. to set a
wallpaper or start a notification daemon. Each entry is a
program name or an argv array, like `launcher_cmd`. A plain string is not run
through a shell, so pass arguments as an array (`"swaybg -i wall.png"` would
look for a program with that literal name).

```toml
startup_cmds = [
    "mako",
    ["swaybg", "-i", "/home/me/wallpaper.png", "-m", "fill"],
]

[ui]
desktop_background = "transparent"  # let the wallpaper show, see below
```

The commands are launched in order, but Canoe does not wait for one to finish
before starting the next. They start once Canoe has set up the desktop on every
output. They run only at startup: a `SIGHUP` reload does not run them again, so
changes take effect the next time Canoe starts.

To launch programs just for one session, pass them on the command line with
`-s` (or `--startup`), as often as you like:

```bash
canoe -s foot -s "firefox --new-window"
```

Each is run through `sh -c`, so arguments, quoting and `$VARIABLES` work as in
a shell. They start after `startup_cmds`, in the order given.

When a program like `swaybg` draws your wallpaper, set `desktop_background =
"transparent"`, as above; see [Desktop and wallpapers](#desktop-and-wallpapers)
for why.

### Idling and locking

After `idle_after` seconds without input (300 by default), Canoe tells logind
the session is idle, so `loginctl show-session` reports `IdleHint=yes`, and
that it is busy again on the next input. While a program holds off idling, as
video players do, the session stays busy. logind does nothing with the hint
unless `IdleAction=` is set in logind.conf, e.g. `IdleAction=suspend` to
suspend once every session has been idle for `IdleActionSec`. `idle_after = 0`
never reports the session as idle.

`lock_delay` seconds after the session went idle (3 by default), Canoe runs
`lock_cmd`, unless there was input meanwhile. The screens fade to black over
the first 3 seconds of that time (all of it, if shorter) and stay black until
the lock; moving the mouse meanwhile keeps the screen from locking. It also
locks on `loginctl lock-session`, and before the system sleeps: it holds off
sleep until every monitor shows the lock, for 4 seconds at most, so waking up
never shows the desktop. `loginctl show-session` reports `LockedHint=yes`
while the screen is locked. Should the locker die, the screen stays locked and
Canoe starts it again. With `lock_cmd = []`, nothing locks.

`display_off_delay` seconds after the screen locked (300 by default), Canoe
turns the monitors off; input on the lock screen starts the count over.
Without a locker, the monitors turn off `display_off_delay` seconds after the
session went idle. The next input turns them back on and goes nowhere itself,
so the key pressed to wake them doesn't reach a window. logind's `idle`
inhibitors (`systemd-inhibit --what=idle`) keep the monitors on;
`display_off_delay = 0` never turns them off. Many monitors look unplugged
while off: their windows wait for them to come back, for
`monitor_return_timeout` seconds (3 by default) after the monitors turned on,
rather than moving to another monitor right away, and a monitor comes back in
the mode it had. Outputs a
client like `wlopm` turned off stay off until it turns them on again.

```toml
idle_after = 600
lock_delay = 5
display_off_delay = 120
```

This needs no external tool like `swayidle`. A Canoe in a window or headless
leaves idling and locking to the session it runs in.

### Environment variables

Variables under the `[env]` table are set for every program Canoe launches:
startup commands, the launcher, terminal, screen locker, and hotkey commands.
They do not change Canoe's own environment. Changes apply to programs launched
after the next `SIGHUP` reload. Values for `WAYLAND_DISPLAY` and
`XDG_CURRENT_DESKTOP` are also what Canoe exports for the screen-sharing portal
on startup (see [Screen Sharing](#screen-sharing)).

```toml
[env]
MOZ_ENABLE_WAYLAND = "1"
QT_QPA_PLATFORM = "wayland"
```

All values must be strings: `MOZ_ENABLE_WAYLAND = 1` is a type error, which
makes Canoe ignore the whole configuration file.

### Cursor theme

`xcursor_theme` and `xcursor_size` set the XCursor theme and cursor size (in
logical pixels) for cursors that Canoe draws: on the desktop, titlebars and
borders, and while moving or resizing windows. Canoe also sets
`XCURSOR_THEME` and `XCURSOR_SIZE` for the programs it launches, so their
cursors match.

```toml
xcursor_theme = "Adwaita"
xcursor_size = 32
```

The theme and size are looked up separately: first in `canoe.toml`, then
`XCURSOR_THEME`/`XCURSOR_SIZE` in the [`[env]`](#environment-variables) table,
then Canoe's own environment. If none of them sets a value, Canoe uses the
`default` theme at size 24, and launched programs get no `XCURSOR_*` variable,
so they pick their own default.

Where that lookup names a theme that is not installed, Canoe falls back to one
that is — `Adwaita` and a few other common themes first, then whatever else it
finds — and uses that name everywhere, including for launched programs. This is
what happens on systems that ship no `default` theme, such as NixOS: without it,
every cursor would come out as Canoe's built-in arrow. With no cursor theme
installed at all, that built-in arrow is all Canoe can draw; install a theme
(or name one with `xcursor_theme`) to get the shapes for resizing, text and
links.

A `SIGHUP` reload changes the cursors Canoe draws right away. Programs that are
already running keep the theme they started with.

GTK apps usually ignore these variables and take their cursor theme from
GNOME's settings instead (`gsettings set org.gnome.desktop.interface
cursor-theme Adwaita`, and `cursor-size` for the size).

### X11 programs

On scaled outputs, X11 programs draw at the outputs' scale, rounded up to a
whole number (the largest scale if outputs differ, shrunk on the others), so
they are as crisp as Wayland programs. Canoe tells them how much bigger to
draw through the X resources `Xft.dpi`, `Xcursor.theme` and `Xcursor.size`
(Xft fonts, Qt, xterm) and XSETTINGS (`Gdk/WindowScalingFactor` for GTK,
`Xft/DPI` for others). Programs that ignore both come out small. Turn it off
to have X11 programs drawn at scale 1 and stretched, blurry but at their
usual size:

```toml
xwayland_hidpi = false
```

The scale follows outputs coming, going and changing scale, and `SIGHUP`
reloads. GTK programs follow along while they run; most others read the X
resources only when they start, so programs already running keep drawing at
their old size, while canoe keeps their windows' size on screen. If
`XCURSOR_SIZE` is set for launched programs (see above), it takes precedence
over `Xcursor.size`, so their X11 cursors come out small on scaled outputs.

### Keyboard

The `[keyboard]` table sets the keyboard's XKB keymap and key repeat. Layouts,
variants and options are comma-separated lists, as in
`/usr/share/X11/xkb/rules/base.lst`:

```toml
[keyboard]
layout = "us,de"
variant = ",nodeadkeys"
options = "grp:alt_shift_toggle,caps:escape"
repeat_rate = 50   # keys per second
repeat_delay = 300 # milliseconds
```

`rules` and `model` can be set too. Whatever is left out comes from
`XKB_DEFAULT_RULES`, `XKB_DEFAULT_MODEL`, `XKB_DEFAULT_LAYOUT`,
`XKB_DEFAULT_VARIANT` and `XKB_DEFAULT_OPTIONS` in the environment Canoe was
started in (not `[env]`, which is for the programs it launches), and then from
libxkbcommon's defaults (`us`). A variant only counts together with a layout,
and `options = ""` turns off any from `XKB_DEFAULT_OPTIONS`.

With more than one layout, switch between them with an XKB option such as
`grp:alt_shift_toggle` or `grp:win_space_toggle` (see `grp:` in `base.lst`), or
with [hotkeys](#hotkeys) that switch to the next, previous or a given layout.
Shortcuts and hotkeys name Latin keys and keep working while a layout without
them (Cyrillic, Greek, ...) is active: they then match the key's symbol in the
first layout that has a Latin one.

A `SIGHUP` reload applies changes. A changed keymap starts out on its first
layout; one that can't be loaded (a misspelled layout, say) is reported and the
keyboard keeps the keymap it had.

### Mouse and Touchpad

The `[mouse]` and `[touchpad]` tables set how pointing devices accelerate the
pointer, with the same libinput settings other compositors offer. `[mouse]`
covers mice, trackballs and trackpoints; `[touchpad]` covers touchpads:

```toml
[mouse]
accel_profile = "flat" # or "adaptive"
accel_speed = 0.0      # -1 (slowest) to 1 (fastest)

[touchpad]
accel_profile = "adaptive"
accel_speed = 0.3
```

With the `adaptive` profile, the faster the device moves, the farther the
pointer goes; with `flat`, it goes as far for each movement whatever the
speed, which many prefer for gaming. `accel_speed` scales either one; speeds
beyond -1 and 1 are taken as -1 and 1. What is left out stays as libinput sets
it up for each device, usually `adaptive` at 0. A `SIGHUP` reload applies
changes to the devices that are connected. Touchpads always tap to click.

### Rendering

The `[render]` table turns off rendering features, should they cause trouble
with a driver or program. A reload applies changes to programs started after it.

```toml
[render]
explicit_sync = false
```

`explicit_sync` offers programs linux-drm-syncobj (explicit sync), where the
GPU supports it. Turn it off if programs freeze or fail with it; they then fall
back to implicit sync.

### Hotkeys

Bind arbitrary key chords to commands under the `[hotkeys]` table. Each key is a
`+`-separated chord (modifiers first, the key last); each value is the command to
spawn, given as a string that is split on whitespace into program + arguments:

```toml
[hotkeys]
"Super+I"       = "control-panel"
"Super+P"       = "control-panel -m display"
"Super+Shift+T" = "foot"
```

If an argument itself contains spaces, use the array form instead, which is
taken verbatim as the argv (no splitting):

```toml
"Super+E" = ["sh", "-c", "notify-send 'hi there' && foot"]
```

Instead of a command, a hotkey can switch the keyboard layout (see
[Keyboard](#keyboard)): to the next or previous one, or to one by its place in
the `layout` list, counting from 1:

```toml
"Ctrl+Alt+space"       = { switch_layout = "next" }
"Ctrl+Alt+Shift+space" = { switch_layout = "previous" }
"Super+F1"             = { switch_layout = 1 }
"Super+F2"             = { switch_layout = 2 }
```

The table form also takes a command, as `cmd`. With `repeat = true` a hotkey
repeats while its keys are held, at the keyboard's `repeat_rate`, like for
volume and brightness keys. These are the default hotkeys:

```toml
"XF86AudioRaiseVolume"  = { cmd = "wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", repeat = true }
"XF86AudioLowerVolume"  = { cmd = "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", repeat = true }
"XF86AudioMute"         = "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"
"XF86AudioMicMute"      = "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle"
"XF86MonBrightnessUp"   = { cmd = "brightnessctl set 5%+", repeat = true }
"XF86MonBrightnessDown" = { cmd = "brightnessctl set 5%-", repeat = true }
"XF86AudioPlay"         = "playerctl play-pause"
"XF86AudioNext"         = "playerctl next"
"XF86AudioPrev"         = "playerctl previous"
```

Your `[hotkeys]` add to these. A hotkey for the same chord replaces a default,
and an empty command unbinds it, so the key goes to the focused program:

```toml
"XF86AudioMute" = ""
```

Recognized modifiers are `super` (aliases `logo`/`win`/`mod4`), `alt` (`mod1`),
`ctrl`/`control`, `shift`, `mod3`, and `mod5`. Keys are named by their XKB keysym
(`i`, `Return`, `space`, `F5`, `XF86AudioRaiseVolume`, …), matched
case-insensitively — so `Super+I` triggers on the physical `I` key; add `Shift`
explicitly if you mean the shifted chord. A hotkey naming the same chord as a
built-in shortcut overrides it, or with an empty command unbinds it.

Edits to `[hotkeys]` (and `main_modifier`) take effect on the next `SIGHUP`
reload — no restart needed; canoe rebinds every seat's shortcuts.

### UI Settings

UI options live under the `[ui]` table and let you tune borders, titlebars, and menu colors.
Colors accept `#RGB`, `#RRGGBB`, `#RRGGBBAA`, or `transparent`.

#### Styles

`style` picks how window frames, menus and desktop icons are drawn:

- `"win3x"` (the default): Windows 3.x, with flat titlebars between square
  buttons and a three-layer border.
- `"motif"`: the Motif window manager (mwm). Everything is raised or sunk in
  bevels, frames have resize handles cut into their corners, the selected
  menu entry is raised instead of colored, menus cast no shadow, and
  minimized windows become boxed icons with their label underneath.
- `"irix"`: IRIX's 4Dwm. Motif's bevels, softened by a half-shaded second
  line and outlined in black, around titlebars in a bold italic font whose
  buttons cast shadows. Menus are IRIX 6.5's: a bevel with the raised entry
  a pixel inside it, and bare etched lines between groups. Icons are drawn
  as Motif's.

```toml
[ui]
style = "motif"
```

Each style comes with its own defaults for the other `[ui]` settings, so
`style = "motif"` alone gives mwm's cadet blue focused window, light gray for
everything else, a slate desktop and a 12 pixel font, and `style = "irix"`
4Dwm's tan focused window, gray frames and icons, light gray menus, a blue
desktop and a 14 pixel bold italic font (`"sans:bold:italic"`), 12 pixels in
menus. These are IRIX 6.5's colors as SGI's displays showed them, which is
lighter than what IRIX stored for them (#808080 showed as #AAAAAA), since
SGI's graphics corrected them for a gamma of 1.7 on their way to the screen. Any setting
next to the style changes that default, wherever it stands in the table.

The Motif and IRIX styles shade their bevels from a single color, as Motif
does: the frame and titlebar take `titlebar_bg_active` or
`titlebar_bg_inactive`, menus `menu_bg` (and the selected entry
`menu_highlight_bg`), and icons `titlebar_bg_inactive` (the selected one
`icons_highlight_bg`, defaulting to `titlebar_bg_active`). The screen
sharing picker marks its choice in `titlebar_bg_active`, too.
`border_active`, `border_inactive` and the `button_*` colors are not used.
With the Motif style, `icons_padding` sets the space between an icon's image
and the well around it: 1 pixel by default, as in mwm, and more for larger
boxes. Drag a frame's corner handle, as far as the grooves in the frame, to
resize from that corner.

#### All settings

Sizes (borders, shadows, fonts) are given in logical pixels. They scale with the
display's (fractional) scale and are drawn crisply at its native resolution.

```toml
[ui]
style = "win3x"                 # or "motif" or "irix"; changes the defaults of all settings below
border_width = 10
border_active = { outer = "#FFD000", mid = "#000000", inner = "#FFD000" }
border_inactive = { outer = "#000000", mid = "#000000", inner = "#000000" }
titlebar_text_active = "#000000"
titlebar_text_inactive = "#808080"
titlebar_bg_active = "#FFD000"
titlebar_bg_inactive = "#202020"
titlebar_text_align = "center"  # or "left", next to the close button
menu_bg = "#000000"
menu_text = "#FFFFFF"
menu_highlight_bg = "#FFD000"
menu_highlight_text = "#000000"
button_bg = "#202020"
button_highlight = "#FFD000"
button_shadow = "#000000"
shadows_enabled = true          # window shadows; menus always cast a flat L-shape
shadows_active_size = 25        # soft shadow size for the focused window
shadows_inactive_size = 12      # soft shadow size for non-focused windows
shadows_color = "#00000033"     # shadow color used for the soft drop shadow
font_name = "Sans"
font_size = 15.0
menu_font_size = 13.0           # optional; defaults to font_size (irix: 12)
desktop_background = "#101010"
desktop_menu = true             # set to false to let clicks on the empty desktop reach a wallpaper client
icons_enabled = true            # set to false to hide minimized-window icons on the desktop
icons_font_name = "Sans"        # optional; defaults to font_name at regular weight, upright
icons_font_size = 12.0          # optional; defaults to font_size * 0.80
icons_text = "#FFFFFF"          # optional; defaults to menu_text
icons_highlight_bg = "#FFD000"  # optional; defaults to menu_highlight_bg (motif, irix: titlebar_bg_active)
icons_highlight_text = "#000000" # optional; defaults to menu_highlight_text (motif, irix: titlebar_text_active)
icons_padding = 1               # motif only: between an icon's image and its well; more makes larger boxes
animations_enabled = true       # set to false to make windows jump into place
animations_duration = 150       # milliseconds; 0 also turns animations off
```

When a window is maximized, snapped to a half of the screen or restored, it
glides and stretches into its new place instead of jumping there. The
client's content stretches along, while the frame's borders, the titlebar's
height and the shadow's corners keep their size. A minimized window shrinks
into its desktop icon and fades out, and grows back out of it when it is
brought back.

#### Desktop and wallpapers

Canoe draws the desktop on two layer-shell surfaces per output:

- `desktop_background` is a solid fill on the `background` layer.
- Minimized-window icons are drawn on a transparent surface on the `bottom`
  layer, above any wallpaper.

A minimized window's icon is the first of these that exists:

1. `$XDG_CONFIG_HOME/canoe/icons/<app-id>.svg` or `.png`, your own choice
   (`XDG_CONFIG_HOME` is `~/.config` by default), and then `canoe/icons/` in
   the directories of `XDG_CONFIG_DIRS`, such as `/etc/xdg`;
2. the icon the program set for the window (xdg-toplevel-icon), drawn from
   the images it sent or, if it sent none, looked up by name in the hicolor
   theme. Programs may change it at any time, and the desktop follows;
3. the `Icon=` of the program's desktop entry, `<app-id>.desktop`;
4. the first letter of the window's title.

Programs can also draw a minimized window's icon themselves, live, and learn
where on the screen it is, with canoe's experimental `xx-iconlet-v1`
protocol (`src/compositor/protocols/xx-iconlet-v1.xml`). Such an icon wins
over all of the above. A program can also declare itself an *iconlet*, a
program that lives only as its icon, like a clock or a battery gauge: its
window starts out minimized and never comes up, double-clicking its icon
tells the program instead, it stays out of the window menu, Super+Tab and
taskbars, and its icon comes before those of other minimized windows, so it
keeps its place. Any program can also give its icon a tooltip, shown when the
pointer rests on the icon, and a menu, opened by right-clicking the icon, and
hear when its icon is selected.

**If you use a separate program to show a background image** (`swaybg`,
`shaderbg`, `wpaperd`, …), set:

```toml
[ui]
desktop_background = "transparent"
```

Wallpaper programs draw on the `background` layer too. Canoe always draws
its fill below them, so a wallpaper is never hidden by it, but drawing a fill
nobody sees is wasted work.

By default the icon surface takes pointer input across the whole output,
except where bars and panels reserve space (their exclusive zones), so clicks
on them always reach them: right-clicking the empty desktop opens the window
menu, and left-clicking it unfocuses the current window and deselects icons.
With `desktop_menu = false`, only the icons take input and every other click
goes to whatever is below, e.g. an interactive wallpaper like `shaderbg`.
Canoe then no longer sees clicks on the empty desktop, so they neither open
the menu nor unfocus windows.

### Rule Matching

Rules live under `[[rules]]` in `canoe.toml`. App ID matching uses OR across the
app-id fields, and property matching uses AND across the listed properties.

```toml
[[rules]]
match_app_id = ["foot", "kitty"]   # exact match, any value matches
match_app_id_prefix = "mate-"      # prefix match (e.g. mate-calc)
match_props = ["toplevel", "csd_only"] # all props must match
```

Supported `match_props` values:
- `toplevel` (window has no parent)
- `csd_only` (client draws its own decorations: it can't be asked not to, as
  libadwaita apps or X11 programs that turn the window manager's decorations
  off, or asks to, as Chromium without the system titlebar)

The matching windows can have parts of their content "swallowed". This removes
the client-side decoration on my Firefox, for instance:

```toml
match_app_id = "firefox-esr"
match_props = "toplevel"
force_ssd = true
swallow_top = 48
```

## Protocols and limitations

Canoe ran as a window manager inside River up to version 0.6. Its window
manager is unchanged in substance: it runs in process and talks to the
compositor through the same requests and events it used with River (see
`src/wm.rs`), so its behavior carries over. `tools/e2e` runs scripted
scenarios on River with Canoe 0.6.2 and on Canoe's own compositor, and
compares screenshots.

Supported: xdg-shell (with xdg-decoration and popups), KDE's server
decoration protocol (through which GTK asks to be decorated), wlr-layer-shell,
ext-session-lock, wlr-screencopy and ext-image-copy-capture (outputs and
single windows, and cursor sessions telling where the pointer is),
ext-foreign-toplevel-list, wlr-foreign-toplevel-management
(taskbars that control windows), wlr-output-management, xdg-foreign (portal
dialogs attached to their app's window), xdg-toplevel-icon (window icons,
shown for minimized windows), canoe's experimental xx-iconlet-v1 (icons
drawn and placed for programs, iconlets), KDE's org_kde_plasma_shell (only
`set_skip_switcher`: such windows stay out of the window menu, Super+Tab and
focus cycling), fractional scaling and viewporter,
cursor-shape, data device, primary selection and wlr-data-control,
xdg-activation, presentation-time, fifo,
idle-notify and idle-inhibit, wlr-output-power-management,
wlr-gamma-control (night-light tools such as wlsunset or gammastep), pointer
constraints and relative pointer, virtual keyboard and pointer, linux-dmabuf,
linux-drm-syncobj (explicit sync, on the `udev` backend; see
[Rendering](#rendering)), and X11 programs through Xwayland (with clipboard
and primary selection shared both ways).

Missing:

- **Xwayland**: X11 programs can't activate their own windows.
- **DRM/KMS**: the `udev` backend (real monitors) uses only one GPU and has
  no direct scanout tuning, adaptive sync or DRM leasing.
- No tablet, touch or gesture input, no text-input/input-method.
- Input devices take libinput's defaults, apart from tap-to-click.

## Requirements

- libinput, libseat (seatd or systemd-logind), libgbm, libdrm, Mesa (EGL and
  OpenGL ES 2), pixman, xkbcommon, fontconfig, freetype
- foot terminal (for Super+Shift+Return)
- fuzzel (for Super+Space launcher)
- swaylock (for Super+L screen lock)
- wpctl from WirePlumber (for the volume and microphone keys), brightnessctl
  (for the brightness keys) and playerctl (for the media keys)
- xdg-desktop-portal-wlr (for screen sharing)
- A color emoji font such as Noto Color Emoji (optional, for emoji in window titles; without one, emoji are drawn in monochrome if any installed font has them)

## License

MIT
