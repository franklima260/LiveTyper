# LiveTyper

LiveTyper turns your voice into text in the app you’re already using. Put the cursor in an editor, email, or chat, hold **Ctrl+Space**, and speak. A small **Scratch Pad** shows your words as you talk. Release the key to insert the finished text.

It runs on Windows and Linux, with desktop integration for KDE Wayland and Ubuntu 26.04 GNOME.

## Why LiveTyper exists

LiveTyper grew out of a desire for private, local dictation with immediate feedback. You should be able to see what the app hears while you speak, let it correct the draft with more context, and insert the finished words where you’re working. Speech recognition runs on your own computer, so dictation works offline once the models are downloaded.

The Scratch Pad lets you follow the draft without moving focus away from your work. New words appear in grey and checked words turn white. Press Escape to discard a take. The last line of the Scratch Pad says what the keys do.

## See it in action

These screenshots show the live draft and microphone meter during desktop testing.

| Windows | KDE Wayland |
|---|---|
| ![LiveTyper Scratch Pad while dictating on Windows](assets/screenshots/windows.png) | ![LiveTyper Scratch Pad while dictating on KDE](assets/screenshots/kde.png) |

Ubuntu GNOME, shown at 200% display scaling:

![LiveTyper live draft and meter on Ubuntu GNOME](assets/screenshots/ubuntu-gnome.png)

## Get the current version

