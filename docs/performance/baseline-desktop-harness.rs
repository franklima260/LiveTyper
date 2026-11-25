//! An isolated application identity for end-to-end desktop benchmarks.
//! Uses production code and settings; scripts/performance-desktop.py supplies a test field.
#![allow(dead_code)]
#[path = "../src/audio.rs"]
mod audio;
#[path = "../src/dictation.rs"]
mod dictation;
#[path = "../src/draft.rs"]
mod draft;
#[path = "../src/engine.rs"]
mod engine;
#[cfg(target_os = "linux")]
#[path = "../src/linux_hotkey.rs"]
mod hotkey;
#[path = "../src/icon_shape.rs"]
mod icon_shape;
#[cfg(target_os = "linux")]
#[path = "../src/linux.rs"]
mod linux;
#[path = "../src/logging.rs"]
mod logging;
#[path = "../src/meter.rs"]
mod meter;
#[path = "../src/pad_style.rs"]
mod pad_style;
#[path = "../src/paths.rs"]
mod paths;
#[path = "../src/resample.rs"]
mod resample;
#[path = "../src/settings.rs"]
mod settings;
#[path = "../src/trace.rs"]
mod trace;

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
