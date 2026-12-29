LiveTyper brings local dictation to Windows x64, KDE Wayland, and Ubuntu 26.04 GNOME.

Choose a download for your desktop:
- Windows: use the Setup exe for Vulkan acceleration, or the CpuOnly Setup exe if you do not have a Vulkan loader.
- Ubuntu 26.04 GNOME: install the amd64 .deb with apt. It includes the Scratch Pad extension for GNOME Shell 50. Run livetyper-download-models, sign out and back in, then enable livetyper@franklima260.github.io.
- KDE Wayland: the Linux CpuOnly archive contains a binary built on Ubuntu 26.04. It requires compatible glibc 2.43+, GTK 4.22+, GTK4 Layer Shell and ALSA libraries, plus the keyboard/ydotool setup documented in the README. Older distributions should build from source.

The Linux downloads use CPU speech recognition. The Windows Vulkan build needs a compatible Vulkan driver. All builds need an x86-64 CPU with AVX2. Speech models are downloaded separately (about 1.4 GB) and checked against SHA-256 hashes.

This version fixes the first Dictation after start pasting nothing on Windows with Vulkan (issue #9): LiveTyper now compiles the GPU shaders while the models load. On Windows it also waits for the final Recast after a cold load instead of pasting a rough Draft, waits for Alt or Win to be released before pasting, lets Escape cancel a paste that is still waiting, and no longer leaves the dictated text on the clipboard after a paste.

Windows and Linux now share a tray icon with Pause/Resume, a muted icon with the reason when LiveTyper cannot dictate, and a Text Trace: an opt-in, memory-only record of recent Dictations that helps find the cause of double spaces or odd formatting, with a selective export to a private folder. Text Trace is off by default; the README explains how to use it safely. Linux also gets Paste Last Dictation, start at login, Scratch Pad placement, KDE follow-up spacing, and lower capture and dictation overhead. Windows gets an app icon.

Quit LiveTyper before updating. Keep your settings and models. After an Ubuntu update, sign out and back in to reload the extension. A per-user extension copy takes precedence over the packaged copy and must be updated too. See the README for full installation and update instructions.

Windows installers are unsigned, so Windows may display a publisher warning. SHA256SUMS provides the download checksums.
