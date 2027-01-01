//! Tests of the speech engine with the real models and recorded speech (tests/fixtures).
//!
//! The tests that need the models are ignored by default. Run them with:
//!
//!     cargo test -- --ignored --nocapture
//!
//! They use the models in the default folder (`%LOCALAPPDATA%\LiveTyper\models`). If the models are
//! not there, each test prints a note and stops without a failure. The tests run one at a time, so
//! that only one engine uses the CPU and the timings are correct.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{AudioBuffer, SAMPLE_RATE};
use crate::draft::DraftView;
use crate::engine::{Engine, EngineConfig, EngineEvent, LIVE_MODEL, RECAST_MODEL, Stats};
use crate::settings::Settings;

/// The highest word error rate that a test accepts.
const MAX_WER: f64 = 0.10;
/// The audio goes into the buffer in 100 ms chunks, as the microphone gives it.
const CHUNK: usize = SAMPLE_RATE / 10;
/// The longest time from the release to the Final event. It is long because a slow PC can run the tests.
const FINAL_TIMEOUT: Duration = Duration::from_secs(120);

/// Only one test at a time can use the models.
static MODELS: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    MODELS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The engine settings of the app, with the models in `models_dir`.
/// `LIVETYPER_TEST_LIVE_THREADS` and `LIVETYPER_TEST_RECAST_THREADS` override the thread counts,
/// for example to compare Recast threads on a machine limited to the Minimum Device's 4 cores.
fn config(models_dir: PathBuf) -> EngineConfig {
    let settings = Settings::default();
    let threads = |name: &str, default: u32| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    EngineConfig {
        models_dir,
        words_file: PathBuf::new(),
        lookahead_ms: settings.lookahead_ms,
        recast_interval: Duration::from_millis(settings.recast_interval_ms.into()),
        recast_window_ms: i64::from(settings.recast_window_s) * 1000,
        live_threads: threads("LIVETYPER_TEST_LIVE_THREADS", settings.live_threads),
        recast_threads: threads("LIVETYPER_TEST_RECAST_THREADS", settings.recast_threads),
        // Exercise the Text Trace hooks; they must not change the decode.
        text_trace: true,
    }
}

/// The models folder, or `None` (with a note) if a model file is missing.
fn models_dir_or_skip(test: &str) -> Option<PathBuf> {
    let dir = Settings::default().models_dir();
    if dir.join(LIVE_MODEL).is_file() && dir.join(RECAST_MODEL).is_file() {
        Some(dir)
    } else {
        println!(
            "SKIP {test}: the models are not in {}. See Model setup in the README.",
            dir.display()
        );
        None
    }
}

/// An engine and the events that it sends, each with the time that it came.
struct Rig {
    engine: Engine,
    events: Receiver<(Instant, EngineEvent)>,
}

impl Rig {
    fn new(models_dir: PathBuf) -> Rig {
        Self::with_config(config(models_dir))
    }

    fn with_config(config: EngineConfig) -> Rig {
        let (sender, events) = mpsc::channel();
        let engine = Engine::new(config, move |event| {
            let _ = sender.send((Instant::now(), event));
        });
        Rig { engine, events }
    }
}

#[test]
#[ignore = "needs the models and replays a long recording in real time"]
fn fixed_audio_is_released_without_losing_words_or_onset_statistics() {
    let dir = Settings::default().models_dir();
    assert!(dir.join(LIVE_MODEL).is_file() && dir.join(RECAST_MODEL).is_file());
    let _lock = one_at_a_time();
    let mut config = config(dir);
    config.text_trace = false;
    let rig = Rig::with_config(config);
    let (samples, expected) = fixture("tts-60s");
    let expected_onset = crate::engine::speech_onset_ms(&samples);
    let heard = dictate(&rig, 1, &samples, Feed::RealTime).expect("a Final event");
    assert!(word_error_rate(&expected, &heard.text) <= MAX_WER);
    assert!(heard.stats.audio_ms >= 40_000);
    assert!(
        heard.stats.retained_audio_ms < 30_000,
        "{} ms retained",
        heard.stats.retained_audio_ms
    );
    assert_eq!(heard.stats.speech_onset_ms, expected_onset);
    assert!(heard.stats.trace.is_none());
}

