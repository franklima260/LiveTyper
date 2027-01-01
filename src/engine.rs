//! The speech engine. Only this module uses transcribe-cpp, so the runtime can change (ADR 0005).
//!
//! The engine thread loads the models on the first Dictation, feeds the live model, and sends Recast
//! jobs to a second thread. It reports Draft changes and the final text as `EngineEvent`s.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use transcribe_cpp::{
    CancelToken, DeviceType, Model, ParakeetStreamOptions, RunOptions, Session, SessionOptions,
    StreamExtension, StreamOptions, TimestampKind,
};

use crate::audio::{AudioBuffer, SAMPLE_RATE};
use crate::draft::{Draft, DraftView, SETTLE_HOLD_MS, TimedWord, has_words};
use crate::trace::{EngineTrace, Step};

pub const LIVE_MODEL: &str = "nemotron-speech-streaming-en-0.6b-Q8_0.gguf";
pub const RECAST_MODEL: &str = "parakeet-tdt-0.6b-v3-Q8_0.gguf";

/// The live model is fed in 100 ms chunks.
const CHUNK: usize = SAMPLE_RATE / 10;
/// A Recast needs at least this much audio after the fixed boundary.
const MIN_RECAST_SAMPLES: usize = SAMPLE_RATE / 4;
/// Preview work starts once there is enough audio for useful checked text.
const MIN_PREVIEW_SAMPLES: usize = SAMPLE_RATE * 3 / 2;
/// Each Recast also decodes this much audio before the fixed boundary, so that the first words
/// after the boundary have left context. The words in the context are not used.
const RECAST_CONTEXT_MS: i64 = 2000;
/// The silence that warms up the models after they load.
const WARM_UP_SAMPLES: usize = SAMPLE_RATE * 2;
const IDLE_POLL: Duration = Duration::from_millis(15);

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub models_dir: PathBuf,
    /// The user's own words (see `words`), read again at the start of each Dictation.
    pub words_file: PathBuf,
    pub lookahead_ms: u32,
    pub recast_interval: Duration,
    pub recast_window_ms: i64,
    pub live_threads: u32,
    pub recast_threads: u32,
    /// Record each step for the memory-only Text Trace.
    pub text_trace: bool,
}

/// Timings of one Dictation, for the log.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub audio_ms: i64,
    pub retained_audio_ms: i64,
    pub load_ms: Option<u128>,
    pub first_text_ms: Option<u128>,
    /// Where the speech starts in the audio (the first loud 100 ms), if there is speech.
    pub speech_onset_ms: Option<i64>,
    /// How much audio the live model had when the first word showed.
    pub first_text_audio_ms: Option<i64>,
    pub final_words: usize,
    pub recasts: u32,
    pub recast_total_ms: u128,
    pub final_recast_ms: Option<u128>,
    /// Time from requesting preview cancellation until the final worker starts.
    pub preview_cancel_ms: Option<u128>,
    pub final_selection: FinalSelection,
    /// The Text Trace of this Dictation, only when `text_trace` is on. It holds dictated text and
    /// must never go into the log.
    pub trace: Option<Box<EngineTrace>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FinalSelection {
    Recast,
    #[default]
    DraftNoJob,
    DraftDecodeFailed,
    DraftUnusable,
    Empty,
}

impl FinalSelection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recast => "recast",
            Self::DraftNoJob => "draft-no-job",
            Self::DraftDecodeFailed => "draft-decode-failed",
            Self::DraftUnusable => "draft-unusable-recast",
            Self::Empty => "empty",
        }
    }
}

pub enum EngineEvent {
    /// The models are loading; the audio waits in the buffer.
    Loading {
        generation: u64,
    },
    /// The models are ready and the live words follow.
    Ready {
        generation: u64,
    },
    Draft {
        generation: u64,
        view: DraftView,
    },
    Final {
        generation: u64,
        text: String,
        stats: Stats,
    },
    Error {
        generation: u64,
        message: String,
    },
}

enum Command {
    Start {
        generation: u64,
        audio: Arc<AudioBuffer>,
    },
    Stop {
        generation: u64,
    },
    Cancel {
        generation: u64,
    },
    Unload,
}

