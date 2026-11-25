//! Compare the former full-recording/copy lifecycle with fixed-prefix release.
#![allow(dead_code)]
#[path = "../src/audio.rs"]
mod audio;
#[path = "../src/meter.rs"]
mod meter;
#[path = "../src/resample.rs"]
mod resample;

use std::{
    hint::black_box,
    io::{self, Write},
    thread,
    time::Duration,
};

fn stage(label: &str) {
    println!("{label}");
    io::stdout().flush().unwrap();
    thread::sleep(Duration::from_millis(300));
}

fn main() {
    let windowed = std::env::args().nth(1).as_deref() == Some("windowed");
    let buffer = audio::AudioBuffer::default();
    let second = vec![0.01; audio::SAMPLE_RATE];
    stage("BEGIN\taudio-storage");
    let mut summaries = Vec::new();
    for seconds in 1_usize..=1800 {
        buffer.push(black_box(&second));
        if windowed {
            // Emulate a fixed boundary that advances by five seconds, keeping
            // seventeen seconds of live/Recast context. Actual engine coverage
            // is supplied by the long real-model integration test and corpus.
            let fixed = seconds.saturating_sub(17) / 5 * 5 * audio::SAMPLE_RATE;
            buffer.discard_before(fixed, |old| {
                summaries
                    .extend(old.chunks(audio::SAMPLE_RATE / 10).map(|chunk| {
                        chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32
                    }));
            });
        }
    }
    buffer.close();
    stage("STORAGE\tfilled");
    if windowed {
        buffer.with_samples(|samples| {
            black_box(samples);
            stage("STORAGE\tborrowed-finish");
        });
    } else {
        let copied = buffer.copy_range(0, buffer.len());
        black_box(&copied);
        stage("STORAGE\tcopied-finish");
    }
    black_box(&summaries);
    println!(
        "RETAINED\t{}\t{}",
        buffer.len(),
        buffer.with_samples(|s| s.len())
    );
    stage("END\taudio-storage");
}
