//! An isolated application identity for end-to-end desktop benchmarks.
//! Uses production code and settings; scripts/performance-desktop.py supplies a test field.
//! Linux only: on Windows, settings.rs needs the Windows hotkey and paste modules, and the
//! harness drives the Linux desktop. The modules are therefore compiled on Linux only.
#![allow(dead_code)]
#[cfg(target_os = "linux")]
#[path = "../src/audio.rs"]
mod audio;
#[cfg(target_os = "linux")]
#[path = "../src/dictation.rs"]
mod dictation;
#[cfg(target_os = "linux")]
#[path = "../src/draft.rs"]
mod draft;
#[cfg(target_os = "linux")]
#[path = "../src/engine.rs"]
mod engine;
#[cfg(target_os = "linux")]
#[path = "../src/linux_hotkey.rs"]
mod hotkey;
#[cfg(target_os = "linux")]
#[path = "../src/icon_shape.rs"]
mod icon_shape;
#[cfg(target_os = "linux")]
#[path = "../src/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
#[path = "../src/logging.rs"]
mod logging;
#[cfg(target_os = "linux")]
#[path = "../src/meter.rs"]
mod meter;
#[cfg(target_os = "linux")]
#[path = "../src/pad_style.rs"]
mod pad_style;
#[cfg(target_os = "linux")]
#[path = "../src/paths.rs"]
mod paths;
#[cfg(target_os = "linux")]
#[path = "../src/resample.rs"]
mod resample;
#[cfg(target_os = "linux")]
#[path = "../src/settings.rs"]
mod settings;
#[cfg(target_os = "linux")]
#[path = "../src/trace.rs"]
mod trace;
#[path = "../src/words.rs"]
mod words;

#[cfg(target_os = "linux")]
fn main() {
    logging::init();
    log::info!("desktop benchmark started");
    let (settings, warning) = settings::load_or_create();
    linux::run_with_id(
        settings,
        warning,
        "io.github.franklima260.LiveTyper.Performance",
    )
    .expect("desktop benchmark");
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The desktop performance harness requires Linux.");
}
