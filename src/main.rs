// No console window in release builds. Debug builds keep it, so the log also shows there.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
mod audio;
#[cfg(windows)]
mod autostart;
mod dictation;
mod draft;
mod engine;
#[cfg(windows)]
mod hotkey;
#[cfg(target_os = "linux")]
#[path = "linux_hotkey.rs"]
mod hotkey;
#[cfg(windows)]
mod icon;
mod icon_shape;
#[cfg(target_os = "linux")]
mod linux;
mod logging;
mod meter;
#[cfg(test)]
mod model_tests;
mod pad_style;
#[cfg(windows)]
mod paste;
mod paths;
#[cfg(windows)]
mod read_back;
mod resample;
#[cfg(windows)]
mod scratch_pad;
mod settings;
#[cfg(windows)]
mod terminals;
mod trace;
#[cfg(windows)]
mod trace_window;
#[cfg(windows)]
mod tray;
mod words;

#[cfg(windows)]
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
#[cfg(windows)]
use windows::Win32::System::Threading::CreateMutexW;
#[cfg(windows)]
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
#[cfg(windows)]
use windows::core::w;

#[cfg(windows)]
fn main() {
    // The installer sets how LiveTyper starts with Windows: `--startup=registry`,
    // `--startup=startup_folder` or `--startup=off`. This changes the settings file and exits.
    if let Some(choice) =
        std::env::args().find_map(|a| a.strip_prefix("--startup=").map(str::to_owned))
    {
        logging::init();
        std::process::exit(match set_startup(&choice) {
            Ok(()) => 0,
            Err(e) => {
                log::error!("--startup={choice}: {e}");
                1
            }
        });
    }
    // `--text-trace` opens the Text Trace window, in the LiveTyper that already runs if there is one.
    let open_trace = std::env::args().any(|a| a == "--text-trace");
    let Some(_instance) = single_instance() else {
        if open_trace {
            app::open_text_trace_in_running_app();
        }
        return;
    };
    // Sharp text on high-DPI screens; the Scratch Pad scales itself.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    logging::init();
    log::info!("LiveTyper {} started", env!("CARGO_PKG_VERSION"));

    let (settings, warning) = settings::load_or_create();
    if let Err(error) = autostart::apply(settings.start_with_windows, settings.startup_method) {
        log::error!("autostart: {error}");
    }

    if let Err(e) = app::run(settings, warning, open_trace) {
        log::error!("app: {e}");
    }
    log::info!("LiveTyper stopped");
}

#[cfg(windows)]
fn set_startup(choice: &str) -> Result<(), String> {
    let values: &[(&str, &str)] = match choice {
        "registry" => &[
            ("start_with_windows", "true"),
            ("startup_method", "\"registry\""),
        ],
        "startup_folder" => &[
            ("start_with_windows", "true"),
            ("startup_method", "\"startup_folder\""),
        ],
        "off" => &[("start_with_windows", "false")],
        _ => return Err("use registry, startup_folder or off".into()),
    };
    let settings = settings::set_values(values)?;
    autostart::apply(settings.start_with_windows, settings.startup_method)?;
    log::info!("start with Windows set to {choice}");
    Ok(())
}

/// Returns a handle that marks this process as the running LiveTyper, or `None` if one is already running.
/// The handle must stay open until the process ends.
#[cfg(windows)]
fn single_instance() -> Option<HANDLE> {
    let handle = unsafe { CreateMutexW(None, true, w!("Local\\LiveTyper.SingleInstance")) }.ok()?;
    (unsafe { GetLastError() } != ERROR_ALREADY_EXISTS).then_some(handle)
}

#[cfg(target_os = "linux")]
fn main() {
    logging::init();
    log::info!("LiveTyper {} started", env!("CARGO_PKG_VERSION"));
    let (settings, warning) = settings::load_or_create();
    if let Err(error) = linux::run(settings, warning) {
        log::error!("app: {error}");
        eprintln!("LiveTyper: {error}");
        std::process::exit(1);
    }
}