/// The samples of a 16 kHz mono 16-bit WAV file in tests/fixtures, and the text that it speaks.
fn fixture(name: &str) -> (Vec<f32>, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    recording(&dir, name)
}

/// As `fixture`, for `name`.wav and `name`.txt in `dir`.
fn recording(dir: &Path, name: &str) -> (Vec<f32>, String) {
    let wav = dir.join(format!("{name}.wav"));
    let mut reader = hound::WavReader::open(&wav).expect("open the WAV fixture");
    let spec = reader.spec();
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.bits_per_sample),
        (1, SAMPLE_RATE as u32, 16),
        "{} must be 16 kHz mono 16-bit",
        wav.display()
    );
    let samples = reader
        .samples::<i16>()
        .map(|s| f32::from(s.expect("read a WAV sample")) / 32768.0)
        .collect();
    let text = std::fs::read_to_string(dir.join(format!("{name}.txt"))).expect("read the text");
    (samples, text.trim().to_owned())
}

fn generation_of(event: &EngineEvent) -> u64 {
    match event {
        EngineEvent::Loading { generation }
        | EngineEvent::Ready { generation }
        | EngineEvent::Draft { generation, .. }
        | EngineEvent::Final { generation, .. }
        | EngineEvent::Error { generation, .. } => *generation,
    }
}

/// How the audio goes into the buffer.
#[derive(Clone, Copy, PartialEq)]
enum Feed {
    /// All audio at once, then the release.
    AllAtOnce,
    /// 100 ms chunks at the speed of speech, then the release.
    RealTime,
}

/// The result of one Dictation.
struct Heard {
    text: String,
    stats: Stats,
    /// The Draft events of the Dictation, in order.
    drafts: Vec<DraftView>,
    /// How many of `drafts` came before the release of the Talk Key.
    drafts_before_release: usize,
    /// The time from the release to the Final event.
    release_to_final: Duration,
}

impl Heard {
    fn last_draft_before_release(&self) -> Option<&DraftView> {
        self.drafts[..self.drafts_before_release].last()
    }
}

/// Runs one Dictation of `samples` and waits for its Final event.
fn dictate(rig: &Rig, generation: u64, samples: &[f32], feed: Feed) -> Result<Heard, String> {
    let audio = Arc::new(AudioBuffer::default());
    rig.engine.start(generation, audio.clone());
    match feed {
        Feed::AllAtOnce => audio.push(samples),
        Feed::RealTime => {
            let started = Instant::now();
            for (i, chunk) in samples.chunks(CHUNK).enumerate() {
                audio.push(chunk);
                let due = started + Duration::from_millis(100 * (i as u64 + 1));
                thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        }
    }

    // All events in the channel now came before the release.
    let mut events: Vec<EngineEvent> = rig.events.try_iter().map(|(_, event)| event).collect();
    let before_release = events.len();
    audio.close();
    rig.engine.stop(generation);
    let released = Instant::now();

    let deadline = released + FINAL_TIMEOUT;
    let release_to_final = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rig.events.recv_timeout(left) {
            Ok((_, event)) => {
                let done = generation_of(&event) == generation
                    && matches!(event, EngineEvent::Final { .. } | EngineEvent::Error { .. });
                events.push(event);
                if done {
                    break released.elapsed();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "no Final event in {FINAL_TIMEOUT:?} after the release"
                ));
            }
            Err(RecvTimeoutError::Disconnected) => return Err("the engine stopped".into()),
        }
    };

    let mut drafts = Vec::new();
    let mut drafts_before_release = 0;
    for (i, event) in events.into_iter().enumerate() {
        if generation_of(&event) != generation {
            continue;
        }
        match event {
            EngineEvent::Draft { view, .. } => {
                drafts.push(view);
                if i < before_release {
                    drafts_before_release = drafts.len();
                }
            }
            EngineEvent::Final { text, stats, .. } => {
                return Ok(Heard {
                    text,
                    stats,
                    drafts,
                    drafts_before_release,
                    release_to_final,
                });
            }
            EngineEvent::Error { message, .. } => return Err(message),
            EngineEvent::Loading { .. } | EngineEvent::Ready { .. } => {}
        }
    }
    unreachable!("the loop above stops at a Final or an Error event")
}

