//! Reproducible Linux benchmark of the production capture, keyboard and speech engine.
//! See scripts/performance.py. Only use public/generated speech fixtures.
#![allow(dead_code)]
#[path = "../src/audio.rs"]
mod audio;
#[path = "../src/draft.rs"]
mod draft;
#[path = "../src/engine.rs"]
mod engine;
#[cfg(target_os = "linux")]
#[path = "../src/linux_hotkey.rs"]
mod hotkey;
#[path = "../src/meter.rs"]
mod meter;
#[path = "../src/resample.rs"]
mod resample;
#[path = "../src/trace.rs"]
mod trace;
#[path = "../src/words.rs"]
mod words;

use audio::{AudioBuffer, SAMPLE_RATE};
use engine::{Engine, EngineConfig, EngineEvent};
use std::{
    io::{self, Write},
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

struct Logger;
impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        eprintln!("{} {}", record.level(), record.args());
    }
    fn flush(&self) {}
}

fn report(line: impl std::fmt::Display) {
    println!("{line}");
    io::stdout().flush().unwrap();
}

fn wav(path: &Path) -> (u32, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let s = reader.spec();
    assert_eq!((s.channels, s.bits_per_sample), (1, 16));
    (
        s.sample_rate,
        reader
            .samples::<i16>()
            .map(|s| s.unwrap() as f32 / 32768.0)
            .collect(),
    )
}

