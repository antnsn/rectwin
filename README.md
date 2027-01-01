# rectwin

Hotkey window snapping for Windows: halves, thirds and corners, like
[Rectangle](https://rectangleapp.com) on macOS. A Rust port of
[RectangleWin](https://github.com/ahmetb/RectangleWin) by Ahmet Alp Balkan,
with a TOML config and an MCP server added.

One small exe that sits in the notification area.

## Install

Run `rectwin-setup-x64.exe` from the
[latest release](https://github.com/antnsn/rectwin/releases/latest). It installs per user (no admin prompt)
to `%LocalAppData%\Programs\rectwin`, adds a Start menu shortcut, optionally
starts rectwin at sign-in, and registers an uninstaller under Settings > Apps.
Running a newer setup upgrades in place: it closes the running rectwin and
starts the new one.

Silent: `rectwin-setup-x64.exe /VERYSILENT /SUPPRESSMSGBOXES`
(add `/TASKS=""` to skip autostart).

Or without the installer: `cargo install --path . --locked`, then run `rectwin`.

## Shortcuts

The defaults, all changeable in the config:

| Keys | Action |
|------|--------|
| `Alt+Shift+←` `→` `↓` | Snap left, right or bottom. Press again to walk ½ → ⅔ → ⅓ |
| `Alt+Shift+↑` | Maximize |
| `Win+Alt+↑` | Snap to the top, ½ → ⅔ → ⅓ |
| `Win+Ctrl+Alt+←` | Top-left corner, ½ → ⅔ → ⅓ width |
| `Win+Ctrl+Alt+↑` | Top-right corner |
| `Win+Ctrl+Alt+↓` | Bottom-left corner |
| `Win+Ctrl+Alt+→` | Bottom-right corner |
| `Win+Alt+C` | Center, keeping the size |
| `Win+Alt+A` | Toggle always on top |

These are global: `Alt+Shift+arrows` no longer reach the focused program
(editors use them for column selection or moving lines). Pick other keys in
the config if that is in your way.

The tray menu shows the version and has **Check for updates**, **Shortcuts**
(the list in effect), **Edit config**,
**Run on startup** and **Quit**.

## Updates

An installed rectwin keeps itself up to date. Twenty seconds after start and
every six hours it reads `update.json` from the latest GitHub release, and
acts on it only if all of this holds:

- `update.json.sig` is a valid Ed25519 signature over it, made with the key
  whose public half (`src/update.pub`) is compiled into the program,
- the version it names is newer than the one running,
- the downloaded `rectwin-setup-x64.exe` has the SHA-256 the signed file lists.

Then it runs the setup program silently, which swaps the files and restarts
rectwin. `updates` in the config chooses the behaviour:

| `updates` | |
|-----------|---|
| `"auto"` (default) | Install new versions as they appear |
| `"notify"` | Show a notification and an **Update to x.y.z** line in the tray menu; install when clicked |
| `"off"` | Never look |

**Check for updates** in the tray menu looks right away, whatever `updates` is
set to, and says so if there is nothing newer. With `"auto"` it also installs
what it finds; otherwise the line turns into **Update to x.y.z**.

A copy that was not installed by the setup program (a bare exe) never replaces
itself: it only tells you, and the menu line opens the download page.

## Config

`Edit config` in the tray menu opens the file, creating it with the defaults
the first time. rectwin looks in this order and uses the first file it finds:

1. `%RECTWIN_CONFIG%`
2. `%USERPROFILE%\.config\rectwin\config.toml`
3. `%APPDATA%\rectwin\config.toml`

With no file the built-in defaults apply. A saved change is picked up within a
couple of seconds; if the file has an error, a message says what is wrong and
the previous settings stay in effect.

```toml
# Pixels of space around and between snapped windows.
gap = 0

# The sizes a snap shortcut walks through when pressed repeatedly.
cycle = ["1/2", "2/3", "1/3"]

# Programs rectwin never touches: exe names, with or without ".exe".
# For example ["wow", "photoshop"].
ignore = []

# New versions: "auto" installs them, "notify" only tells you, "off" never looks.
updates = "auto"

# "modifiers+key" = "action". This table replaces the built-in shortcuts
# entirely, so deleting a line removes that shortcut.
[keys]
"alt+shift+left" = "left"
"alt+shift+right" = "right"
"alt+shift+down" = "bottom"
"alt+shift+up" = "maximize"
"win+alt+up" = "top"
"win+ctrl+alt+left" = "top-left"
"win+ctrl+alt+up" = "top-right"
"win+ctrl+alt+down" = "bottom-left"
"win+ctrl+alt+right" = "bottom-right"
"win+alt+c" = "center"
"win+alt+a" = "always-on-top"
```

- **Ignored programs:** shortcuts do nothing while a window of a program in
  `ignore` is focused, and the MCP server refuses to move it. The key
  combination still does not reach the program.
- **Modifiers:** `win`, `ctrl`, `alt`, `shift` (at least one).
- **Keys:** `left right up down`, `a`-`z`, `0`-`9`, `f1`-`f24`,
  `numpad0`-`numpad9`, `enter`, `space`, `tab`, `backspace`, `home`, `end`,
  `pageup`, `pagedown`, `insert`, `delete`, `comma`, `period`, `minus`, `plus`.
- **Actions:** `left`, `right`, `top`, `bottom`, `top-left`, `top-right`,
  `bottom-left`, `bottom-right`, `center`, `maximize`, `always-on-top`.
  Edge and corner actions walk through `cycle`; add a size to pin one, for
  example `"win+alt+1" = "left 1/3"`. Corners are always half the height.

Combinations Windows keeps for itself (`Win+Shift+arrows`, and on Windows 11
`Win+Alt+arrows`) cannot be registered the normal way. rectwin takes those
over with a low-level keyboard hook, which replaces the built-in behaviour
while rectwin runs.

## MCP server

`rectwin mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server on stdin/stdout, so an AI agent can see and arrange your windows. It is
a separate process from the tray app and works whether or not that is running.

```powershell
claude mcp add rectwin -- "$env:LOCALAPPDATA\Programs\rectwin\rectwin.exe" mcp
```

or, for clients configured with JSON:

```json
{
  "mcpServers": {
    "rectwin": {
      "command": "C:\\Users\\<you>\\AppData\\Local\\Programs\\rectwin\\rectwin.exe",
      "args": ["mcp"]
    }
  }
}
```

| Tool | What it does |
|------|--------------|
| `list_windows` | Open windows front to back: id, title, process, rect, monitor, state |
| `list_monitors` | Monitors: bounds, work area, primary flag, scale factor |
| `snap_window` | `action` as in the config (`"left 2/3"`, `"center"`, `"maximize"`, ...), optional `window` id and `monitor` index |
| `move_window` | Exact `x`, `y`, `width`, `height` for a window |
| `focus_window` | Bring a window to the front |
| `get_config` | Config path, gap, cycle, ignored programs and shortcuts; reports the error if the file is invalid |

`snap_window` and `move_window` act on the foreground window when `window` is
left out. Coordinates are physical pixels of the visible window frame. The
server honours `gap` from the config.

## Build

```powershell
cargo build --release        # target\release\rectwin.exe
pwsh installer\build.ps1     # dist\rectwin-setup-x64.exe
```

The installer needs Inno Setup 6 (`winget install JRSoftware.InnoSetup`).
`build.rs` embeds the icon, version info and manifest with `rc.exe` from the
Windows SDK, so build with an MSVC toolchain.

Checks:

```powershell
cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test
cargo test -- --ignored   # also snaps a real test window around the desktop
```

If rustup defaults to the GNU toolchain, run clippy as
`cargo +stable-x86_64-pc-windows-msvc clippy ...`. A debug build (`cargo run`)
keeps a console and traces every hotkey and config load.
`assets\make-icon.ps1` regenerates the icon.

## Releasing

1. Bump `version` in `Cargo.toml`, commit.
2. `git tag v<version> && git push origin main v<version>`.

The `Release` workflow lints, tests, builds the setup program, writes and
signs `update.json`, and publishes the release. Installed copies pick it up
within six hours. The signing key is the repository secret
`UPDATE_SIGNING_KEY`; `scripts/make-update-key.sh` created it and must not be
run again, because installed copies only trust the key they were built with.

## Differences from RectangleWin

- Shortcuts, gap and size cycle come from a TOML file and reload live;
  RectangleWin's are fixed. The default edge keys are `Alt+Shift+arrows` with
  Up as maximize, instead of `Win+Alt+arrows` and `Win+Shift+F`.
- An MCP server (`rectwin mcp`).
- Hotkeys Windows or another program already owns are taken over with a
  keyboard hook instead of being reported as unavailable.
- Per-monitor DPI aware, so mixed-scaling multi-monitor setups need no DPI
  arithmetic and land on exact pixels.
- Left ⅓ and right ⅔ (and every other complementary pair) share one edge
  exactly, also when the work area is not divisible by 2 or 3.
- A maximized window is restored before it is measured.
- Centering shrinks a window that is larger than the work area.
- Single instance; the tray icon comes back when Explorer restarts.
- A proper installer, signed self-updates, and its own icon.

## Limits

- Windows of elevated (admin) programs cannot be moved unless rectwin itself
  runs elevated.
- Games in borderless fullscreen (World of Warcraft's "Windowed (Fullscreen)")
  are not snapped: they would come back stretched. Switch the game to windowed
  mode to snap it.
- Programs that are not DPI aware can end up a pixel or two off on scaled
  displays, because Windows rounds their size to whole logical pixels.
- The setup exe is not code signed, so SmartScreen warns if it is downloaded
  from the internet.

## License

Apache 2.0, same as RectangleWin. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