fn report(name: &str, heard: &Heard, wer: f64) {
    let s = &heard.stats;
    println!(
        "{name}: WER {:.1}% | audio {} ms, load {:?} ms, first text {:?} ms, recasts {} ({} ms), \
         final Recast {:?} ms, release to Final {} ms, Draft events {}",
        wer * 100.0,
        s.audio_ms,
        s.load_ms,
        s.first_text_ms,
        s.recasts,
        s.recast_total_ms,
        s.final_recast_ms,
        heard.release_to_final.as_millis(),
        heard.drafts.len()
    );
    println!("{name}: heard \"{}\"", heard.text);
}

// ----- Word error rate -----

/// Small numbers as words, so that "9:30" and "nine thirty" are the same words.
fn number_words(n: u32) -> Vec<String> {
    const ONES: &str = "zero one two three four five six seven eight nine ten eleven twelve \
                        thirteen fourteen fifteen sixteen seventeen eighteen nineteen";
    const TENS: &str = "- - twenty thirty forty fifty sixty seventy eighty ninety";
    let one = |i: u32| ONES.split_whitespace().nth(i as usize).unwrap().to_owned();
    let ten = |i: u32| TENS.split_whitespace().nth(i as usize).unwrap().to_owned();
    match n {
        0..20 => vec![one(n)],
        20..100 if n.is_multiple_of(10) => vec![ten(n / 10)],
        20..100 => vec![ten(n / 10), one(n % 10)],
        _ => vec![n.to_string()],
    }
}

/// The words of `text` in lower case, without punctuation, with numbers below 100 as words.
fn normal_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for raw in text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}')) {
        let word: String = raw
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        if word.is_empty() {
            continue;
        }
        match word.parse::<u32>() {
            // The "00" of "9:00" is not spoken.
            Ok(0) if word.len() > 1 => {}
            Ok(n) => words.extend(number_words(n)),
            Err(_) => words.push(word),
        }
    }
    words
}

/// Word-level edit distance divided by the number of reference words.
fn word_error_rate(reference: &str, hypothesis: &str) -> f64 {
    let r = normal_words(reference);
    let h = normal_words(hypothesis);
    let mut previous: Vec<usize> = (0..=h.len()).collect();
    for (i, rw) in r.iter().enumerate() {
        let mut current = vec![i + 1; h.len() + 1];
        for (j, hw) in h.iter().enumerate() {
            current[j + 1] = (previous[j] + usize::from(rw != hw))
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }
        previous = current;
    }
    previous[h.len()] as f64 / r.len().max(1) as f64
}

#[test]
fn word_error_rate_ignores_case_punctuation_and_number_form() {
    assert_eq!(word_error_rate("Hello, world.", "hello world"), 0.0);
    assert_eq!(word_error_rate("at nine thirty", "At 9:30."), 0.0);
    assert_eq!(word_error_rate("twenty one", "21"), 0.0);
    assert_eq!(word_error_rate("a b c d", "a x c d"), 0.25);
    assert_eq!(word_error_rate("a b c d", "a c d"), 0.25);
    assert_eq!(word_error_rate("a b", "a b c d"), 1.0);
    assert_eq!(word_error_rate("", ""), 0.0);
}

