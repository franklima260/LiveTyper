# Cross-platform parity checklist

Audit of every user-visible feature on Windows, Linux KDE (layer-shell, evdev, ydotool, Klipper)
and Linux GNOME (portals and the GNOME Shell extension), taken on branch `windows-parity` after the
merge of `text-trace-and-linux-tray` (2026-11-25). Status: **done**, **open**, or **OS limit**
(the platform does not allow it; the reason is given). Linux items marked **built and unit-tested** pass `cargo fmt`, `clippy -D warnings` and the tests of both builds on Ubuntu 26.04 and CachyOS in WSL, and the `.deb` and the Arch package build; they still need a test on a real KDE or GNOME desktop.

## P1: breakage or silent failure

| # | Gap | Missing on | Status |
|---|---|---|---|
| 1 | Startup errors (no keyboard access, portal registry, shortcut not bound or declined) end the process silently; no tray, no message | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); also run in WSLg with no usable Talk Key: LiveTyper keeps running and logs the reason; KDE/GNOME desktop test pending: LiveTyper keeps running with the tray, shows the reason, muted icon "Cannot dictate: …" (`Keyboard::None`) |
| 2 | "Models not found" names `scripts\download-models.ps1` on Linux too | KDE, GNOME | done: per-platform hint in `src/engine.rs` |
| 3 | No follow-up spacing (ydotool and Klipper paths never call `follow_up_text`) | KDE | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: a KWin script reports the focused window id (`src/linux/kwin.rs`); the ydotool path uses the shared rule |
| 4 | Terminals get Ctrl+V, which they do not paste; Windows sends Ctrl+Shift+V | GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: the extension reports the window class (`GetPasteTargetClass`); terminals get Ctrl+Shift+V |
| 5 | Tray: different image (drawn microphone), no muted state for paused, microphone closed or failing, or a failed Dictation; tooltip has no hint or reason | Windows | done: same PNGs, tints, states and tooltips as Linux (`src/icon.rs`, `tray_state` in `src/app.rs`) |

## P2: missing features

| # | Gap | Missing on | Status |
|---|---|---|---|
| 7 | Pause / Resume dictation in the tray menu | Windows | done: same items, texts and rules as Linux |
| 8 | Paste Last Dictation in the tray menu | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: same menu, order and enabled rule as Windows |
| 9 | Start at login (`start_with_windows` is ignored) | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); the WSLg run wrote the entry; desktop test pending: XDG autostart entry (`src/linux/autostart.rs`) |
| 10 | `scratch_pad_x` / `scratch_pad_y` are ignored | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: layer-shell margins on the monitor with the point (KDE), extension placement (GNOME) |
| 11 | Text Trace: window, recording, export with an owner-only folder, read-back, `--text-trace` | Windows | done: `src/trace_window.rs` (owner-only access list), `src/read_back.rs` (UI Automation), recording in `src/app.rs`, `--text-trace` forwards to the running app |
| 12 | Escape cannot cancel a paste that waits for focus or modifiers | GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: Escape stays armed until the portal keys go |
| 13 | The user's clipboard is not restored after a paste | GNOME | open: needs a GNOME desktop to test how the portal clipboard behaves after its session ends; the README says so |
| 14 | Messages show in a decorated window that may take focus; closing it quits LiveTyper | GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: messages use the extension overlay; the window remains for the selectable paste fallback and quits only without a tray |
| 15 | Meter: no smoothing, marker decay or clear; level taken before resampling | Windows | done: same meter and level source as Linux |

## P3: polish and consistency

| # | Gap | Missing on | Status |
|---|---|---|---|
| 16 | Settings template is Windows-worded (paths, "sign in to Windows") | KDE, GNOME | done: worded for both; settings Linux ignores say "Windows only for now" until items 9 and 10 land |
| 17 | Log timestamps are Unix seconds, not local date and time | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); the WSLg run logged local date and time, as on Windows |
| 18 | Message durations: Windows 3, 5 or 8 s, Linux 6 s; Linux only logs a microphone error during a follow-up | all | done on Windows (6 s); Linux follow-up microphone message written |
| 19 | Open settings has no fallback editor for `.toml` | KDE, GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: falls back to the default text editor |
| 20 | No app icon (exe resource, desktop file `Icon=`) | all | done on Windows (exe, installer, Text Trace window); Linux desktop file, .deb and Arch package contain it (both packages built and listed) |
| 21 | Tray hint shows the configured Talk Key, not the one GNOME bound | GNOME | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: uses the binding GNOME reports |
| 22 | After an Explorer restart the tray icon came back as idle | Windows | done (re-added with the current state) |
| 23 | No way to find microphone names | all | done: the log lists them at start and when a name is not found |
| 24 | No package (PKGBUILD with desktop file and ydotool dependency) | KDE | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: `packaging/arch/PKGBUILD` |
| 25 | `ydotool` has no timeout; a hung ydotoold hangs the Dictation | KDE | built and unit-tested on Ubuntu 26.04 and CachyOS (WSL); desktop test pending: time limit by text length, then the Klipper fallback |
| 26 | Paste focus guard | Windows, KDE | product decision (see `docs/windows-parity-plan.md`, item 6) |

## Not a parity gap

- Linux asks the microphone for 40 ms capture batches to save CPU (`capture_config` in `src/audio.rs`). Windows keeps the device default: WASAPI shared mode does not reliably accept a fixed buffer size, and the user sees no difference.

## OS limits

- KDE cannot swallow the Talk Key or Escape: evdev can only observe keys without grabbing the keyboard from KWin. The fix would be a compositor binding (GlobalShortcuts portal on Plasma 6), a redesign rather than a port.
- KDE types only US-layout ASCII through ydotool; other text falls back to Klipper.
- Klipper and the GNOME portal clipboard have no flag that keeps text out of clipboard history.
- A `.deb` cannot download models into a user's home or remove user data on uninstall.
- GNOME Shell has no tray host of its own; the tray needs the AppIndicator extension (Ubuntu has it on).
- Wayland clients cannot place windows at absolute screen positions; item 10 uses layer-shell margins (KDE) and extension coordinates (GNOME) instead.