pub struct Engine {
    commands: Option<Sender<Command>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn new(config: EngineConfig, emit: impl Fn(EngineEvent) + Send + 'static) -> Engine {
        let (commands, receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("engine".into())
            .spawn(move || run(&config, &receiver, &emit))
            .expect("spawn engine thread");
        Engine {
            commands: Some(commands),
            worker: Some(worker),
        }
    }

    fn send(&self, command: Command) {
        let _ = self
            .commands
            .as_ref()
            .expect("engine is running")
            .send(command);
    }

    pub fn start(&self, generation: u64, audio: Arc<AudioBuffer>) {
        self.send(Command::Start { generation, audio });
    }

    /// The Talk Key is up: finish the live decode and run the last Recast.
    pub fn stop(&self, generation: u64) {
        self.send(Command::Stop { generation });
    }

    pub fn cancel(&self, generation: u64) {
        self.send(Command::Cancel { generation });
    }

    /// Frees the models. The next Dictation loads them again.
    pub fn unload(&self) {
        self.send(Command::Unload);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.commands.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Lookahead in ms → the model's right-context setting in 80 ms encoder frames.
fn right_context(lookahead_ms: u32) -> i32 {
    match lookahead_ms {
        0 => 0,
        80 => 1,
        480 => 6,
        _ => 13,
    }
}

/// Threads for (live, recast). The Recast is the heavier job, so it gets most of the cores.
fn thread_counts(config: &EngineConfig, live_gpu: bool, recast_gpu: bool) -> (i32, i32) {
    let cores = thread::available_parallelism().map_or(4, |n| n.get());
    thread_counts_for(config, cores, live_gpu, recast_gpu)
}

fn thread_counts_for(
    config: &EngineConfig,
    cores: usize,
    live_gpu: bool,
    recast_gpu: bool,
) -> (i32, i32) {
    let cpu_live = (cores / 4).clamp(1, 4);
    let live = match config.live_threads {
        0 if live_gpu => 1,
        0 => cpu_live,
        n => n as usize,
    };
    let recast = match config.recast_threads {
        // Small host-side GPU operations lose efficiency with a large CPU pool.
        // Three threads retained the measured release latency better than one.
        0 if recast_gpu => cores.saturating_sub(live).clamp(1, 3),
        0 => cores
            .saturating_sub(if live_gpu && config.live_threads == 0 {
                cpu_live
            } else {
                live
            })
            .clamp(1, 8),
        n => n as usize,
    };
    (live as i32, recast as i32)
}

struct RecastJob {
    generation: u64,
    id: u64,
    cancel: CancelToken,
    preview_cancelled_at: Option<Instant>,
    /// The fixed boundary of the Draft when the job started.
    boundary_ms: i64,
    /// The start of `pcm`: the boundary minus the context.
    start_ms: i64,
    end_ms: i64,
    /// The last Recast of the Dictation: it has all of the audio.
    last: bool,
    pcm: Vec<f32>,
    /// The user's own words, which this decode listens for.
    vocabulary: Vec<String>,
}

struct RecastResult {
    generation: u64,
    id: u64,
    preview_cancel_ms: Option<u128>,
    boundary_ms: i64,
    start_ms: i64,
    end_ms: i64,
    last: bool,
    /// `None` if the decode failed. This is not the same as silence.
    words: Option<Vec<TimedWord>>,
    took_ms: u128,
}

impl RecastResult {
    fn is_for(&self, generation: u64, active: Option<&ActiveRecast>) -> bool {
        self.generation == generation && active.is_some_and(|job| job.id == self.id)
    }

    fn is_fallback_preview(&self, generation: u64, preview_id: Option<u64>) -> bool {
        self.generation == generation && !self.last && preview_id == Some(self.id)
    }
}

struct ActiveRecast {
    id: u64,
    cancel: CancelToken,
}

impl Drop for ActiveRecast {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Models {
    live: Session,
    jobs: Option<Sender<RecastJob>>,
    results: Receiver<RecastResult>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Models {
    fn drop(&mut self) {
        // End the worker before the live session releases the GPU backend.
        drop(self.jobs.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// How to get the models, as the README says for each platform.
#[cfg(windows)]
const DOWNLOAD_HINT: &str = "Run scripts\\download-models.ps1.";
#[cfg(not(windows))]
const DOWNLOAD_HINT: &str = "Run livetyper-download-models (Ubuntu package) or download-models.sh (release archive or scripts folder).";

impl Models {
    fn load(config: &EngineConfig) -> Result<Models, String> {
        let live_path = config.models_dir.join(LIVE_MODEL);
        let recast_path = config.models_dir.join(RECAST_MODEL);
        if !live_path.is_file() || !recast_path.is_file() {
            return Err(format!(
                "Models not found in {}. {DOWNLOAD_HINT}",
                config.models_dir.display()
            ));
        }
        transcribe_cpp::init_backends_default().map_err(|e| e.to_string())?;
        let load = |path: &Path| -> Result<Model, String> {
            let model = Model::load(path)
                .map_err(|e| format!("The model {} cannot load: {e}", path.display()))?;
            log::info!("model {} backend {}", path.display(), model.backend());
            Ok(model)
        };
        let live_model = load(&live_path)?;
        let recast_model = load(&recast_path)?;
        let on_gpu = |model: &Model| {
            model.device().is_ok_and(|device| {
                matches!(device.device_type, DeviceType::Gpu | DeviceType::Igpu)
            })
        };
        let warm_up = on_gpu(&live_model) || on_gpu(&recast_model);
        // The GPU thread counts are tuned on Linux only.
        let live_gpu = cfg!(target_os = "linux") && on_gpu(&live_model);
        let recast_gpu = cfg!(target_os = "linux") && on_gpu(&recast_model);
        let (live_threads, recast_threads) = thread_counts(config, live_gpu, recast_gpu);
        let session = |model: &Model, path: &Path, n_threads: i32| -> Result<Session, String> {
            model
                .session_with(&SessionOptions {
                    n_threads,
                    ..Default::default()
                })
                .map_err(|e| format!("The model {} cannot start: {e}", path.display()))
        };
        let mut live = session(&live_model, &live_path, live_threads)?;
        let mut recast = session(&recast_model, &recast_path, recast_threads)?;
        let warm_up_ms = warm_up.then(|| {
            let started = Instant::now();
            warm_up_models(config, &mut live, &mut recast);
            started.elapsed().as_millis()
        });
        log::info!(
            "models loaded (threads: live {live_threads}, recast {recast_threads}, GPU warm-up {warm_up_ms:?} ms)"
        );

        let (jobs, job_receiver) = mpsc::channel();
        let (result_sender, results) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("recast".into())
            .spawn(move || recast_worker(recast, &job_receiver, &result_sender))
            .map_err(|e| e.to_string())?;
        Ok(Models {
            live,
            jobs: Some(jobs),
            results,
            worker: Some(worker),
        })
    }
}

/// Decodes a short silence with both models before the first Dictation. A GPU backend builds its
/// compute pipelines on the first decode, which can take seconds without a warm shader cache
/// (issue #9). Doing it here keeps that time inside "loading models", before the release
/// deadline starts.
fn warm_up_models(config: &EngineConfig, live: &mut Session, recast: &mut Session) {
    let silence = vec![0.0_f32; WARM_UP_SAMPLES];
    match live.stream(&RunOptions::default(), &live_stream_options(config)) {
        Ok(mut stream) => {
            for chunk in silence.chunks(CHUNK) {
                if let Err(e) = stream.feed(chunk) {
                    log::warn!("live warm-up: {e}");
                    break;
                }
            }
            if let Err(e) = stream.finalize() {
                log::warn!("live warm-up finalize: {e}");
            }
        }
        Err(e) => log::warn!("live warm-up: {e}"),
    }
    let options = RunOptions {
        timestamps: TimestampKind::Word,
        ..Default::default()
    };
    if let Err(e) = recast.run(&silence, &options) {
        log::warn!("recast warm-up: {e}");
    }
}

fn live_stream_options(config: &EngineConfig) -> StreamOptions {
    StreamOptions {
        family: Some(StreamExtension::ParakeetStream(ParakeetStreamOptions {
            att_context_right: Some(right_context(config.lookahead_ms)),
        })),
        ..Default::default()
    }
}

/// Runs Recasts one at a time. It ends, and frees the model, when the job sender drops.
fn recast_worker(mut session: Session, jobs: &Receiver<RecastJob>, results: &Sender<RecastResult>) {
    while let Ok(job) = jobs.recv() {
        let started = Instant::now();
        if job.cancel.is_cancelled() {
            continue;
        }
        let preview_cancel_ms = job
            .preview_cancelled_at
            .map(|at| (started - at).as_millis());
        if let Some(wait_ms) = preview_cancel_ms {
            log::info!("final recast worker started {wait_ms} ms after preview cancellation");
        }
        let options = RunOptions {
            timestamps: TimestampKind::Word,
            vocabulary: job.vocabulary,
            ..Default::default()
        };
        session.set_cancel_token(&job.cancel);
        let decoded = session.run(&job.pcm, &options);
        session.clear_cancel_token();
        if job.cancel.is_cancelled() && (job.last || decoded.is_err()) {
            continue;
        }
        #[cfg(test)]
        let forced_error = job.last && std::env::var_os("LIVETYPER_REPLAY_FORCE_ERROR").is_some();
        #[cfg(not(test))]
        let forced_error = false;
        let words = match decoded {
            Ok(_) if forced_error => None,
            Ok(transcript) => Some(
                transcript
                    .words
                    .into_iter()
                    .map(|w| TimedWord {
                        text: w.text.trim().to_owned(),
                        t0_ms: job.start_ms + w.t0_ms,
                        t1_ms: job.start_ms + w.t1_ms,
                    })
                    .filter(|w| !w.text.is_empty())
                    .collect(),
            ),
            Err(e) => {
                log::error!("recast: {e}");
                None
            }
        };
        let result = RecastResult {
            generation: job.generation,
            id: job.id,
            preview_cancel_ms,
            boundary_ms: job.boundary_ms,
            start_ms: job.start_ms,
            end_ms: job.end_ms,
            last: job.last,
            words,
            took_ms: started.elapsed().as_millis(),
        };
        if results.send(result).is_err() {
            return;
        }
    }
}

fn run(config: &EngineConfig, commands: &Receiver<Command>, emit: &dyn Fn(EngineEvent)) {
    let mut models: Option<Models> = None;
    // Commands that a Dictation received but did not use. They run before the next new command.
    let mut pending: VecDeque<Command> = VecDeque::new();
    loop {
        let command = match pending.pop_front() {
            Some(command) => command,
            None => match commands.recv() {
                Ok(command) => command,
                Err(_) => return,
            },
        };
        match command {
            Command::Unload => {
                if models.take().is_some() {
                    log::info!("models unloaded");
                }
            }
            Command::Start { generation, audio } => {
                let mut load_ms = None;
                if models.is_none() {
                    emit(EngineEvent::Loading { generation });
                    let started = Instant::now();
                    match Models::load(config) {
                        Ok(m) => models = Some(m),
                        Err(message) => {
                            log::error!("{message}");
                            emit(EngineEvent::Error {
                                generation,
                                message,
                            });
                            continue;
                        }
                    }
                    load_ms = Some(started.elapsed().as_millis());
                    emit(EngineEvent::Ready { generation });
                }
                let models = models.as_mut().expect("models are loaded");
                let mut session = Dictation {
                    config,
                    vocabulary: crate::words::load(&config.words_file),
                    generation,
                    audio: &audio,
                    commands,
                    pending: &mut pending,
                    emit,
                    draft: Draft::default(),
                    last_view: DraftView::default(),
                    stats: Stats {
                        load_ms,
                        trace: config.text_trace.then(|| Box::new(EngineTrace::default())),
                        ..Default::default()
                    },
                    started: Instant::now(),
                    next_job_id: 0,
                    discarded_db: Vec::new(),
                };
                session.run(models);
            }
            Command::Stop { .. } | Command::Cancel { .. } => {}
        }
    }
}

/// What the new commands tell the running Dictation to do.
enum Poll {
    Continue,
    /// The Talk Key is up.
    Stop,
    /// End the Dictation now and send no more events for it.
    End,
}

struct Dictation<'a> {
    config: &'a EngineConfig,
    vocabulary: Vec<String>,
    generation: u64,
    audio: &'a AudioBuffer,
    commands: &'a Receiver<Command>,
    pending: &'a mut VecDeque<Command>,
    emit: &'a dyn Fn(EngineEvent),
    draft: Draft,
    last_view: DraftView,
    stats: Stats,
    started: Instant,
    next_job_id: u64,
    /// One RMS value per discarded 100 ms, preserving the full-audio onset statistic.
    discarded_db: Vec<f32>,
}

impl Dictation<'_> {
    fn run(&mut self, models: &mut Models) {
        let Models {
            live,
            jobs,
            results,
            ..
        } = models;
        let jobs = jobs.as_ref().expect("Recast worker is running");

        let mut stream =
            match live.stream(&RunOptions::default(), &live_stream_options(self.config)) {
                Ok(stream) => Some(stream),
                Err(e) => {
                    log::error!("live stream: {e}");
                    None
                }
            };

        let mut fed = 0;
        let mut active: Option<ActiveRecast> = None;
        let mut fallback_preview_id = None;
        let mut final_draft = None;
        let mut next_preview = Instant::now() + self.config.recast_interval;
        let mut stopping = false;
        let mut finishing = false;
        let mut live_finished = false;
        let mut settled_preview_end = None;

        loop {
            match self.poll() {
                Poll::Continue => {}
                Poll::Stop => stopping = true,
                Poll::End => return,
            }

            // Consume a ready preview before observing capture closure.
            loop {
                match results.try_recv() {
                    Ok(result) if result.is_for(self.generation, active.as_ref()) => {
                        active = None;
                        if result.last {
                            let fallback_draft = final_draft
                                .take()
                                .map(|draft| std::mem::replace(&mut self.draft, draft));
                            if self.apply_final(result) {
                                self.finish(self.draft.final_text(), FinalSelection::Recast);
                                return;
                            }
                            if let Some(draft) = fallback_draft {
                                self.draft = draft;
                            }
                        } else {
                            if result.words.is_some()
                                && result.boundary_ms == self.draft.fixed_until_ms()
                            {
                                settled_preview_end = Some(samples(result.end_ms));
                            }
                            // A running Parakeet preview can hold the worker until decode
                            // returns. Keep the existing rest budget: a longer rest
                            // reduced GPU work but delayed checking words in the tail.
                            let decode =
                                Duration::from_millis(result.took_ms.min(u64::MAX as u128) as u64);
                            next_preview = next_preview.max(
                                Instant::now() + (decode * 2).min(self.config.recast_interval * 4),
                            );
                            self.apply_preview(result);
                        }
                    }
                    Ok(result)
                        if result.is_fallback_preview(self.generation, fallback_preview_id) =>
                    {
                        fallback_preview_id = None;
                        // The final job already has its planned cut. A successful preview that
                        // finished despite cancellation can still improve the deadline draft.
                        let words = result.words.clone();
                        let applied = words.clone().and_then(|words| {
                            self.draft.apply_fallback_preview(
                                result.boundary_ms,
                                result.end_ms,
                                words,
                            )
                        });
                        self.trace_recast(
                            &result,
                            words,
                            if applied.is_some() {
                                "fallback preview applied"
                            } else {
                                "fallback preview not used"
                            },
                        );
                        if let Some(before_preview) = applied {
                            final_draft = Some(before_preview);
                            self.stats.recasts += 1;
                            self.stats.recast_total_ms += result.took_ms;
                            self.publish();
                        }
                    }
                    Ok(_) => {}
                    Err(TryRecvError::Disconnected) => {
                        if active.take().is_some() && finishing {
                            self.stats.final_selection = FinalSelection::DraftDecodeFailed;
                        }
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            // Read closure before the length so the final snapshot includes the last push.
            let closed = self.audio.is_closed();
            let available = self.audio.len();
            if stopping && closed && !finishing {
                finishing = true;
                let cancelled_at = active.as_ref().map(|_| Instant::now());
                fallback_preview_id = active.as_ref().map(|job| job.id);
                drop(active.take());
                active = self.send_job(jobs, available, true, cancelled_at);
            } else if !closed
                && !stopping
                && active.is_none()
                && Instant::now() >= next_preview
                && available >= MIN_PREVIEW_SAMPLES
                && preview_needed(
                    self.audio.last_nonzero_sample(),
                    available,
                    settled_preview_end,
                    !self.last_view.unchecked.is_empty(),
                )
            {
                active = self.send_job(jobs, available, false, None);
                next_preview = Instant::now() + self.config.recast_interval;
            }

            // Work in single chunks so release/closure can overtake a backlog of live audio.
            if available - fed >= CHUNK || (closed && fed < available) {
                let end = (fed + CHUNK).min(available);
                if let Some(s) = stream.as_mut() {
                    let chunk = self.audio.copy_range(fed, end);
                    match s.feed(&chunk) {
                        Ok(update) if update.committed_changed || update.tentative_changed => {
                            let at_ms = ms(end) - self.config.lookahead_ms as i64;
                            let text = s.text().display();
                            self.draft.set_live_text(&text, at_ms.max(0));
                            if let Some(trace) = self.stats.trace.as_mut() {
                                trace.live(at_ms.max(0), &text);
                            }
                            if self.stats.first_text_ms.is_none() {
                                self.stats.first_text_ms = Some(self.started.elapsed().as_millis());
                                self.stats.first_text_audio_ms = Some(ms(end));
                            }
                            self.publish();
                        }
                        Ok(_) => {}
                        Err(e) => {
                            log::error!("live stream: {e}");
                            stream = None;
                        }
                    }
                }
                fed = end;
                if !stopping
                    && !closed
                    && active.is_none()
                    && !preview_needed(
                        self.audio.last_nonzero_sample(),
                        available,
                        settled_preview_end,
                        !self.last_view.unchecked.is_empty(),
                    )
                {
                    self.draft.extend_silence_until(ms(available));
                    self.draft
                        .next_window_start(ms(available), self.config.recast_window_ms);
                }
                self.release_fixed_audio(fed);
                continue;
            }

            if finishing && !live_finished {
                live_finished = true;
                if let Some(mut s) = stream.take() {
                    match s.finalize() {
                        Ok(_) => {
                            let text = s.text().display();
                            self.draft.set_live_text(&text, ms(fed));
                            if let Some(trace) = self.stats.trace.as_mut() {
                                trace.live(ms(fed), &text);
                            }
                            self.publish();
                        }
                        Err(e) => log::error!("live stream finalize: {e}"),
                    }
                }
                // Poll once more before selecting a fallback: the final may be ready.
                continue;
            }
            if finishing && active.is_none() {
                let selection = self.stats.final_selection;
                let text = if selection == FinalSelection::DraftUnusable {
                    self.draft
                        .unusable_recast_fallback(ms(available), self.config.recast_window_ms)
                } else {
                    self.draft.view().full()
                };
                self.finish(text, selection);
                return;
            }
            thread::sleep(IDLE_POLL);
        }
    }

    fn finish(&mut self, text: String, selection: FinalSelection) {
        if let Poll::End = self.poll() {
            return;
        }
        let (text, selection) = if has_words(&text) {
            (text, selection)
        } else {
            (String::new(), FinalSelection::Empty)
        };
        self.stats.audio_ms = ms(self.audio.len());
        self.stats.final_words = text.split_whitespace().count();
        self.stats.final_selection = selection;
        self.audio.with_samples(|samples| {
            self.stats.retained_audio_ms = ms(samples.len());
            self.discarded_db
                .extend(samples.chunks(CHUNK).map(chunk_db));
            self.stats.speech_onset_ms = speech_onset_from_db(&self.discarded_db);
            if let Some(trace) = self.stats.trace.as_mut() {
                trace.selection = selection.as_str();
                trace.final_text.clone_from(&text);
                trace.audio = Some(crate::trace::to_i16(samples));
            }
        });
        let trace = self.stats.trace.take();
        (self.emit)(EngineEvent::Final {
            generation: self.generation,
            text,
            stats: Stats {
                trace,
                ..self.stats.clone()
            },
        });
    }

    fn release_fixed_audio(&mut self, fed: usize) {
        // A Text Trace explicitly retains the complete recording. Otherwise only
        // the still-needed live input and the fixed boundary's left context remain.
        if self.config.text_trace {
            return;
        }
        let keep_from = samples(self.draft.fixed_until_ms() - RECAST_CONTEXT_MS).min(fed);
        // Align to the original 100 ms bins so the onset statistic stays identical.
        let keep_from = keep_from / CHUNK * CHUNK;
        if keep_from > self.discarded_db.len() * CHUNK {
            self.audio.discard_before(keep_from, |old| {
                self.discarded_db.extend(old.chunks(CHUNK).map(chunk_db));
            });
        }
    }

    /// Reads all new commands without a wait. A Start of another Dictation means that the app
    /// gave up on this one: it ends now, and the Start runs next. An Unload runs after this
    /// Dictation. Commands for older Dictations are ignored.
    fn poll(&mut self) -> Poll {
        let mut poll = Poll::Continue;
        loop {
            match self.commands.try_recv() {
                Ok(Command::Stop { generation }) if generation == self.generation => {
                    poll = Poll::Stop;
                }
                Ok(Command::Cancel { generation }) if generation == self.generation => {
                    return Poll::End;
                }
                Ok(command @ Command::Start { generation, .. })
                    if generation != self.generation =>
                {
                    log::warn!(
                        "Dictation {generation} starts before Dictation {} is done; that one ends",
                        self.generation
                    );
                    self.pending.push_back(command);
                    return Poll::End;
                }
                Ok(Command::Unload) => self.pending.push_back(Command::Unload),
                Ok(Command::Start { .. } | Command::Stop { .. } | Command::Cancel { .. }) => {}
                Err(TryRecvError::Empty) => return poll,
                Err(TryRecvError::Disconnected) => return Poll::End,
            }
        }
    }

    /// Sends a Recast of the audio after the fixed boundary, with left context.
    fn send_job(
        &mut self,
        jobs: &Sender<RecastJob>,
        end: usize,
        last: bool,
        preview_cancelled_at: Option<Instant>,
    ) -> Option<ActiveRecast> {
        let end_ms = ms(end);
        // Preview planning can advance the fixed boundary. Keep final planning speculative
        // so a failed or cancelled final Recast cannot change the fallback Draft.
        let boundary_ms = if last {
            self.draft
                .planned_window_start(end_ms, self.config.recast_window_ms)
        } else {
            self.draft
                .next_window_start(end_ms, self.config.recast_window_ms)
        };
        if end.saturating_sub(samples(boundary_ms)) < MIN_RECAST_SAMPLES {
            return None;
        }
        let start_ms = (boundary_ms - RECAST_CONTEXT_MS).max(0);
        let pcm = self.audio.copy_range(samples(start_ms), end);
        self.next_job_id += 1;
        let id = self.next_job_id;
        let cancel = CancelToken::new();
        jobs.send(RecastJob {
            generation: self.generation,
            id,
            cancel: cancel.clone(),
            preview_cancelled_at,
            boundary_ms,
            start_ms,
            end_ms,
            last,
            pcm,
            vocabulary: self.vocabulary.clone(),
        })
        .ok()?;
        Some(ActiveRecast { id, cancel })
    }

    fn apply_preview(&mut self, mut result: RecastResult) {
        self.stats.recasts += 1;
        self.stats.recast_total_ms += result.took_ms;
        let traced = self.stats.trace.is_some().then(|| result.words.clone());
        let applied = match result.words.take() {
            Some(words) => self
                .draft
                .apply_recast(result.boundary_ms, result.end_ms, words),
            None => false,
        };
        if let Some(words) = traced {
            let outcome = if applied {
                "applied"
            } else {
                "ignored (old boundary or failed)"
            };
            self.trace_recast(&result, words, outcome);
        }
        if applied {
            self.publish();
        }
    }

    /// Records one Recast and the Draft after it in the Text Trace.
    fn trace_recast(
        &mut self,
        result: &RecastResult,
        words: Option<Vec<TimedWord>>,
        outcome: &'static str,
    ) {
        let after = self.draft.snapshot();
        if let Some(trace) = self.stats.trace.as_mut() {
            trace.steps.push(Step::Recast {
                last: result.last,
                boundary_ms: result.boundary_ms,
                start_ms: result.start_ms,
                end_ms: result.end_ms,
                took_ms: result.took_ms,
                words,
                outcome,
                after,
            });
        }
    }

    fn apply_final(&mut self, result: RecastResult) -> bool {
        self.stats.recasts += 1;
        self.stats.recast_total_ms += result.took_ms;
        self.stats.final_recast_ms = Some(result.took_ms);
        self.stats.preview_cancel_ms = result.preview_cancel_ms;
        let traced = self.stats.trace.is_some().then(|| result.words.clone());
        let accepted = match result.words.clone() {
            None => {
                self.stats.final_selection = FinalSelection::DraftDecodeFailed;
                false
            }
            Some(words) => {
                let accepted = self.draft.accept_final_recast(
                    result.boundary_ms,
                    result.end_ms,
                    self.config.recast_window_ms,
                    words,
                );
                if !accepted {
                    self.stats.final_selection = FinalSelection::DraftUnusable;
                }
                accepted
            }
        };
        if let Some(words) = traced {
            let outcome = match (&words, accepted) {
                (None, _) => "decode failed",
                (Some(_), true) => "accepted as final text",
                (Some(_), false) => "not usable; the Draft is used instead",
            };
            self.trace_recast(&result, words, outcome);
        }
        accepted
    }

    fn publish(&mut self) {
        let view = self.draft.view();
        if view != self.last_view {
            self.last_view = view.clone();
            (self.emit)(EngineEvent::Draft {
                generation: self.generation,
                view,
            });
        }
    }
}

/// The start of the first 100 ms of the audio that is 15 dB or more above the noise (the quietest
/// tenth of the audio). For the log only.
#[cfg(test)]
pub(crate) fn speech_onset_ms(samples: &[f32]) -> Option<i64> {
    speech_onset_from_db(&samples.chunks(CHUNK).map(chunk_db).collect::<Vec<_>>())
}

fn chunk_db(samples: &[f32]) -> f32 {
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    20.0 * rms.max(1e-9).log10()
}

fn speech_onset_from_db(db: &[f32]) -> Option<i64> {
    let mut sorted = db.to_vec();
    sorted.sort_by(f32::total_cmp);
    let noise = *sorted.get(sorted.len() / 10)?;
    db.iter()
        .position(|&d| d >= noise + 15.0)
        .map(|i| ms(i * CHUNK))
}

fn ms(samples: usize) -> i64 {
    (samples * 1000 / SAMPLE_RATE) as i64
}

fn samples(ms: i64) -> usize {
    ms.max(0) as usize * SAMPLE_RATE / 1000
}

fn preview_needed(
    last_nonzero: usize,
    end: usize,
    settled_end: Option<usize>,
    unchecked: bool,
) -> bool {
    // Reusing a checked result is safe only when the added input is exactly zero.
    // Keep the settle hold plus 500 ms of context, and retry failures/unchecked text.
    let settled_at = last_nonzero.saturating_add(samples(SETTLE_HOLD_MS + 500));
    unchecked || end < settled_at || !settled_end.is_some_and(|end| end >= settled_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_preview_reuse_requires_settled_success_and_no_unchecked_words() {
        assert!(!preview_needed(
            0,
            3 * SAMPLE_RATE,
            Some(2 * SAMPLE_RATE),
            false
        ));
        assert!(preview_needed(0, 3 * SAMPLE_RATE, None, false));
        assert!(preview_needed(0, 3 * SAMPLE_RATE, Some(SAMPLE_RATE), false));
        assert!(preview_needed(
            0,
            3 * SAMPLE_RATE,
            Some(2 * SAMPLE_RATE),
            true
        ));
        assert!(preview_needed(
            3 * SAMPLE_RATE - 1,
            3 * SAMPLE_RATE,
            Some(2 * SAMPLE_RATE),
            false
        ));
    }

    #[test]
    fn releasing_audio_preserves_the_full_recording_onset_statistic() {
        let mut full = vec![0.001; 5 * CHUNK];
        full.extend(vec![0.1; 3 * CHUNK]);
        full.extend(vec![0.001; 22 * CHUNK + 37]);
        let buffer = AudioBuffer::default();
        buffer.push(&full);
        let mut db = Vec::new();
        for end in [2 * CHUNK, 6 * CHUNK, 12 * CHUNK] {
            buffer.discard_before(end, |old| db.extend(old.chunks(CHUNK).map(chunk_db)));
        }
        buffer.with_samples(|tail| db.extend(tail.chunks(CHUNK).map(chunk_db)));
        assert_eq!(speech_onset_ms(&full), Some(500));
        assert_eq!(speech_onset_from_db(&db), speech_onset_ms(&full));
        assert_eq!(buffer.len(), full.len());
    }

    #[test]
    fn fixed_audio_release_preserves_recast_context_and_unfed_live_input() {
        let config = EngineConfig {
            models_dir: PathBuf::new(),
            words_file: PathBuf::new(),
            lookahead_ms: 480,
            recast_interval: Duration::from_millis(500),
            recast_window_ms: 15_000,
            live_threads: 1,
            recast_threads: 3,
            text_trace: false,
        };
        let (_sender, commands) = mpsc::channel();
        let mut pending = VecDeque::new();
        let audio = AudioBuffer::default();
        let full: Vec<_> = (0..20 * SAMPLE_RATE)
            .map(|i| (i % 1000) as f32 / 1000.0)
            .collect();
        audio.push(&full);
        let mut draft = Draft::default();
        draft.apply_recast(
            0,
            15_000,
            vec![
                TimedWord {
                    text: "alpha".into(),
                    t0_ms: 0,
                    t1_ms: 1000,
                },
                TimedWord {
                    text: "beta".into(),
                    t0_ms: 3000,
                    t1_ms: 4000,
                },
                TimedWord {
                    text: "gamma".into(),
                    t0_ms: 7000,
                    t1_ms: 8000,
                },
                TimedWord {
                    text: "delta".into(),
                    t0_ms: 10_000,
                    t1_ms: 11_000,
                },
                TimedWord {
                    text: "epsilon".into(),
                    t0_ms: 13_000,
                    t1_ms: 14_000,
                },
            ],
        );
        assert!(draft.next_window_start(20_000, 15_000) > 2000);
        let context_start = samples(draft.fixed_until_ms() - 2000);
        let emit = |_| {};
        let mut session = Dictation {
            config: &config,
            vocabulary: Vec::new(),
            generation: 1,
            audio: &audio,
            commands: &commands,
            pending: &mut pending,
            emit: &emit,
            draft,
            last_view: DraftView::default(),
            stats: Stats::default(),
            started: Instant::now(),
            next_job_id: 0,
            discarded_db: Vec::new(),
        };
        for fed_ms in [5000, 9000, 15_000] {
            let fed = samples(fed_ms);
            session.release_fixed_audio(fed);
            assert_eq!(audio.copy_range(fed, fed + CHUNK), full[fed..fed + CHUNK]);
            assert_eq!(
                audio.copy_range(context_start, full.len()),
                full[context_start..]
            );
            assert_eq!(audio.len(), full.len());
        }
        let retained = audio.with_samples(|s| s.len());
        assert!(retained >= full.len() - context_start);
        assert!(retained < full.len() - context_start + CHUNK);
    }

    #[test]
    fn late_preview_cannot_match_the_final_or_the_next_dictation() {
        let preview = ActiveRecast {
            id: 1,
            cancel: CancelToken::new(),
        };
        let final_job = ActiveRecast {
            id: 2,
            cancel: CancelToken::new(),
        };
        let result = RecastResult {
            generation: 4,
            id: 1,
            preview_cancel_ms: None,
            boundary_ms: 0,
            start_ms: 0,
            end_ms: 1000,
            last: false,
            words: None,
            took_ms: 100,
        };
        assert!(result.is_for(4, Some(&preview)));
        let token = preview.cancel.clone();
        drop(preview);
        assert!(token.is_cancelled());
        assert!(!result.is_for(4, Some(&final_job)));
        assert!(!result.is_for(4, None));
        assert!(result.is_fallback_preview(4, Some(1)));
        assert!(!result.is_fallback_preview(4, Some(2)));
        assert!(!result.is_fallback_preview(5, Some(1)));
        let next_preview = ActiveRecast {
            id: 1,
            cancel: CancelToken::new(),
        };
        assert!(!result.is_for(5, Some(&next_preview)));
        assert!(
            !RecastResult {
                last: true,
                ..result
            }
            .is_fallback_preview(4, Some(1))
        );
    }

    #[test]
    fn speech_onset_is_the_first_loud_part() {
        let mut audio = vec![0.001f32; SAMPLE_RATE];
        audio.extend(vec![0.1f32; SAMPLE_RATE / 2]);
        assert_eq!(speech_onset_ms(&audio), Some(1000));
        assert_eq!(speech_onset_ms(&vec![0.001f32; SAMPLE_RATE]), None);
        assert_eq!(speech_onset_ms(&[]), None);
    }

    #[test]
    fn lookahead_maps_to_trained_right_context() {
        assert_eq!(right_context(0), 0);
        assert_eq!(right_context(80), 1);
        assert_eq!(right_context(480), 6);
        assert_eq!(right_context(1040), 13);
    }

    #[test]
    fn explicit_thread_counts_win() {
        let config = EngineConfig {
            models_dir: PathBuf::new(),
            words_file: PathBuf::new(),
            lookahead_ms: 480,
            recast_interval: Duration::from_millis(500),
            recast_window_ms: 15_000,
            live_threads: 2,
            recast_threads: 6,
            text_trace: false,
        };
        assert_eq!(thread_counts(&config, false, false), (2, 6));
        assert_eq!(thread_counts_for(&config, 8, true, true), (2, 6));
        let auto = EngineConfig {
            live_threads: 0,
            recast_threads: 0,
            ..config
        };
        let (live, recast) = thread_counts(&auto, false, false);
        assert!((1..=4).contains(&live) && (1..=8).contains(&recast));
        assert_eq!(thread_counts_for(&auto, 8, true, true), (1, 3));
        assert_eq!(thread_counts_for(&auto, 4, true, true), (1, 3));
        assert_eq!(thread_counts_for(&auto, 2, true, true), (1, 1));
        assert_eq!(thread_counts_for(&auto, 8, false, false), (2, 6));
        assert_eq!(
            thread_counts_for(
                &EngineConfig {
                    live_threads: 4,
                    ..auto
                },
                8,
                true,
                false
            ),
            (4, 4)
        );
    }
}
