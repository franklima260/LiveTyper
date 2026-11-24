# Windows parity plan

## Status (branch `windows-parity`, 2026-11-24)

| # | Item | Outcome |
|---|---|---|
| 1 | Cold-start release deadline | **Done.** `deadline_waits_for_models` now carries the undecoded audio, and the deadline is `release_deadline_ms + audio/2` (`deadline_ms` in `app.rs`, unit-tested). The replay harness now models this for Windows too. |
| 2 | Alt or Win held during paste | **Done.** `paste.rs` waits up to 3 s (`MODIFIER_WAIT`), pumping clipboard requests meanwhile. If the keys stay down, it sends nothing, leaves the text on the clipboard and reports `NotPasted`. A render requested during the wait is published again before the keys, so the target's receipt still counts (real-clipboard test `an_early_render_does_not_hide_the_targets_receipt`). `PASTE_GUARD_MS` is now `MODIFIER_WAIT + 5 s`. |
| 3 | Escape during the paste wait | **Done.** `paste::Cancel`, `UiEvent::PasteKeysSent`, and `PasteResult::Cancelled`, which restores the user's clipboard. Escape is armed only until the keys go out. |
| 4 | CPU-only deadline default | **Changed.** On 4 cores (affinity 0xF, Core Ultra 7 265H) the final Recast of the 20 s `number-boundary` clip took 3.1 s, past the 2 s deadline. `DEFAULT_RELEASE_DEADLINE_MS` is now 10 s for CPU-only builds, as on Linux. The Vulkan build keeps 2 s (its final Recasts finished in 0.1–0.45 s). |
| 5 | One Recast thread on ≤4 cores | **Rejected by data.** With 1 Recast thread, final Recasts took 1.2–4.7 s instead of 0.3–3.1 s. Three of eight clips missed the 2 s deadline, and one of those inserted worse text (post-roll WER 0.143 vs 0). Windows keeps the automatic split. |
| 6 | Paste-target guard | **Not done.** This is a product decision; see below. |
| 7 | Clipboard restore undone on window close (found in the end-to-end run, also on `main`) | **Fixed.** After the restore, the paste window still owns the clipboard. Its `WM_RENDERALLFORMATS` handler then wrote the dictated text over the user's clipboard, so a successful paste (and an Escape-cancelled one) left the text on the clipboard. The handler now renders only while our delayed render is still pending (`Transaction::delayed`). Real-clipboard test `closing_the_window_keeps_the_restored_clipboard` fails without the fix. |

### End-to-end run (2026-11-24, Vulkan release build)

`scripts\e2e-test.ps1` could not load in Windows PowerShell 5.1 (a 2-D index inside a method call); that is fixed. The Windows 11 Notepad app has no classic `Edit` control, so the run used a WinForms text box as the target.

- Normal 5 s take: pasted "Please send a quarterly report to Maria before Friday afternoon." (WER 0.1), final Recast 330–370 ms after release.
- Alt still down 1.2 s after release: waited, then pasted.
- Alt down for 7 s: no keys sent, `NotPasted`, text left on the clipboard.
- Alt down, Escape 1.5 s after release: `Cancelled`, and with fix 7 the user's clipboard came back.
- Short tap and Escape while recording: cancelled; the app quit cleanly from the tray.
- Not verified in the real app after fix 7: the clipboard restore after a successful paste (the run lost the focus to other windows). The real-clipboard unit tests cover it.

The test window and the Alt cases are now part of `scripts\e2e-test.ps1`, which prints a verdict per case. `scripts\e2e-sandbox.ps1` runs it in Windows Sandbox, so a run no longer takes over the desktop.

Replay results are in the session notes. Reproduce them with `LIVETYPER_TEST_LIVE_THREADS=1`, `LIVETYPER_TEST_RECAST_THREADS=3|1`, process affinity `0xF`, and `cargo test --release --locked --no-default-features recast_replay -- --ignored --nocapture`.

**Found while measuring (not a parity gap):** the first Vulkan decode after a new build or driver update took about 24 s on the NVIDIA GPU, because the driver compiles its shaders on first use. That cold take would paste nothing. A second run took 1.0 s. A warm-up decode at startup, or after the installer runs, would hide this one-time cost.

Reviewed `main` at `0c37281` (2026-11-18). The review compared `src/app.rs` (Windows) with `src/linux.rs`, `src/linux/pad.rs`, `src/linux/portal.rs` and `data/gnome-shell/extension.js`, and checked the commits from `a6c82ef` onward.

## Summary

Most of the Linux work since 13 November is Linux desktop integration: KDE layer-shell, GNOME portals, the GNOME Shell extension, and the `.deb` package. Changes to shared code in `dictation.rs`, `engine.rs`, `draft.rs`, `meter.rs` and `pad_style.rs` are compiled into Windows too, so Windows already has them. Windows already has these:

- The segmented peak meter, the GTK-matched Scratch Pad (smooth corners, DejaVu Sans, the draft scrolls to show the newest words)
- Fallback drafts that keep numbers, prioritized final Recasts, and pacing of preview Recasts
- Vulkan and CPU-only builds, CI for both backends, and the tagged release pipeline with both installers
- Follow-up spacing, pre-roll and post-roll, Escape cancellation, and short-tap rejection

Windows also has features that Linux lacks: the tray menu, Paste Last Dictation, autostart, and an installer that downloads the models.

The remaining gaps are behavioral. They are places where the Linux app loop handles a case more carefully than `app.rs` / `paste.rs` do.

## Gaps, in suggested order

### 1. The release deadline ignores the audio backlog after a cold model load (bug, small)