Download installers and packages from the [latest release](https://github.com/franklima260/LiveTyper/releases/latest). Read the release notes for platform requirements. Choose the newest release that includes a build for your platform. If no suitable download is published yet, use the build instructions below from the current `main` branch. Test packages shared in issues can contain fixes awaiting a published release.

| Desktop | Download |
|---|---|
| Windows x64 with Vulkan | `LiveTyper-Setup-<version>.exe` |
| Windows x64 CPU | `LiveTyper-Setup-<version>-CpuOnly.exe` |
| Ubuntu 26.04 GNOME | `livetyper_<version>_amd64.deb` |
| KDE Wayland on a compatible Linux distribution | `LiveTyper-Linux-x64-<version>-CpuOnly.tar.gz` |

Linux release binaries need glibc 2.43+, GTK 4.22+, GTK4 Layer Shell, ALSA, and an AVX2-capable x86-64 CPU. For KDE, extract the archive, run `bash download-models.sh`, and follow the keyboard and ydotool setup below. Build from source if your distribution has older libraries. Windows installers are unsigned. The release includes `SHA256SUMS` to verify the downloaded files.

To update a source checkout:

```sh
git switch main
git pull --ff-only
```

Quit LiveTyper before updating. On Windows, rerun the latest installer. On Ubuntu, install the newer `.deb` with `sudo apt install ./<package-file>.deb`, then sign out and back in to reload the bundled Scratch Pad extension. If you previously installed the extension under `~/.local/share/gnome-shell/extensions/`, update that copy from the same checkout too, because it takes precedence over the packaged extension. Keep your settings and speech models when updating.

## Feedback and support

I’m open to feedback and will respond to issues. If something breaks, feels confusing, or could work better, please [open a GitHub issue](https://github.com/franklima260/LiveTyper/issues). Include your OS and desktop version, the LiveTyper version or commit, what you expected, and what happened. Suggestions and reports from real use help shape the project.

LiveTyper is 100% local. It makes no network connections while it runs: no cloud speech service, no telemetry and no update checks ([ADR 0001](docs/adr/0001-no-network-at-runtime.md)). The model download is a separate one-time step that you start.

## How a Dictation works

1. Put the caret in a text box. This box becomes the Target Text Box.
2. Hold the Talk Key (default Ctrl+Space; see `talk_key` in [Settings](#settings)). Speak.
3. The Scratch Pad shows the Draft while you speak. The Scratch Pad never takes the focus.
4. New words show in grey. These are Unchecked Words. About 1.5 s after you speak a word, a Recast checks it, and it changes to white. A white word does not change again while you speak.
5. Release the Talk Key. LiveTyper pastes the Draft into the Target Text Box.

Other behavior:

- **Start of a word before the push:** LiveTyper keeps the last 3 s of microphone audio in memory. A Dictation also gets the start of a word that you began a moment before you pushed the Talk Key, back to the last short pause (at most 1.5 s). It never gets words of the last Dictation.
- **End of the last word after the release:** if you still speak when you release the Talk Key, LiveTyper records until the word ends (at most 0.4 s).
- **Follow-up Dictation:** you can push the Talk Key again at once, also while the last Dictation still pastes. The Scratch Pad shows at once and the microphone records; the words show after the last paste. A Follow-up Dictation into the same window within 30 s starts with a space.
- **Key order:** the keys of the Talk Key work in any order. While LiveTyper uses the Talk Key, other apps do not get it.
- **Cancel:** push Escape during a Dictation, also while you hold the Talk Key. LiveTyper pastes nothing.
- **Alt or Win still down:** with Alt or Win down, Ctrl+V would be another shortcut. On Windows, LiveTyper waits up to 3 s for you to release them before it pastes; Escape during this wait cancels the paste. If they stay down, LiveTyper does not paste and shows "Not pasted. Push Ctrl+V.". Shift and Ctrl do not delay the paste.
- **First Dictation after the models load:** the release deadline also allows for the audio recorded while the models loaded, so a long first Dictation gets its final Recast too.
- **Short tap:** a Talk Key push shorter than 300 ms does nothing.
- **"Not pasted. Push Ctrl+V.":** some windows do not accept the paste (for example, a window that runs as administrator). The Draft then stays on the clipboard. Push Ctrl+V to paste it.
- **Paste Last Dictation:** this tray menu item pastes the last Draft again. LiveTyper keeps this text in memory only.
- **Your own words:** choose **Edit my words** in the tray menu to open your Word List, and put one name or jargon word on each line. Each Dictation reads the list again, so you do not need to restart. The live words ignore the list; the Recast uses it, so a listed word can show wrong in grey and then change. The list helps only when the Recast already hears the start of the word, so it does not fix every word ([ADR 0011](docs/adr/0011-word-list-shared-with-spellcheck.md)).
- **Fix a word (KDE only for now):** when you see a wrong word while you speak, let go of Space but keep Ctrl down for half a second. LiveTyper then holds the paste and opens the text in a panel. Choose the word with ← →, type the right one, and press Enter to paste, or Ctrl+Enter to also add it to your Word List. After the paste, press Meta+Shift+Space, or choose **Fix a Word** in the tray menu, for the same panel with your last Dictation. LiveTyper then changes the text in the app, but only if it is still right before the text cursor. In every other case, and always in a terminal, it leaves the app alone and copies the corrected text for you to paste.
- **Every time (KDE only for now):** the box in that panel, off by default, makes LiveTyper always type the right word where it hears the wrong one. Use it for a word that the Word List does not fix. It also changes the heard word where it was right, so do not use it for common words. **Edit automatic fixes** in the tray menu opens the list of these fixes.
- **Terminals:** LiveTyper pastes with Ctrl+Shift+V in terminal windows.
- **First Dictation:** the models load on the first Dictation. The Scratch Pad shows "loading models…". LiveTyper keeps the audio, so you lose no words.
- **Idle:** LiveTyper removes the models from memory after 10 minutes without a Dictation.

The tray icon shows what LiveTyper is doing, on Windows and Linux. Its tooltip says why.

- **Microphone and keyboard** (`assets/tray-icon.png`): ready, so the Talk Key starts a Dictation. It is red while you record and amber while LiveTyper finishes.
- **Microphone with a slash** (`assets/tray-icon-muted.png`): LiveTyper cannot take a Dictation right now. That is when:
  - dictation is paused;
  - the microphone is closed, which is normal with `microphone_open = "after_use"` or `"dictation"` between Dictations;
  - the microphone cannot open, the models are missing, or the Talk Key could not start.

The menu has Text Trace…, Pause dictation (Resume dictation while paused), Paste Last Dictation, Edit my words, Open settings, Open log and Quit. On KDE it also has Fix a Word and Edit automatic fixes. Pausing stops a Dictation that records, closes the microphone, and makes the Talk Key do nothing until you resume. A Dictation that is already finishing still pastes. Paste Last Dictation is available when no Dictation runs.

KDE Plasma shows the icon directly. GNOME shows it only with the AppIndicator extension, which Ubuntu turns on by default.

### Privacy

- With the default `microphone_open = "always"`, the microphone is open all the time while LiveTyper runs, and the system shows that the microphone is in use. The audio stays in memory only: LiveTyper keeps the last 3 s, and decodes nothing before you push the Talk Key. Set `microphone_open` to `"after_use"` or `"dictation"` to change this ([ADR 0009](docs/adr/0009-open-microphone-with-pre-roll.md)).
- The log never contains dictated text.
- The optional [Text Trace](#text-trace-debugging-spacing-and-formatting) is off by default. When you turn it on, it keeps the last Dictations in memory only, and nothing reaches the disk unless you export it.
- The paste and the clipboard:
  - **Windows:** the paste puts the Draft on the clipboard for a moment, and then puts back what was on the clipboard before. Windows clipboard history does not keep the Draft.
  - **KDE:** LiveTyper types the Draft, so the clipboard is not used. Only when it cannot type does it copy the Draft to the clipboard for you to paste, and then Klipper's history can keep it.
  - **GNOME:** the paste goes through the clipboard and leaves the Draft there; your earlier clipboard is not put back yet. Clipboard managers can keep it.

## Text Trace: debugging spacing and formatting

If LiveTyper puts in double spaces, stray periods or capitals, or other odd formatting, the Text Trace records how each Dictation became the pasted text, so that the cause can be found. It works the same on Windows and Linux.

The trace contains what you dictated, so it is built to be safe ([ADR 0010](docs/adr/0010-text-trace-memory-only-opt-in-export.md)):

- **Off by default.** Nothing is recorded until you turn it on.
- **Memory only.** LiveTyper keeps the last 10 Dictations (`text_trace_keep`) in memory and never writes them to disk. Quitting LiveTyper, or **Clear all**, deletes all of them. There is no trace file to forget about.
- **You choose what leaves.** Only **Export selected** writes anything to disk, and only the Dictations and parts you tick. A preview shows exactly what will be written.
- **Words hidden by default.** In the export, letters show as `a`/`A`, digits as `0`, and spaces as `·`. For example, "Send it.  At 9:30" exports as `Aaaa·aa.··Aa·0:00`. The double space is still visible, but your words are not.
- **Nothing is sent for you.** LiveTyper makes no network connections. You decide whether to attach the export to a GitHub issue.

### What the trace records

For each Dictation:

- **Paste details and read-back:**
  - the final text and how it was chosen;
  - the paste method;
  - whether a space was put before the text because it followed your last Dictation, and why;
  - the exact text sent;
  - what the text box showed afterwards.

  The read-back (UI Automation on Windows, AT-SPI on Linux) takes the pasted text, plus at most 20 characters before it and 2 after the cursor. Those surrounding characters are text you did not dictate, so they are always hidden, even when you export real words. Some apps (many terminals, some browsers and Electron apps) do not expose their text, and then the trace says "read-back unavailable". LiveTyper never changes your accessibility settings to read more.
- **Recast steps:** the live words as they appeared, each Recast's words and timings, and which words the Draft kept.
- **Audio:** the recording of the Dictation, exported only if you tick **Audio**.

### Use it safely, step by step

1. **Turn it on.** In the settings file (`%APPDATA%\LiveTyper\settings.toml` on Windows, `~/.config/livetyper/settings.toml` on Linux; **Open settings** in the tray menu opens it), set:

   ```toml
   text_trace = true
   ```

   Restart LiveTyper. The log notes "Text Trace is on".
2. **Reproduce the problem.** Dictate as usual until the double space or odd formatting appears. Dictating something harmless while you test keeps the trace free of private content.
3. **Open the Text Trace window.** Choose **Text Trace…** in the LiveTyper tray menu. On Linux you can also right-click the LiveTyper icon in the app grid or dock and choose **Text Trace**. Or run this; it opens the window in the LiveTyper that already runs:

   ```sh
   livetyper --text-trace
   ```

   Do this before you quit LiveTyper: quitting deletes the trace.
4. **Choose what to share.**
   - Tick only the Dictations that show the problem.
   - Keep **Real words** and **Audio** off unless we ask for them. The hidden-words export is usually enough.
   - Read the preview: it is exactly what will be written.
5. **Export.** **Export selected** creates a folder named `livetyper-text-trace-<date>-<time>` in your Downloads folder, readable only by your user account. It contains `text-trace.txt`, plus `dictation-N.wav` files if you ticked Audio. Open `text-trace.txt` and check it once more before you share it.
6. **Share it.** Attach `text-trace.txt` (and any WAV files) to a GitHub issue, together with what you expected and what happened. Remember that a GitHub issue is public.
7. **Clean up.**
   - Press **Clear all** in the Text Trace window, or quit LiveTyper, to delete the trace from memory.
   - Delete the export folder when you no longer need it. LiveTyper does not track or delete exported files. Once you have attached them to an issue, they are in GitHub's hands.
   - Set `text_trace = false` and restart LiveTyper when you are done debugging.

**Limits:**
- While the trace is on, recent Dictations are in LiveTyper's memory. Under memory pressure, the system can swap memory to disk, as it can for any app.
- A crash loses the trace, so export soon after the problem appears.

## Install on a PC

Run `LiveTyper-Setup-<version>.exe` (see [Build the installer](#build-the-installer)). The setup is for the current user only and needs no administrator rights. It:

- installs `livetyper.exe` into `%LOCALAPPDATA%\Programs\LiveTyper` and adds LiveTyper to the Start menu;
- installs the Microsoft Visual C++ runtime if the PC does not have it (Windows then asks for administrator rights one time);
- downloads the two speech models (about 1.4 GB) into `%LOCALAPPDATA%\LiveTyper\models`, but only the models that are not already there, and checks their SHA-256 values;
- has the option "Start LiveTyper when I sign in to Windows", with a shortcut in the Startup folder (selected) or with a value in the registry. If one way does not work on a PC, run the setup again and select the other one, or change `startup_method` in the settings.

Quit LiveTyper before you run setup or uninstall it. To update, run setup again. Setup keeps the models and uses your selected startup option. To remove LiveTyper, use Installed apps (Apps & features) in the Windows Settings. The uninstaller asks if it must also remove the models, the settings and the log.

### Requirements

- Windows 10 or Windows 11, x64.
- A CPU with AVX2. The Minimum Device is an x86-64 laptop from 2020 or newer, with 4 CPU cores, 8 GB RAM and integrated graphics only.
- Approximately 2.3 GB of RAM while the models are in memory.
- 1.5 GB of disk space for the two models.

### Build the installer

Install [Inno Setup 6](https://jrsoftware.org/isinfo.php), and make sure that the app builds (see [Build from source](#build-from-source)). Then run:

```
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
```

The script builds the release exe and writes `dist\LiveTyper-Setup-<version>.exe`. The version comes from `Cargo.toml`. The setup includes `vc_redist.x64.exe` from the Visual Studio Build Tools. The setup script is `installer\LiveTyper.iss`. The default package requires the Vulkan loader on the target PC. Add `-CpuOnly` to the build command to make a package that can run without the loader.

## Build from source

1. Install [rustup](https://rustup.rs). Set the MSVC toolchain as the default:

   ```
   rustup default stable-x86_64-pc-windows-msvc
   ```

   If another Rust (for example the scoop `rust-gnu` package) is on the PATH, put `%USERPROFILE%\.cargo\bin` first.

2. Install Visual Studio Build Tools 2019 or newer with the "Desktop development with C++" workload. This workload includes CMake.
3. Make sure CMake is on PATH in the Visual Studio developer command prompt. If needed, set the `CMAKE` environment variable to the full path to `cmake.exe`.
4. Build the app from PowerShell or a Command Prompt (not from Git Bash or MSYS2: there, CMake selects the wrong compiler):

   ```
   cargo build --release
   ```

The app is `target\release\livetyper.exe`. The first build also builds transcribe-cpp. On the dev PC, it takes approximately 1.5 minutes.

`.cargo/config.toml` also sets the CPU floor for the build (AVX2, not the CPUs of the build PC). Thus, the exe also runs on other PCs.

## CachyOS and KDE Wayland preview

LiveTyper uses the same Nemotron and Parakeet models on Windows and Linux. On KDE Wayland the Scratch Pad shows the live draft, checked words, and a segmented microphone peak meter without taking keyboard focus.

1. Install a stable Rust toolchain, CMake, a C/C++ toolchain, pkg-config, ALSA, GTK4, gtk4-layer-shell, and ydotool. The preview targets x86-64 with AVX2 and a Wayland compositor that supports layer shell.
2. Start a user-accessible `ydotoold` service. The ydotool client uses `YDOTOOL_SOCKET` if set, or its standard session socket. The account also needs read access to the physical keyboard's evdev device. The preview observes the configured Talk Key and Escape without grabbing the device from the desktop.
3. Download the models and build the app.

   ```sh
   bash scripts/download-models.sh
   cargo build --release --locked
   ```

4. Run `target/release/livetyper` from a terminal. Hold the Talk Key while a text field is focused. If Voxtype is also running, give LiveTyper its own chord, for example `talk_key = "Ctrl+Shift+F9"`, then restart LiveTyper. Use Escape to cancel a recording and Ctrl+C in the launch terminal to exit.

On Arch Linux or CachyOS you can build a package instead of step 3. It installs `livetyper`, `livetyper-download-models`, the app menu entry and the icon, and it pulls in ydotool:

```sh
cd packaging/arch
makepkg -si
livetyper-download-models
```

The package builds the committed state of the checkout. Start LiveTyper from the app menu; with `start_with_windows = true` (the default) it also starts at login.

Linux settings are in `${XDG_CONFIG_HOME:-~/.config}/livetyper/settings.toml`. Models and the log are in `${XDG_DATA_HOME:-~/.local/share}/livetyper/`. The Scratch Pad shows at the bottom center of the screen, or where `scratch_pad_x` and `scratch_pad_y` put it. A Follow-up Dictation into the same window gets a space before it: a small KWin script tells LiveTyper which window has the focus (only its id).

The preview sends basic text through ydotool to the currently focused app after the modifiers are released. Keep focus in the intended text field through insertion. For text the keyboard driver cannot enter or when the driver reports an error, LiveTyper copies the draft through Plasma’s clipboard and prompts you to paste it. Clipboard history can retain that text. Automatic keyboard insertion requires KDE to report the layout as English (US). For other layout names, including translated names, LiveTyper uses the clipboard. The Linux preview runs from the terminal and uses the desktop's shortcut handling alongside its Talk Key.

## Ubuntu 26.04 GNOME (Wayland)

The amd64 Ubuntu package includes LiveTyper and the Scratch Pad extension for GNOME Shell 50. Install the package and download the speech models as your regular user:

```sh
sudo apt install ./livetyper_0.1.1_amd64.deb
livetyper-download-models
```

Sign out and back in so GNOME discovers the extension, then enable it and open **LiveTyper** from the app menu:

```sh
gnome-extensions enable livetyper@franklima260.github.io
```

The Talk Key and automatic paste use desktop portals. You do not need the `input` group or `ydotool`. With up to four logical CPUs, the GNOME path uses one Recast thread by default to leave CPU capacity for other apps. Set a positive `recast_threads` in your LiveTyper settings to override it.

Approve the Talk Key when GNOME asks to add a global shortcut. Change an existing binding in GNOME Settings. Hold the shortcut while the intended text field has focus and release it to finalize.

On the first paste, GNOME asks for keyboard control and clipboard access. In that dialog, turn on **Allow Remote Interaction**, leave **Allow Clipboard Access** on, then click **Share**. Leave **Remember This Selection** checked to reuse the permission on later pastes, including after restarting LiveTyper. LiveTyper opens the session to put the transcript on the clipboard and send Ctrl+V, then closes it after the transfer. GNOME may briefly show a remote-control indicator. If you decline, LiveTyper displays the transcript so you can copy it.

The Shell draws the Scratch Pad at the bottom of the display, so the target field keeps keyboard focus. Press Escape while recording or finishing to discard the dictation. The extension registers Escape with GNOME Shell only while cancellation is available. The extension also lets LiveTyper recognize follow-ups in the same window. If a follow-up starts before the previous take pastes, it records immediately. If Shift, Alt, or Super is still down, automatic paste waits for those modifiers to be released. The Talk Key and basic automatic paste also work with the extension disabled. Keep the extension enabled for the default Ctrl+Space binding: on GNOME 50 the portal can miss the release when Ctrl comes up first, and the extension supplies the Ctrl state. If you run without the extension, use a single key such as F9. With the extension, terminals get Ctrl+Shift+V, as on Windows. Without it, use an editor that accepts Ctrl+V for automatic paste.

To build the package on Ubuntu 26.04 amd64 with a stable Rust toolchain:

```sh
sudo apt install build-essential cmake pkg-config libasound2-dev libgtk-4-dev libgtk4-layer-shell-dev
scripts/build-ubuntu-deb.sh
```

The CPU package is written to `dist/`. Build it on Ubuntu 26.04 to match the libraries on the target system.

## Speech acceleration

The default build includes Vulkan. On a compatible GPU and driver the speech runtime can use Vulkan, with CPU available as a fallback. LiveTyper logs the backend selected for each model when it loads. The AVX2 build floor also applies to Vulkan builds.

For a default Windows build, install the Vulkan SDK and put its tools on PATH. Use CMake 3.21 or newer with the Visual Studio generator. If Build Tools supplies an older CMake, install a newer version and put it first on PATH or set `CMAKE` to its full path. If your SDK does not include the SPIR-V Headers CMake package, install SPIR-V Headers to a separate prefix, add that prefix to `CMAKE_PREFIX_PATH`, and add its include directory to `CXXFLAGS` (see the Windows workflow). Use forward slashes in the include path in `CXXFLAGS`. On Linux, install the Vulkan loader and driver for your GPU, Vulkan and SPIR-V development headers, and `glslc`. The built app needs the loader and driver at runtime.

Use `cargo build --release --locked --no-default-features` for a CPU-only binary, for example when building on a machine without the Vulkan development tools. The original CPU-only benchmarks in the research notes are historical.

## Model setup (one time)

The Windows setup downloads the models. Ubuntu users run `livetyper-download-models`. Without the Windows setup (for example, for a build from source), run this script one time:

```
powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1
```

The script downloads two files from Hugging Face into `%LOCALAPPDATA%\LiveTyper\models`:

| File | Size | Use |
|---|---|---|
| `nemotron-speech-streaming-en-0.6b-Q8_0.gguf` | 730 MB | Live words |
| `parakeet-tdt-0.6b-v3-Q8_0.gguf` | 740 MB | Recasts |

The script checks the SHA-256 value of each file. It continues a download that stopped. This script is the only step that uses the network.

To use a different folder, add `-ModelsDir <folder>`. Then set `models_dir` in the settings to the same folder.

## Settings

On Windows, the settings file is `%APPDATA%\LiveTyper\settings.toml`. On Linux it is `${XDG_CONFIG_HOME:-~/.config}/livetyper/settings.toml`. LiveTyper writes this file with the default values when it does not exist. To open it, use Open settings in the tray menu. Restart LiveTyper after a change.

A key that is not in the file takes its default value. An unknown key or an incorrect value is an error. Then LiveTyper uses all default values, shows a message, and writes the error to the log.

| Key | Default | Meaning |
|---|---|---|
| `talk_key` | `"Ctrl+Space"` | The Talk Key. Examples: `"Ctrl+Space"`, `"Ctrl+Shift+Space"`, `"Ctrl+Alt+D"`, `"F9"`. LiveTyper takes this key before other apps, so an app that uses the same shortcut (for example PowerToys Peek, or a keyboard language switch) does not get it while LiveTyper runs. |
| `scratch_pad_x` | not set | Scratch Pad position: the x value of the center of its bottom edge, in screen pixels (logical pixels on Linux). |
| `scratch_pad_y` | not set | Scratch Pad position: the y value of the center of its bottom edge, in screen pixels. Without `scratch_pad_x` and `scratch_pad_y`, the Scratch Pad shows at the bottom center of the main screen. |
| `scratch_pad_width` | `640` | Scratch Pad width, in pixels. |
| `show_key_hints` | `true` | Show what the keys do now in the last line of the Scratch Pad. |
| `fix_word_hold_ms` | `500` | KDE only for now. Keep the modifier of the Talk Key down this long after you let go of its main key, to fix a word before the paste. 0 turns it off. A Talk Key without a modifier cannot do this. |
| `fix_word_key` | `"Meta+Shift+Space"` | KDE only for now. Opens "Fix a word" for the last Dictation. An empty value turns it off. |
| `microphone` | `""` | The microphone name, as Windows shows it. Empty = the Windows default microphone. |
| `microphone_open` | `"always"` | When the microphone is open. `"always"`: all the time while LiveTyper runs. `"after_use"`: from a Dictation until `microphone_open_after_use_min` minutes after the last one; use this with a Bluetooth headset, which sounds worse while its microphone is open. `"dictation"`: only while you hold the Talk Key; then a Dictation does not get the start of a word before the push or the end of a word after the release. |
| `microphone_open_after_use_min` | `5` | For `"after_use"`: the minutes without a Dictation after which the microphone closes. Minimum `1`. |
| `models_dir` | `""` | The folder with the model files. Empty = `%LOCALAPPDATA%\LiveTyper\models`. |
| `unload_after_min` | `10` | Remove the models from memory after this number of minutes without a Dictation. `0` = never. |
| `lookahead_ms` | `480` | The lookahead of the live model, in ms. Use `0`, `80`, `480` or `1040`. Less lookahead shows words sooner, but uses more CPU. |
| `recast_interval_ms` | `500` | The time between two Recasts, in ms. |
| `recast_window_s` | `15` | The length of the latest audio that each Recast decodes, in s. Minimum `2`. Words before this window do not change again. |
| `release_deadline_ms` | Windows Vulkan build `2000`; Linux and the Windows CPU-only build `10000` | After you release the Talk Key, the maximum time to wait for the last Recast, in ms. Then LiveTyper pastes the current Draft. |
| `min_hold_ms` | `300` | A shorter Talk Key push, in ms, does nothing. |
| `live_threads` | `0` | CPU threads for the live model. `0` = automatic. |
| `recast_threads` | `0` | CPU threads for the Recast model. Automatic on GNOME uses one thread on systems with up to four logical CPUs. A positive value overrides this. Other desktops use the engine’s automatic sizing. |
| `start_with_windows` | `true` | Start LiveTyper when you sign in. On Linux this is an entry in `~/.config/autostart`. A build that runs from Cargo's `target` folder never registers itself. |
| `text_trace` | `false` | Keep a memory-only [Text Trace](#text-trace-debugging-spacing-and-formatting) of the last Dictations for debugging spacing and formatting. Nothing is written to disk unless you export it. |
| `text_trace_keep` | `10` | How many Dictations the Text Trace keeps in memory. `1` to `50`. |
| `startup_method` | `"registry"` | How LiveTyper starts with Windows: `"registry"` (a `LiveTyper` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) or `"startup_folder"` (a `LiveTyper.lnk` shortcut in the Startup folder). LiveTyper keeps the selected way and removes the other one. |

## Files

| Path | Contents |
|---|---|
| `%APPDATA%\LiveTyper\settings.toml` | The settings. |
| `%APPDATA%\LiveTyper\words.txt`; on Linux `${XDG_CONFIG_HOME:-~/.config}/spellcheck/words.txt` | Your Word List. Linux uses the list of the Spellcheck app, so a word added in one works in both. |
| On Linux `${XDG_CONFIG_HOME:-~/.config}/livetyper/replacements.txt` | The "every time" fixes, one `heard => wanted` per line. |
| `%LOCALAPPDATA%\LiveTyper\livetyper.log` | Errors, events and timings. The log never contains dictated text. At start-up, a log larger than 1 MB moves to `livetyper.old.log`. |
| `%LOCALAPPDATA%\LiveTyper\models\` | The model files (default folder). |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | The `LiveTyper` value, if `startup_method = "registry"`. |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\LiveTyper.lnk` | The shortcut, if `startup_method = "startup_folder"`. |

Each Dictation writes one line to the log: the audio length, where the speech starts, where the first word showed, the number of words, the model load time, the Recast times, and the paste result. The lines "pre-roll" and "post-roll" give the audio that a Dictation got from before the push and after the release.

## Testing

Windows and Linux CI run the default tests in both CPU-only and Vulkan builds.
The shared Dictation tests cover short taps, Escape, follow-up dictation, release deadlines,
and fallback text selection. GNOME portal tests also cover both Ctrl+Space release orders, repeat events, and stale Shell responses. Run the same cases on either platform with
`cargo test --locked --no-default-features dictation::tests`.

The GTK Scratch Pad is the design reference. The GTK and Windows renderers use the
dimensions and colors in `src/pad_style.rs`. Keep the GNOME Shell styles in
`data/gnome-shell/` aligned with those values. Compare the same draft on all three
desktops and check the corners, text wrap, and peak meter at normal and high display scaling.

Run the unit tests. They need no models and no microphone:

```
cargo test
```

Run the tests that need the models (download the models first) or the real microphone. A test that needs the models and does not find them writes "SKIP" and passes:

```
cargo test -- --ignored --nocapture
```

`tests/linux/fix_word.sh` tests the "Fix a word" panel and a fix in an app with real key presses, in a headless compositor. It does not touch your desktop.

Some of these tests in detail:

- **Live writing test:** plays a 30 s clip into the engine at the speed of speech, and checks that the words show one or two at a time, that the Recasts check them soon, and that no checked (white) word changes before the release. It writes a video of the Scratch Pad with the audio, and a timeline, into `target\live-writing\` (the video needs `ffmpeg` on the PATH).

  ```
  cargo test live_writing -- --ignored --nocapture
  ```

- **Short Dictations:** how soon the first word of a short Dictation shows, and its final text.

  ```
  cargo test short_dictations -- --ignored --nocapture
  ```

- **Final Recast replay:** compares the draft at release, completed correction, and text that would be selected at the Windows and Linux deadlines. It reports word errors, punctuation, and timings. Generate the WAV fixtures below and use the same files and model checksums for baseline and candidate runs. The replay prints fixture text to the test console.
  Set `LIVETYPER_REPLAY_FORCE_ERROR=1` in the test environment to discard the final decoder result and exercise the fallback with the same decoding work and captured audio.

  ```
  cargo test --locked recast_replay -- --ignored --nocapture
  ```

- **Microphone:** how the real microphone starts, and the three `microphone_open` values with the real microphone. No audio is saved.

  ```
  cargo test microphone_ -- --ignored --nocapture
  ```

Make test audio with the Windows built-in voice. The script writes 16 kHz mono WAV files into `tests\fixtures\`:

```
powershell -ExecutionPolicy Bypass -File scripts\make-test-audio.ps1
```

Test the full app without speaking. Set `LIVETYPER_TEST_AUDIO` to a 16 kHz mono 16-bit WAV file. During a Dictation, LiveTyper then plays this file in place of the microphone:

```
$env:LIVETYPER_TEST_AUDIO = "tests\fixtures\tts-15s.wav"
cargo run --release
```

`scripts\e2e-test.ps1` tests the release build end to end with real key events: it starts LiveTyper with `LIVETYPER_TEST_AUDIO`, opens a test window, holds the Talk Key, reads the pasted text, and checks the clipboard, Escape, and the Alt-held paste cases. It prints a pass or fail for each case and exits with 1 on a failure. It uses the keyboard and clipboard of the desktop it runs on.

To keep your desktop free, run it in Windows Sandbox instead:

```powershell
.\scripts\e2e-sandbox.ps1
```

This builds the CPU-only release, starts a disposable sandbox with no network and no shared clipboard, runs the test there, and prints the verdict. The results, screenshots and app log go to `target\e2e-sandbox\<time>\results`. Windows Sandbox must be on (Windows 11 Pro or Enterprise; `Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All` in an elevated PowerShell, then restart). The sandbox has no Vulkan GPU, so the Vulkan build still needs a run on the desktop. See the help at the top of each script.

Measure the model speed with the spike example. The results of the first run are in [docs/research/2026-11-01-spike-results.md](docs/research/2026-11-01-spike-results.md):

```
cargo run --release --example spike -- --right 6 --live-threads 1 --recast-threads 3 tests\fixtures\tts-15s.wav
```

## Design decisions

- [ADR 0001: No network connections at runtime](docs/adr/0001-no-network-at-runtime.md)
- [ADR 0002: A streaming model for live words, and a second model for the recast loop](docs/adr/0002-streaming-model-plus-recast-loop.md)
- [ADR 0003: Paste the final Draft; do not type live into the Target Text Box](docs/adr/0003-paste-final-draft-not-live-keystrokes.md)
- [ADR 0004: NeMo-Speech.cpp as the speech runtime](docs/adr/0004-nemo-speech-cpp-runtime.md) (superseded)
- [ADR 0005: transcribe-cpp as the speech runtime](docs/adr/0005-transcribe-cpp-runtime.md)
- [ADR 0006: Approximate times for live words](docs/adr/0006-approximate-times-for-live-words.md) (partly replaced by ADR 0007)
- [ADR 0007: A Recast checks only settled audio](docs/adr/0007-recast-checks-only-settled-audio.md)
- [ADR 0008: The Talk Key through a low-level keyboard hook](docs/adr/0008-talk-key-through-a-keyboard-hook.md)
- [ADR 0009: The microphone stays open, with a pre-roll and a post-roll](docs/adr/0009-open-microphone-with-pre-roll.md)
- [ADR 0010: The Text Trace stays in memory, and the user exports only what they choose](docs/adr/0010-text-trace-memory-only-opt-in-export.md)

The words of the project are in [GLOSSARY.md](GLOSSARY.md).

## Credits and licenses

- [transcribe-cpp](https://crates.io/crates/transcribe-cpp) (MIT): the speech runtime.
- [Handy](https://github.com/cjpais/Handy) (MIT): `src/paste.rs` is a port of its reliable paste algorithm for Windows.
- [OpenWhispr](https://github.com/OpenWhispr/openwhispr) (MIT): `src/terminals.rs` uses its lists of terminal window classes and exe names.
- NVIDIA Nemotron Speech Streaming EN 0.6B: NVIDIA Open Model License.
- NVIDIA Parakeet TDT 0.6B v3: CC-BY-4.0.
- The GGUF files of the two models are conversions by the Handy project (`handy-computer` on Hugging Face).