// ----- Engine tests -----

#[test]
#[ignore = "needs the models"]
fn final_text_of_each_fixture_is_accurate() {
    let Some(dir) = models_dir_or_skip("final_text_of_each_fixture_is_accurate") else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let mut failures = Vec::new();
    for (generation, name) in (1..).zip(["tts-05s", "tts-15s", "tts-30s", "tts-60s"]) {
        let (samples, expected) = fixture(name);
        let heard = match dictate(&rig, generation, &samples, Feed::AllAtOnce) {
            Ok(heard) => heard,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let wer = word_error_rate(&expected, &heard.text);
        report(name, &heard, wer);
        if wer > MAX_WER {
            failures.push(format!("{name}: WER {:.1}%", wer * 100.0));
        }
    }
    assert!(failures.is_empty(), "failures: {failures:?}");
}

#[test]
#[ignore = "needs the models"]
fn drafts_come_before_the_final_text_in_real_time() {
    let Some(dir) = models_dir_or_skip("drafts_come_before_the_final_text_in_real_time") else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let (samples, expected) = fixture("tts-15s");
    let heard = dictate(&rig, 1, &samples, Feed::RealTime).expect("a Final event");
    let wer = word_error_rate(&expected, &heard.text);
    report("tts-15s real time", &heard, wer);

    let last = heard
        .last_draft_before_release()
        .expect("Draft events before the release");
    println!("tts-15s real time: last Draft before release {last:?}");
    assert!(
        !last.full().is_empty(),
        "the last Draft before the release is empty"
    );
    assert!(heard.stats.recasts > 0, "no Recast during the Dictation");
    assert!(
        heard.stats.final_recast_ms.is_some(),
        "the time of the last Recast is not recorded"
    );
    assert!(wer <= MAX_WER, "WER {:.1}%", wer * 100.0);
}

#[test]
#[ignore = "needs the models"]
fn long_dictation_in_real_time_is_accurate() {
    let Some(dir) = models_dir_or_skip("long_dictation_in_real_time_is_accurate") else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let (samples, expected) = fixture("tts-60s");
    let heard = dictate(&rig, 1, &samples, Feed::RealTime).expect("a Final event");
    let wer = word_error_rate(&expected, &heard.text);
    report("tts-60s real time", &heard, wer);
    assert!(heard.stats.recasts > 1, "too few Recasts");
    assert!(wer <= MAX_WER, "WER {:.1}%", wer * 100.0);
}

#[test]
#[ignore = "needs the models"]
fn a_cancelled_dictation_gives_no_final_text_and_the_next_one_works() {
    let Some(dir) = models_dir_or_skip("a_cancelled_dictation_gives_no_final_text") else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let (samples, _) = fixture("tts-15s");

    // Speak for 2 s, then cancel.
    let audio = Arc::new(AudioBuffer::default());
    rig.engine.start(1, audio.clone());
    let started = Instant::now();
    for (i, chunk) in samples[..2 * SAMPLE_RATE].chunks(CHUNK).enumerate() {
        audio.push(chunk);
        let due = started + Duration::from_millis(100 * (i as u64 + 1));
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    rig.engine.cancel(1);
    audio.close();

    let deadline = Instant::now() + Duration::from_secs(3);
    while let Ok((_, event)) = rig
        .events
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        match event {
            EngineEvent::Final {
                generation, text, ..
            } => {
                panic!("Final event for generation {generation} after the Cancel: \"{text}\"")
            }
            EngineEvent::Error { message, .. } => panic!("Error event: {message}"),
            _ => {}
        }
    }

    // The next Dictation on the same engine works.
    let (samples, expected) = fixture("tts-05s");
    let heard = dictate(&rig, 2, &samples, Feed::AllAtOnce).expect("a Final event");
    let wer = word_error_rate(&expected, &heard.text);
    report("tts-05s after a Cancel", &heard, wer);
    assert!(wer <= MAX_WER, "WER {:.1}%", wer * 100.0);
}

/// After the release deadline the app pastes the Draft and can start the next Dictation while the
/// engine still runs the last Recast of the previous one. The next Dictation must not be lost.
#[test]
#[ignore = "needs the models"]
fn a_dictation_that_starts_while_the_last_one_finishes_is_not_lost() {
    let Some(dir) = models_dir_or_skip("a_dictation_that_starts_while_the_last_one_finishes")
    else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let (first, _) = fixture("tts-30s");
    let audio = Arc::new(AudioBuffer::default());
    rig.engine.start(1, audio.clone());
    audio.push(&first);
    audio.close();
    rig.engine.stop(1);

    // Do not wait for the Final event of generation 1.
    let (samples, expected) = fixture("tts-05s");
    let heard = dictate(&rig, 2, &samples, Feed::AllAtOnce).expect("a Final event");
    let wer = word_error_rate(&expected, &heard.text);
    report("tts-05s right after tts-30s", &heard, wer);
    assert!(wer <= MAX_WER, "WER {:.1}%", wer * 100.0);
}

/// True if `word` is in `text` as a whole word or phrase, not as a part of a longer word.
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        !text[..at].ends_with(char::is_alphanumeric)
            && !text[at + word.len()..].starts_with(char::is_alphanumeric)
    })
}

