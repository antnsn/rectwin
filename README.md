# rectwin

Hotkey window snapping for Windows: halves, thirds and corners, like
[Rectangle](https://rectangleapp.com) on macOS. A Rust port of
[RectangleWin](https://github.com/ahmetb/RectangleWin) by Ahmet Alp Balkan.

One small exe, no config, no installer. It sits in the notification area.

## Shortcuts

| Keys | Action |
|------|--------|
| `Win+Shift+←` `→` `↓` | Snap left, right or bottom. Press again to cycle ½ → ⅔ → ⅓ |
| `Win+Shift+↑` | Maximize |
| `Win+Alt+↑` | Snap to the top, ½ → ⅔ → ⅓ |
| `Win+Ctrl+Alt+←` | Top-left corner, ½ → ⅔ → ⅓ width |
| `Win+Ctrl+Alt+↑` | Top-right corner |
| `Win+Ctrl+Alt+↓` | Bottom-left corner |
| `Win+Ctrl+Alt+→` | Bottom-right corner |
| `Win+Alt+C` | Center, keeping the size |
| `Win+Alt+A` | Toggle always on top |

The tray icon menu has the same list (**Shortcuts**), **Run on startup** and
**Quit**.

Windows reserves `Win+Shift+arrows` (move to the other monitor, stretch
vertically) and, on Windows 11, `Win+Alt+arrows`, so plain hotkey registration
fails for those. rectwin takes over every combination it cannot
register with a low-level keyboard hook, which replaces the built-in behaviour
while rectwin runs.

## Build and install

```powershell
cargo install --path . --locked   # → ~/.cargo/bin/rectwin.exe
rectwin                           # then tick "Run on startup" in the tray menu
```

Checks:

```powershell
cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test
# clippy must run on the MSVC toolchain (build.rs needs rc.exe); if rustup
# defaults to gnu: cargo +stable-x86_64-pc-windows-msvc clippy ...
cargo test -- --ignored   # also snaps a real test window around the desktop
```

A debug build (`cargo run`) keeps a console and traces every hotkey.

## Differences from RectangleWin

- Edges are on `Win+Shift+arrows` instead of `Win+Alt+arrows`, and
  `Win+Shift+↑` maximizes (RectangleWin: `Win+Shift+F`). Corners, center and
  always-on-top are unchanged.
- Per-monitor DPI aware, so mixed-scaling multi-monitor setups need no DPI
  arithmetic and land on exact pixels.
- Left ⅓ and right ⅔ (and every other complementary pair) share one edge
  exactly, also when the work area is not divisible by 2 or 3.
- A maximized window is restored before it is measured.
- Centering shrinks a window that is larger than the work area.
- Hotkeys Windows or another program already owns are taken over with a
  keyboard hook instead of being reported as unavailable.
- Single instance; the tray icon comes back when Explorer restarts.
- "Run on startup" stores the full quoted exe path under the value `rectwin`.

## Limits

- Windows of elevated (admin) programs cannot be moved unless rectwin itself
  runs elevated.
- Shortcuts are not configurable; edit `BINDINGS` in `src/hotkeys.rs`.

## License

Apache 2.0, same as RectangleWin. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