fn main() {
    log::set_logger(&Logger).unwrap();
    log::set_max_level(log::LevelFilter::Info);
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("idle") => {
            let open = args[2] == "open";
            let _capture = audio::Capture::new(
                String::new(),
                if open {
                    audio::KeepOpen::Always
                } else {
                    audio::KeepOpen::Never
                },
                |e| panic!("capture: {e}"),
            );
            #[cfg(target_os = "linux")]
            let _keys = hotkey::Hotkeys::new("Ctrl+Shift+F12", |_| {}).unwrap();
            thread::sleep(Duration::from_secs(2));
            report(format!("BEGIN\tidle-{}", args[2]));
            thread::sleep(Duration::from_secs(args[3].parse().unwrap()));
            report("END\tidle");
        }
        Some("resample") => {
            for rate in [48000, 44100, 32000, 16000] {
                let input: Vec<f32> = (0..rate / 100).map(|i| (i as f32 * 0.04).sin()).collect();
                let mut resampler = resample::Resampler::new(rate, 16000);
                let mut out = Vec::new();
                report(format!("BEGIN\tresample-{rate}"));
                let start = Instant::now();
                for _ in 0..6000 {
                    out.clear();
                    resampler.process(std::hint::black_box(&input), &mut out);
                    std::hint::black_box(&out);
                }
                report(format!(
                    "RESAMPLE\t{rate}\t{:.6}",
                    start.elapsed().as_secs_f64()
                ));
                report("END\tresample");
            }
        }
        Some("engine") => {
            let models_dir = args[2].clone().into();
            let corpus = Path::new(&args[3]);
            let live_threads = std::env::var("BENCH_LIVE_THREADS")
                .unwrap_or("0".into())
                .parse()
                .unwrap();
            let recast_threads = std::env::var("BENCH_RECAST_THREADS")
                .unwrap_or("0".into())
                .parse()
                .unwrap();
            if std::env::var_os("BENCH_CPU").is_some() {
                transcribe_cpp::init_backends_with(None::<&Path>, transcribe_cpp::BackendMask::CPU)
                    .unwrap();
            }
            let (tx, rx) = mpsc::channel();
            let engine = Engine::new(
                EngineConfig {
                    models_dir,
                    words_file: Default::default(),
                    lookahead_ms: 480,
                    recast_interval: Duration::from_millis(500),
                    recast_window_ms: 15000,
                    live_threads,
                    recast_threads,
                    text_trace: std::env::var_os("BENCH_TRACE").is_some(),
                },
                move |e| {
                    let _ = tx.send((Instant::now(), e));
                },
            );
            let names: Vec<_> = std::fs::read_to_string(corpus.join("clips.txt"))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect();
            for (i, name) in names.iter().enumerate() {
                if std::env::var("BENCH_FILTER").is_ok_and(|f| !name.contains(&f)) {
                    continue;
                }
                let suffix = if std::env::var_os("BENCH_CAPTURE_48K").is_some() {
                    "48k.wav"
                } else {
                    "wav"
                };
                let (rate, samples) = wav(&corpus.join(format!("{name}.{suffix}")));
                let audio = Arc::new(AudioBuffer::default());
                let generation = i as u64 + 1;
                let start = Instant::now();
                report(format!("BEGIN\t{name}"));
                engine.start(generation, audio.clone());
                // An independent feeder keeps capture real-time even while inference is busy.
                let feeder = thread::spawn(move || {
                    let block_ms: u64 = std::env::var("BENCH_CAPTURE_BLOCK_MS")
                        .unwrap_or("20".into())
                        .parse()
                        .unwrap();
                    assert!((1..=1000).contains(&block_ms));
                    let block_samples: usize = std::env::var("BENCH_CAPTURE_BLOCK_FRAMES")
                        .map(|n| n.parse().unwrap())
                        .unwrap_or(rate as usize * block_ms as usize / 1000);
                    assert!((1..=rate as usize).contains(&block_samples));
                    let mut resampler = resample::Resampler::new(rate, SAMPLE_RATE as u32);
                    let mut output = Vec::new();
                    for (j, chunk) in samples.chunks(block_samples).enumerate() {
                        output.clear();
                        resampler.process(chunk, &mut output);
                        audio.push(&output);
                        thread::sleep(
                            (start
                                + Duration::from_secs_f64(
                                    (j + 1) as f64 * block_samples as f64 / rate as f64,
                                ))
                            .saturating_duration_since(Instant::now()),
                        );
                    }
                    audio.close();
                    Instant::now()
                });
                let mut release = None;
                loop {
                    if release.is_none() && feeder.is_finished() {
                        release = Some(Instant::now());
                        engine.stop(generation);
                        report(format!("RELEASE\t{name}"));
                    }
                    if let Ok((at, event)) = rx.recv_timeout(Duration::from_millis(5)) {
                        match event {
                            EngineEvent::Error { message, .. } => panic!("{message}"),
                            EngineEvent::Draft { view, .. } => report(format!(
                                "DRAFT\t{name}\t{}\t{}\t{}",
                                at.duration_since(start).as_millis(),
                                view.checked,
                                view.unchecked
                            )),
                            EngineEvent::Final { text, stats, .. } => {
                                let release = release.expect("Final before Stop");
                                report(format!(
                                    "RESULT\t{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                                    stats.audio_ms,
                                    stats.load_ms.map_or(-1, |v| v as i128),
                                    stats.first_text_ms.map_or(-1, |v| v as i128),
                                    at.duration_since(release).as_millis(),
                                    stats.recasts,
                                    stats.recast_total_ms,
                                    stats.final_selection.as_str(),
                                    text,
                                    stats.final_recast_ms.map_or(-1, |v| v as i128),
                                    stats.preview_cancel_ms.map_or(-1, |v| v as i128),
                                    stats.retained_audio_ms
                                ));
                                if let Some(trace) = &stats.trace {
                                    for step in &trace.steps {
                                        if let trace::Step::Recast {
                                            last,
                                            boundary_ms,
                                            start_ms,
                                            end_ms,
                                            words,
                                            after,
                                            ..
                                        } = step
                                        {
                                            let timed = |words: &[draft::TimedWord]| {
                                                words
                                                    .iter()
                                                    .map(|w| {
                                                        format!(
                                                            "{}@{}:{}",
                                                            w.text, w.t0_ms, w.t1_ms
                                                        )
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join(" ")
                                            };
                                            report(format!(
                                                "TRACE\t{name}\t{last}\t{boundary_ms}\t{start_ms}\t{end_ms}\t{}\t{}\t{}",
                                                words
                                                    .as_ref()
                                                    .map(|w| timed(w))
                                                    .unwrap_or_default(),
                                                after.fixed.join(" "),
                                                timed(&after.checked)
                                            ));
                                        }
                                    }
                                }
                                break;
                            }
                            _ => {}
                        }
                    }
                    assert!(
                        start.elapsed() < Duration::from_secs(180),
                        "Dictation timed out"
                    );
                }
                feeder.join().unwrap();
                report(format!("END\t{name}"));
            }
            report("BEGIN\tunload");
            engine.unload();
            thread::sleep(Duration::from_secs(3));
            report("END\tunload");
        }
        Some("reference") => {
            let models = Path::new(&args[2]);
            let corpus = Path::new(&args[3]);
            transcribe_cpp::init_backends_default().unwrap();
            let model = transcribe_cpp::Model::load(models.join(engine::RECAST_MODEL)).unwrap();
            let mut session = model
                .session_with(&transcribe_cpp::SessionOptions {
                    n_threads: 3,
                    ..Default::default()
                })
                .unwrap();
            for name in std::fs::read_to_string(corpus.join("clips.txt"))
                .unwrap()
                .lines()
            {
                let (rate, input) = wav(&corpus.join(format!("{name}.48k.wav")));
                let mut resampler = resample::Resampler::new(rate, SAMPLE_RATE as u32);
                let mut samples = Vec::new();
                resampler.process(&input, &mut samples);
                let result = session
                    .run(
                        &samples,
                        &transcribe_cpp::RunOptions {
                            timestamps: transcribe_cpp::TimestampKind::Word,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                for word in result.words {
                    report(format!(
                        "REF\t{name}\t{}\t{}\t{}",
                        word.t0_ms,
                        word.t1_ms,
                        word.text.trim()
                    ));
                }
            }
        }
        _ => panic!("idle open|closed SECONDS; resample; engine MODELS CORPUS"),
    }
}