#[test]
fn a_listed_word_counts_only_as_a_whole_word() {
    assert!(has_word("Send it to OSH Cut.", "OSH Cut"));
    assert!(has_word("degusset the gusset", "gusset"));
    assert!(!has_word("Well degusset in the corner", "gusset"));
}

/// Decodes each `NAME.wav` in `LIVETYPER_TEST_WORDS` with an empty Word List and with the
/// `words.txt` there. `NAME.txt` has the spoken text. Prints both texts and counts the listed words
/// that came out right, so that a Word List can be judged on real recordings.
#[test]
#[ignore = "needs the models, and recordings with a words.txt in LIVETYPER_TEST_WORDS"]
fn a_word_list_does_not_lose_words() {
    let Some(folder) = std::env::var_os("LIVETYPER_TEST_WORDS").map(PathBuf::from) else {
        println!("SKIP a_word_list_does_not_lose_words: LIVETYPER_TEST_WORDS is not set");
        return;
    };
    let Some(dir) = models_dir_or_skip("a_word_list_does_not_lose_words") else {
        return;
    };
    let _lock = one_at_a_time();
    let words = crate::words::load(&folder.join("words.txt"));
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .expect("read the folder")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            Some(name.strip_suffix(".wav")?.to_owned())
        })
        .collect();
    names.sort();
    assert!(!words.is_empty() && !names.is_empty());
    let right = |label: &str, words_file: PathBuf| {
        let rig = Rig::with_config(EngineConfig {
            words_file,
            ..config(dir.clone())
        });
        let (mut right, mut spoken) = (0, 0);
        for (generation, name) in (1..).zip(&names) {
            let (samples, expected) = recording(&folder, name);
            let heard =
                dictate(&rig, generation, &samples, Feed::AllAtOnce).expect("a Final event");
            report(
                &format!("{label} {name}"),
                &heard,
                word_error_rate(&expected, &heard.text),
            );
            for word in words.iter().filter(|word| has_word(&expected, word)) {
                spoken += 1;
                right += usize::from(has_word(&heard.text, word));
            }
        }
        println!("{label} the Word List: {right} of {spoken} listed words right");
        right
    };
    let without = right("without", PathBuf::new());
    assert!(right("with", folder.join("words.txt")) >= without);
}