- **Linux** (`linux.rs:257-259`, `:432-434`): if the models become ready after the Talk Key is released, the deadline is `release_deadline_ms + audio_duration / 2`. This gives the engine time to decode audio that was recorded while the models loaded.
- **Windows** (`app.rs:396-398`, `:614-616`): `deadline_waits_for_models` then calls `start_deadline()`, which adds no extra time. A long first take after start-up or after an idle unload can reach the 2 s deadline before decoding ends. It then pastes the rough `deadline-draft` instead of the final Recast. The warm `Resume` path already adds `recorded_ms / 2`, so Windows is inconsistent with itself.
- **Fix:** when `Ready` arrives while `deadline_waits_for_models` is set, call `start_deadline_after(audio_len)`, using the current `AudioBuffer` length. Move the deadline arithmetic into a small pure function so a unit test can cover it.
- **Check:** in the log, the `dictation selection:` line for a cold-start 15 s take should change from `deadline-draft` to the final selection. Run `scripts\e2e-test.ps1` with `tts-15s.wav` and `unload_after_min` set low.

### 2. Paste keys are sent while Alt or Win is still held (bug, small)

- **Linux** (`linux.rs:28`, `:601-638`, GNOME `:535-543`): waits up to 3 s for the modifiers to be released. If they are still held, it does not send keys. It puts the text on the clipboard and tells the user.
- **Windows** (`paste.rs:61`, `:504-510`): waits 300 ms, logs a warning, and then sends Ctrl+V anyway. Ctrl+Alt+V or Win+Ctrl+V can trigger a different command (Ctrl+Alt is AltGr on many layouts).
- **Fix:** raise `MODIFIER_WAIT` to about 3 s. This stays inside the 5 s `PASTE_GUARD_MS`, but check that the guard still leaves time for the clipboard restore. If Alt or Win is still down after the wait, skip `SendInput`, leave the text on the clipboard, and return `PasteResult::NotPasted`. The existing "Not pasted. Push Ctrl+V." message then applies.
- **Check:** add a unit test for the decision function. Test manually by holding Alt after releasing the Talk Key.

### 3. Escape cannot discard a take that is waiting to paste (feature, medium)

- **Linux** (`linux.rs:242-246`, `:601-605`): Escape stays armed while the output waits for the modifiers. Escape then drops the text and ends the take.
- **Windows** (`app.rs:531-533`): `Action::Paste` calls `end_dictation()`, which turns Escape off. Gap 2 adds a wait of up to 3 s, and the user has no way to back out during it.
- **Fix:** keep Escape hooked while `State::Pasting` and the paste thread has not sent keys yet. Give `paste::start` a shared cancel flag (`Arc<AtomicBool>`) that the thread checks right before `SendInput`. A cancelled paste restores the clipboard and reports a new `PasteResult::Cancelled`. On Escape, `app.rs` sets the flag, as `linux.rs` does by synthesizing `PasteDone`. The dictation state machine needs no change. Turn Escape off once keys are sent.
- **Depends on:** gap 2.

### 4. The CPU-only release deadline default (decide with data)

- `settings.rs:51` chooses the default by OS: Linux 10 s, Windows 2 s. The Linux default is 10 s because Linux builds run speech on the CPU. The Windows `-CpuOnly` installer has the same constraint but still defaults to 2 s.
- **Proposal:** run `cargo test --locked --no-default-features recast_replay -- --ignored --nocapture` on a 4-core machine. If the final Recast regularly misses 2 s, set the default by the `vulkan` cargo feature instead of by OS. Update the template comment and the README table.

### 5. Recast threads on 4-core machines (decide with data)

- **Linux GNOME** (`linux.rs:138-147`): uses one Recast thread when there are 4 or fewer logical CPUs, to leave capacity for the desktop.
- **Windows:** the README's Minimum Device is a 4-core laptop. Windows always uses the engine's automatic thread count.
- **Proposal:** measure with the `spike` example (`--recast-threads 1` vs. automatic) and with `recast_replay` on the Minimum Device. Adopt the rule only if Recast latency stays within the deadline while the system stays responsive. A rule that applies on both platforms could move into `EngineConfig` construction so the two app loops do not each carry it.

### 6. Paste-target guard (product decision)

- **Linux GNOME** records the focused window and refuses to paste if focus changes before the paste (`linux.rs:515-562`). It shows the text instead.
- **Windows** pastes into whatever window is in the foreground at paste time (`paste.rs:116`). An Alt+Tab during Finishing sends the text to the new window.
- **Option:** record `GetForegroundWindow()` at `Action::Finish`. If it changed by paste time, leave the text on the clipboard with "Not pasted. Push Ctrl+V." Some users Alt+Tab on purpose, so this is your call. It is not a bug.

## Out of scope: Linux-only concerns

Portals, the GNOME Shell extension and its D-Bus interface, the GNOME Ctrl+Space release-order fix, the KDE US-layout guard (the Windows clipboard paste does not depend on the layout), ydotool, Klipper, and `.deb` packaging have no Windows counterpart.

## Verification for each change

1. `cargo test --locked` and `cargo test --locked --no-default-features`, which Windows CI runs too
2. New unit tests for gaps 1–3
3. `scripts\e2e-test.ps1` for a normal take, a cold-start long take, and Escape during the modifier wait
4. Update the README "How a Dictation works" bullets and `docs/release-notes.md` for any behavior change

## Setup needed on this PC

This checkout came from a GitHub zip, because Git is not installed. It has no `.git` folder. The Rust toolchain, CMake, Visual Studio Build Tools, the Vulkan SDK and Inno Setup are also missing. Before implementation, install Git and re-clone, then follow README "Build from source".