#[test]
#[ignore = "needs the models"]
fn silence_gives_empty_text() {
    let Some(dir) = models_dir_or_skip("silence_gives_empty_text") else {
        return;
    };
    let _lock = one_at_a_time();
    let rig = Rig::new(dir);
    let heard =
        dictate(&rig, 1, &vec![0.0; 2 * SAMPLE_RATE], Feed::AllAtOnce).expect("a Final event");
    report("silence", &heard, 0.0);
    assert_eq!(heard.text, "");
    // The Text Trace is on in these tests: it carries the audio and the final pick.
    let trace = heard.stats.trace.as_ref().expect("a Text Trace");
    assert_eq!(trace.selection, "empty");
    assert_eq!(trace.audio.as_ref().map(Vec::len), Some(2 * SAMPLE_RATE));
}

/// This test does not need the models, so it is not ignored.
#[test]
fn missing_models_give_an_error_that_names_the_folder() {
    let dir = std::env::temp_dir().join(format!("livetyper-no-models-{}", std::process::id()));
    assert!(!dir.exists());
    let rig = Rig::new(dir.clone());
    let audio = Arc::new(AudioBuffer::default());
    rig.engine.start(7, audio.clone());
    audio.push(&[0.0; SAMPLE_RATE]);
    audio.close();
    rig.engine.stop(7);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rig.events.recv_timeout(left).expect("an Error event").1 {
            EngineEvent::Error {
                generation,
                message,
            } => {
                assert_eq!(generation, 7);
                assert!(
                    message.contains(&dir.display().to_string()),
                    "the message does not name {}: {message}",
                    dir.display()
                );
                break;
            }
            EngineEvent::Loading { generation } => assert_eq!(generation, 7),
            EngineEvent::Final { text, .. } => panic!("Final event without models: \"{text}\""),
            _ => {}
        }
    }
}

#[cfg(windows)]
mod live_writing;

mod recast_replay;

/// Issue #9: the first Dictation after the models load must finish within the release deadline.
/// A GPU backend builds its pipelines on the first decode; without the warm-up in `Models::load`
/// that took 3.5 s on a cold Mesa shader cache, so the deadline pasted an empty Draft. The test
/// turns the Mesa cache off, which takes effect when it is the first test to start the GPU, for
/// example when it runs alone.
#[test]
#[ignore = "needs the models"]
fn first_dictation_after_a_cold_load_finishes_within_the_release_deadline() {
    let Some(dir) = models_dir_or_skip("first_dictation_after_a_cold_load") else {
        return;
    };
    let _lock = one_at_a_time();
    // SAFETY: the tests that start the models run one at a time, and nothing else reads this.
    unsafe { std::env::set_var("MESA_SHADER_CACHE_DISABLE", "true") };
    let rig = Rig::new(dir);
    // A short phrase, as in the issue: "The train leaves the station."
    let (samples, _) = fixture("tts-05s");
    let samples = &samples[..SAMPLE_RATE * 3 / 2];
    let audio = Arc::new(AudioBuffer::default());
    // The Talk Key is up before the models are ready, as in the issue.
    rig.engine.start(1, audio.clone());
    audio.push(samples);
    audio.close();
    rig.engine.stop(1);

    let mut ready = None;
    let (final_at, text) = loop {
        let (at, event) = rig
            .events
            .recv_timeout(FINAL_TIMEOUT)
            .expect("an engine event");
        match event {
            EngineEvent::Ready { .. } => ready = Some(at),
            EngineEvent::Final { text, .. } => break (at, text),
            EngineEvent::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    };
    let ready = ready.expect("a Ready event before the Final event");
    // The Windows app starts its release deadline, 2000 ms by default, when the models are ready.
    let deadline = Duration::from_millis(2000);
    let took = final_at - ready;
    println!(
        "first Dictation: Final {} ms after Ready (deadline {} ms)",
        took.as_millis(),
        deadline.as_millis()
    );
    assert!(
        took < deadline,
        "the Final came {took:?} after Ready; the deadline is {deadline:?}"
    );
    assert_eq!(text, "The train leaves the station.");
}
