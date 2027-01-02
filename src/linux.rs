//! Linux desktop integration for the shared dictation engine.

#[path = "linux/a11y.rs"]
mod a11y;
#[path = "linux/autostart.rs"]
mod autostart;
#[path = "linux/clipboard.rs"]
mod clipboard;
#[path = "linux/fix.rs"]
mod fix;
#[path = "linux/in_place.rs"]
mod in_place;
#[path = "linux/kwin.rs"]
mod kwin;
#[path = "linux/pad.rs"]
mod pad;
#[path = "linux/portal.rs"]
mod portal;
#[path = "linux/replacements.rs"]
mod replacements;
#[path = "linux/shortcut.rs"]
mod shortcut;
#[path = "linux/trace_window.rs"]
mod trace_window;
#[path = "linux/tray.rs"]
mod tray;

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use futures_channel::mpsc::{self, UnboundedSender as Sender};
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use gtk4::{gio, glib, prelude::*};

use crate::audio::{AudioBuffer, Capture, KeepOpen, SAMPLE_RATE};
use crate::dictation::{Action, Dictation, Event, Next, State, insertion_text};
use crate::draft::DraftView;
use crate::engine::{Engine, EngineConfig, EngineEvent};
use crate::hotkey::{Chord, Hotkeys, KeyEvent};
use crate::pad_style::RECORDING_HINT;
use crate::settings::{MicrophoneOpen, Settings};
use crate::trace::{EngineTrace, PasteTrace, ReadBack, TraceStore};

use trace_window::SharedStore;

use fix::{FixPanel, Fixed};
use pad::{ScratchPad, Status};

const APP_ID: &str = "io.github.franklima260.LiveTyper";
const FRAME: Duration = Duration::from_millis(33);
const MODIFIER_WAIT: Duration = Duration::from_secs(3);
const PORTAL_FOCUS_FALLBACK: Duration = Duration::from_millis(350);
const PORTAL_FOCUS_TIMEOUT: Duration = Duration::from_secs(1);
const PORTAL_FOCUS_POLL: Duration = Duration::from_millis(20);
/// The Text Trace reads the Target Text Box back this long after a paste.
const READ_BACK_DELAY: Duration = Duration::from_millis(300);
/// Paste Last Dictation waits this long for the tray menu to give the focus back, as on Windows.
const PASTE_LAST_DELAY: Duration = Duration::from_millis(150);
/// The focus and the keys come back to the app after "Fix a word" closes.
const AFTER_FIX_DELAY: Duration = Duration::from_millis(60);
const MESSAGE_TIME: Duration = Duration::from_secs(6);
/// The line after a paste: the "Fix a word" shortcut, or what a fix added. Short, because it can
/// cover the text box.
const FIX_HINT_TIME: Duration = Duration::from_millis(1500);
const NOTE_TIME: Duration = Duration::from_millis(2500);
const TEXT_TRACE_ACTION: &str = "text-trace";

// Keep short-lived events inline rather than allocating for every Draft update.
#[allow(clippy::large_enum_variant)]
enum Message {
    Key(KeyEvent, Instant),
    Engine(EngineEvent),
    MicrophoneError(String),
    OutputFailed(String),
    OutputDone,
    PortalOutputFailed {
        text: String,
        error: String,
    },
    TogglePause,
    PasteLast,
    FixLast,
    /// "Fix a word" closed; `None` if the user left it with Escape.
    Fixed(Option<Fixed>),
    /// The portal paste sends its keys now: Escape can no longer stop it.
    PortalKeysGoing,
    /// Escape stopped a portal paste before its keys.
    OutputCancelled,
}

/// The error of a portal paste that Escape stopped.
const PASTE_CANCELLED: &str = "cancelled with Escape before the paste keys";

struct PendingOutput {
    text: String,
    until: Instant,
    /// Not before this time: Paste Last Dictation lets the tray menu give the focus back first.
    not_before: Instant,
    /// A Dictation's text gets the follow-up space rule; Paste Last Dictation does not.
    follow_up: bool,
    /// KDE: the window that must have the focus again, after "Fix a word" had it.
    target: Option<u32>,
    /// The text that this one replaces in the app, when a word is fixed after the paste.
    replaces: Option<String>,
}

/// Text as it was typed into an app, and into which window.
#[derive(Clone)]
struct Typed {
    text: String,
    window: u32,
}

/// The Text Trace, when `text_trace` is on.
#[derive(Clone)]
struct Trace {
    store: SharedStore,
    focus: Rc<RefCell<Option<Rc<a11y::FocusTracker>>>>,
}

impl Trace {
    fn record_paste(&self, id: Option<u64>, paste: PasteTrace) {
        let Some(id) = id else { return };
        if let Some(item) = self.store.borrow_mut().get_mut(id) {
            item.paste = Some(paste);
        }
    }

    fn has_paste(&self, id: Option<u64>) -> bool {
        id.is_some_and(|id| {
            self.store
                .borrow()
                .items()
                .any(|item| item.id == id && item.paste.is_some())
        })
    }

    fn sent_chars(&self, id: Option<u64>) -> Option<usize> {
        let id = id?;
        let store = self.store.borrow();
        let item = store.items().find(|item| item.id == id)?;
        item.paste.as_ref().map(|paste| paste.sent.chars().count())
    }

    fn set_paste_result(&self, id: Option<u64>, result: &str) {
        let Some(id) = id else { return };
        let mut store = self.store.borrow_mut();
        if let Some(paste) = store.get_mut(id).and_then(|item| item.paste.as_mut()) {
            paste.result = result.to_owned();
        }
    }

    /// Reads the Target Text Box back shortly after a paste.
    fn read_back(&self, id: Option<u64>, sent_chars: usize) {
        let Some(id) = id else { return };
        let trace = self.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(READ_BACK_DELAY).await;
            let focus = trace.focus.borrow().clone();
            let read = match focus {
                Some(focus) => focus.read_back(sent_chars).await,
                None => ReadBack::Unavailable("the accessibility bus is not connected".into()),
            };
            if let Some(item) = trace.store.borrow_mut().get_mut(id) {
                item.read_back = Some(read);
            }
        });
    }
}

struct App {
    settings: Settings,
    keyboard: Keyboard,
    last_portal_paste: Rc<Cell<Option<(u32, Instant)>>>,
    capture: Capture,
    engine: Engine,
    pad: ScratchPad,
    sender: Sender<Message>,
    session_bus: Option<gio::DBusConnection>,
    dictation: Dictation,
    generation: u64,
    audio: Option<Arc<AudioBuffer>>,
    view: DraftView,
    final_text: Option<String>,
    output: Option<PendingOutput>,
    key_down_at: Instant,
    recording_started_at: Instant,
    next_recording_started_at: Instant,
    last_activity: Instant,
    models_ready: bool,
    deadline: Option<Instant>,
    released_at: Instant,
    next_released_at: Option<Instant>,
    selection: Option<&'static str>,
    message_until: Option<Instant>,
    trace: Option<Trace>,
    /// The engine trace of the Dictation that finishes, until it is pasted.
    engine_trace: Option<EngineTrace>,
    /// The Text Trace entry of the text that is being pasted.
    trace_id: Option<u64>,
    tray: Option<tray::Tray>,
    /// Dictation is paused from the tray menu: the Talk Key does nothing and the microphone is closed.
    paused: bool,
    /// Why the last Dictation could not run (no microphone, no models), until one works again.
    problem: Option<String>,
    /// For Paste Last Dictation. In memory only, as on Windows.
    last_text: Option<String>,
    /// Set by Escape while a portal paste waits for the focus or the modifiers.
    portal_cancel: Option<Rc<Cell<bool>>>,
    /// KDE: the focused window, from a KWin script, for the follow-up space rule.
    kwin: Option<kwin::FocusWatch>,
    /// KDE: the "Fix a word" panel, and its shortcut if KDE took it.
    fix_panel: Option<FixPanel>,
    fix_shortcut: Option<shortcut::Shortcut>,
    /// The user has kept a modifier down since the release of the Talk Key.
    holding: bool,
    /// The user held it long enough: "Fix a word" opens in place of the paste.
    fix_first: bool,
    /// The paste that waits for "Fix a word".
    to_fix: Option<PendingOutput>,
    /// The last text that LiveTyper typed, to fix a word in it, and the one being typed now.
    typed: Option<Typed>,
    typing: Option<Typed>,
    /// What a fix added to the user's files, to say when its text is in the app.
    note: Option<String>,
}

enum Keyboard {
    Evdev(Hotkeys),
    Portal {
        shortcuts: portal::Shortcuts,
    },
    /// The Talk Key could not start. LiveTyper keeps running, so that the tray shows why and the
    /// user can open the settings or the log, as the Windows app does when its key hook fails.
    None,
}

impl Keyboard {
    fn set_escape(&self, enabled: bool) {
        if let Self::Evdev(hotkeys) = self {
            hotkeys.set_escape(enabled);
        }
    }

    fn modifiers_released(&self) -> bool {
        match self {
            Self::Evdev(hotkeys) => hotkeys.modifiers_released(),
            Self::Portal { .. } | Self::None => true,
        }
    }
}

pub fn run(settings: Settings, warning: Option<String>) -> Result<(), String> {
    run_with_id(settings, warning, APP_ID)
}

/// A separate identity lets desktop benchmarks coexist with the installed instance.
pub(crate) fn run_with_id(
    settings: Settings,
    warning: Option<String>,
    application_id: &str,
) -> Result<(), String> {
    gtk4::init().map_err(|e| e.to_string())?;
    let layer_shell = gtk4_layer_shell::is_supported();

    let open_trace = std::env::args().any(|arg| arg == "--text-trace");
    let application = gtk4::Application::builder()
        .application_id(application_id)
        .build();
    // Memory only; it exists only while the setting is on (ADR 0010).
    let trace_store: Option<SharedStore> = settings.text_trace.then(|| {
        Rc::new(RefCell::new(TraceStore::new(
            settings.text_trace_keep as usize,
        )))
    });
    let action = gio::SimpleAction::new(TEXT_TRACE_ACTION, None);
    {
        let application = application.clone();
        let store = trace_store.clone();
        action.connect_activate(move |_, _| trace_window::open(&application, store.clone()));
    }
    application.add_action(&action);
    application
        .register(gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    if application.is_remote() {
        if open_trace {
            // Opens the window in the LiveTyper that already runs.
            application.activate_action(TEXT_TRACE_ACTION, None);
            if let Some(bus) = application.dbus_connection() {
                let _ = bus.flush_sync(gio::Cancellable::NONE);
            }
        }
        return Ok(());
    }
    if trace_store.is_some() {
        log::info!("Text Trace is on: the last Dictations are kept in memory only");
    }
    // Only the app's own identity registers at login, not a desktop benchmark.
    if application_id == APP_ID
        && let Err(error) = autostart::apply(settings.start_with_windows)
    {
        log::error!("start at login: {error}");
    }

    let (sender, mut receiver) = mpsc::unbounded();
    let keys = sender.clone();
    let on_key = move |event| {
        let _ = keys.unbounded_send(Message::Key(event, Instant::now()));
    };
    // A Talk Key that cannot start does not end LiveTyper: it shows why and keeps the tray.
    let mut key_problem: Option<String> = None;
    let (keyboard, session_bus) = if layer_shell {
        match Hotkeys::new(&settings.talk_key, on_key.clone()) {
            Ok(hotkeys) => (Keyboard::Evdev(hotkeys), application.dbus_connection()),
            Err(error) => {
                key_problem = Some(error);
                (Keyboard::None, application.dbus_connection())
            }
        }
    } else {
        let started = glib::MainContext::default().block_on(async {
            let trigger = crate::hotkey::Chord::parse(&settings.talk_key)?.portal_trigger();
            let bus = portal::connect(application_id).await?;
            let shortcuts = portal::Shortcuts::new(&bus, &trigger, on_key.clone()).await?;
            Ok::<_, String>((bus, shortcuts))
        });
        match started {
            Ok((bus, shortcuts)) => {
                log::info!("Talk Key uses the desktop Global Shortcuts portal");
                (Keyboard::Portal { shortcuts }, Some(bus))
            }
            Err(error) => {
                key_problem = Some(error);
                (Keyboard::None, application.dbus_connection())
            }
        }
    };
    if let Some(error) = &key_problem {
        log::error!("the Talk Key cannot start: {error}");
    }

    let microphone = sender.clone();
    let keep_open = match settings.microphone_open {
        MicrophoneOpen::Always => KeepOpen::Always,
        MicrophoneOpen::AfterUse => KeepOpen::After(Duration::from_secs(
            u64::from(settings.microphone_open_after_use_min) * 60,
        )),
        MicrophoneOpen::Dictation => KeepOpen::Never,
    };
    let capture = Capture::new(settings.microphone.clone(), keep_open, move |message| {
        let _ = microphone.unbounded_send(Message::MicrophoneError(message));
    });
    // On small GNOME systems, leave CPU headroom for the desktop. A positive
    // setting overrides this default, and layer-shell desktops retain automatic sizing.
    let recast_threads = if matches!(keyboard, Keyboard::Portal { .. })
        && settings.recast_threads == 0
        && thread::available_parallelism().is_ok_and(|cores| cores.get() <= 4)
    {
        1
    } else {
        settings.recast_threads
    };
    let speech = sender.clone();
    let engine = Engine::new(
        EngineConfig {
            models_dir: settings.models_dir(),
            words_file: crate::paths::words_file(),
            lookahead_ms: settings.lookahead_ms,
            recast_interval: Duration::from_millis(settings.recast_interval_ms.into()),
            recast_window_ms: i64::from(settings.recast_window_s) * 1000,
            live_threads: settings.live_threads,
            recast_threads,
            text_trace: settings.text_trace,
        },
        move |event| {
            let _ = speech.unbounded_send(Message::Engine(event));
        },
    );

    let can_fix = layer_shell && matches!(keyboard, Keyboard::Evdev(_));
    let keeps = can_fix
        && settings.fix_word_hold_ms > 0
        && Chord::parse(&settings.talk_key).is_ok_and(|chord| chord.has_modifier());
    let recording_hint = match settings.talk_key.rsplit_once('+') {
        Some((modifiers, _)) if keeps => {
            format!("{RECORDING_HINT}  ·  Keep {modifiers} down: fix a word first")
        }
        _ => RECORDING_HINT.to_owned(),
    };
    let fix_panel = can_fix.then(|| {
        let sender = sender.clone();
        FixPanel::new(
            settings.scratch_pad_width.clamp(280, 1920) as i32,
            move |fixed| {
                let _ = sender.unbounded_send(Message::Fixed(fixed));
            },
        )
    });
    let fix_shortcut = session_bus
        .as_ref()
        .filter(|_| can_fix && !settings.fix_word_key.trim().is_empty())
        // A desktop benchmark must not take the shortcut from the installed app.
        .filter(|_| application_id == APP_ID)
        .and_then(|bus| {
            let sender = sender.clone();
            shortcut::Shortcut::register(bus, &settings.fix_word_key, move || {
                let _ = sender.unbounded_send(Message::FixLast);
            })
            .inspect_err(|error| log::warn!("Fix a word: {error}"))
            .ok()
        });

    let now = Instant::now();
    let mut app = App {
        pad: ScratchPad::new(
            &application,
            settings.scratch_pad_width,
            settings.scratch_pad_x.zip(settings.scratch_pad_y),
            settings.show_key_hints,
            recording_hint,
            layer_shell,
            on_key,
        ),
        dictation: Dictation::new(Duration::from_millis(settings.min_hold_ms.into())),
        settings,
        keyboard,
        last_portal_paste: Rc::default(),
        capture,
        engine,
        sender,
        session_bus,
        generation: 0,
        audio: None,
        view: DraftView::default(),
        final_text: None,
        output: None,
        key_down_at: now,
        recording_started_at: now,
        next_recording_started_at: now,
        last_activity: now,
        models_ready: false,
        deadline: None,
        released_at: now,
        next_released_at: None,
        selection: None,
        message_until: None,
        trace: trace_store.map(|store| Trace {
            store,
            focus: Rc::default(),
        }),
        engine_trace: None,
        trace_id: None,
        tray: None,
        paused: false,
        problem: None,
        last_text: None,
        portal_cancel: None,
        kwin: None,
        fix_panel,
        fix_shortcut,
        holding: false,
        fix_first: false,
        to_fix: None,
        typed: None,
        typing: None,
        note: None,
    };
    if let (Keyboard::Evdev(_), Some(bus)) = (&app.keyboard, &app.session_bus) {
        match kwin::FocusWatch::start(bus, application_id) {
            Ok(watch) => app.kwin = Some(watch),
            Err(error) => {
                log::warn!("KWin focus: {error}; follow-up Dictations get no space")
            }
        }
    }
    if let (Some(trace), Some(bus)) = (&app.trace, &app.session_bus) {
        let focus = trace.focus.clone();
        let bus = bus.clone();
        glib::spawn_future_local(async move {
            match a11y::FocusTracker::new(&bus).await {
                Ok(tracker) => {
                    focus.replace(Some(Rc::new(tracker)));
                }
                Err(error) => log::warn!("Text Trace read-back unavailable: {error}"),
            }
        });
    }
    if open_trace {
        application.activate_action(TEXT_TRACE_ACTION, None);
    }
    if let Some(error) = key_problem {
        let message = format!("The Talk Key does not work: {error}");
        app.problem = Some(message.trim_end_matches('.').to_owned());
        app.show_message(&message);
    } else if let Some(message) = warning {
        app.show_message(&message);
    }
    let app = Rc::new(RefCell::new(app));
    let main_loop = glib::MainLoop::new(None, false);
    let quit = main_loop.clone();
    {
        // Closing the GNOME message window ends LiveTyper only when there is no tray to quit from.
        let app_for_close = Rc::downgrade(&app);
        app.borrow().pad.connect_close(move || {
            let has_tray = app_for_close
                .upgrade()
                .is_some_and(|app| app.try_borrow().is_ok_and(|app| app.tray.is_some()));
            if !has_tray {
                quit.quit();
            }
            !has_tray
        });
    }
    let tray_bus = app.borrow().session_bus.clone();
    if let Some(bus) = tray_bus {
        let quit = main_loop.clone();
        let application = application.clone();
        let sender = app.borrow().sender.clone();
        match tray::Tray::new(&bus, move |command| match command {
            tray::MenuCommand::TextTrace => application.activate_action(TEXT_TRACE_ACTION, None),
            tray::MenuCommand::TogglePause => {
                let _ = sender.unbounded_send(Message::TogglePause);
            }
            tray::MenuCommand::PasteLast => {
                let _ = sender.unbounded_send(Message::PasteLast);
            }
            tray::MenuCommand::FixWord => {
                let _ = sender.unbounded_send(Message::FixLast);
            }
            tray::MenuCommand::EditReplacements => {
                let path = crate::paths::replacements_file();
                if let Err(error) = replacements::create(&path) {
                    log::error!("cannot make {}: {error}", path.display());
                }
                open_file(&path);
            }
            tray::MenuCommand::EditWords => {
                open_file(&crate::words::file_to_edit(crate::paths::words_file()))
            }
            tray::MenuCommand::OpenSettings => open_file(&crate::paths::settings_file()),
            tray::MenuCommand::OpenLog => open_file(&crate::paths::log_file()),
            tray::MenuCommand::Quit => quit.quit(),
        }) {
            Ok(tray) => app.borrow_mut().tray = Some(tray),
            Err(error) => log::warn!("{error}"),
        }
    }
    let tick = app.clone();
    let messages = glib::spawn_future_local(async move {
        let mut next_frame = Instant::now();
        loop {
            let wait = {
                let app = tick.borrow();
                if app.audio.is_some()
                    || app.output.is_some()
                    || app.deadline.is_some()
                    || app.message_until.is_some()
                {
                    next_frame.saturating_duration_since(Instant::now())
                } else {
                    // Capture's open/failed state changes outside this queue. Keep the
                    // tray current while leaving a hidden, idle Scratch Pad asleep.
                    Duration::from_millis(500)
                }
            };
            // A key, decode result or tray command wakes immediately, including
            // while the idle timer sleeps. Dropping the losing timeout removes it.
            let event = select(receiver.next(), Box::pin(glib::timeout_future(wait))).await;
            let mut app = tick.borrow_mut();
            match event {
                Either::Left((Some(message), _)) => app.receive(message),
                Either::Left((None, _)) => break,
                Either::Right(_) => {}
            }
            while let Ok(message) = receiver.try_recv() {
                app.receive(message);
            }
            let frame_due = Instant::now() >= next_frame;
            app.tick(frame_due);
            app.pad.flush_overlay();
            if frame_due {
                next_frame = Instant::now() + FRAME;
                if let Keyboard::Portal { shortcuts } = &app.keyboard
                    && let Some(shell) = app.pad.shell_bus()
                {
                    let sender = app.sender.clone();
                    shortcuts.poll_control(&shell, move |event| {
                        let _ = sender.unbounded_send(Message::Key(event, Instant::now()));
                    });
                }
            }
        }
    });
    main_loop.run();
    messages.abort();
    Ok(())
}

impl App {
    fn set_escape(&self, enabled: bool) {
        self.keyboard.set_escape(enabled);
        self.pad.set_escape(enabled);
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Key(KeyEvent::TalkDown, _) if self.paused => {
                self.show_message("Dictation is paused. Resume it from the tray menu.");
            }
            Message::Key(KeyEvent::TalkUp, _) if self.paused => {}
            // The panel has the keyboard. A Dictation would hide the text that waits in it.
            Message::Key(KeyEvent::TalkDown, _)
                if self.fix_panel.as_ref().is_some_and(FixPanel::is_open) => {}
            Message::Key(KeyEvent::TalkDown, at) => {
                self.key_down_at = at;
                self.step(Event::TalkKeyDown);
            }
            Message::Key(KeyEvent::TalkUp, at) => {
                self.step(Event::TalkKeyUp {
                    held: at.saturating_duration_since(self.key_down_at),
                });
            }
            Message::Key(KeyEvent::Escape, _) => {
                // A portal paste that still waits for the focus or the modifiers stops, as on
                // Windows and KDE. With a next Dictation, Escape cancels that one instead.
                if self.dictation.next() == Next::None
                    && let Some(cancel) = self.portal_cancel.take()
                {
                    log::info!("paste cancelled before the paste keys");
                    cancel.set(true);
                    self.set_escape(false);
                } else if self.dictation.next() == Next::None && self.output.take().is_some() {
                    self.set_escape(false);
                    self.step(Event::PasteDone);
                } else {
                    self.step(Event::Escape);
                }
            }
            Message::Engine(EngineEvent::Ready { generation }) => {
                if generation != self.generation {
                    return;
                }
                self.models_ready = true;
                self.problem = None;
                match self.dictation.state() {
                    State::Recording => self.pad.status(Status::Listening),
                    State::Finishing if self.deadline.is_none() => {
                        self.set_deadline(self.audio_duration() / 2);
                    }
                    _ => {}
                }
            }
            Message::Engine(EngineEvent::Loading { generation })
                if generation == self.generation && self.dictation.state() == State::Recording =>
            {
                self.pad.status(Status::Loading);
            }
            Message::Engine(EngineEvent::Draft { generation, view })
                if generation == self.generation
                    && matches!(self.dictation.state(), State::Recording | State::Finishing) =>
            {
                if self.expire_deadline() {
                    return;
                }
                self.problem = None;
                self.view = view;
                if self.dictation.next() == Next::None {
                    self.pad.draft(&self.view);
                }
            }
            Message::Engine(EngineEvent::Final {
                generation,
                text,
                mut stats,
            }) if generation == self.generation && self.dictation.state() == State::Finishing => {
                if self.expire_deadline() {
                    return;
                }
                self.engine_trace = stats.trace.take().map(|trace| *trace);
                self.problem = None;
                self.selection = Some(stats.final_selection.as_str());
                log::info!(
                    "dictation: audio {:.1} s, {} words, model load {:?} ms, first text {:?} ms, {} recasts, last recast {:?} ms, preview cancellation {:?} ms",
                    stats.audio_ms as f64 / 1000.0,
                    stats.final_words,
                    stats.load_ms,
                    stats.first_text_ms,
                    stats.recasts,
                    stats.final_recast_ms,
                    stats.preview_cancel_ms,
                );
                self.final_text = Some(text);
                self.step(Event::DraftFinal);
            }
            Message::Engine(EngineEvent::Error {
                generation,
                message,
            }) if generation == self.generation => {
                if matches!(self.dictation.state(), State::Recording | State::Finishing) {
                    self.fail(&message);
                }
            }
            Message::Engine(_) => {}
            Message::MicrophoneError(message) => {
                if self.dictation.next() != Next::None {
                    // The microphone records for the next Dictation: only that one stops. Tell
                    // the user, as the Windows app does.
                    log::warn!("{message}");
                    self.step(Event::Escape);
                    self.show_message(&message);
                } else if matches!(self.dictation.state(), State::Recording | State::Finishing) {
                    self.fail(&message);
                }
            }
            Message::TogglePause => self.toggle_pause(),
            Message::PasteLast => self.paste_last(),
            Message::FixLast => self.fix_last(),
            Message::Fixed(fixed) => self.fixed(fixed),
            Message::PortalKeysGoing => {
                self.portal_cancel = None;
                if self.dictation.next() == Next::None {
                    self.set_escape(false);
                }
            }
            Message::OutputCancelled => {
                self.portal_cancel = None;
                self.step(Event::PasteDone);
            }
            Message::OutputFailed(text) => self.copy_output(&text),
            Message::OutputDone => {
                self.typed = self.typing.take();
                if let Some(trace) = &self.trace {
                    trace.set_paste_result(self.trace_id, "ok");
                    if let Some(sent) = trace.sent_chars(self.trace_id) {
                        trace.read_back(self.trace_id, sent);
                    }
                }
                self.step(Event::PasteDone);
                self.show_note_or_fix_hint();
            }
            Message::PortalOutputFailed { text, error } => {
                self.portal_cancel = None;
                log::warn!("Portal could not insert the dictation: {error}");
                self.step(Event::PasteDone);
                // A window, so that the user can select and copy the text.
                self.pad.show_window(Status::Message(
                    "Automatic paste unavailable. Last dictation:",
                ));
                self.message_until = None;
                self.pad.draft(&DraftView {
                    checked: text,
                    unchecked: String::new(),
                });
            }
        }
    }

    fn step(&mut self, event: Event) {
        self.handle_action(event);
    }

    /// Shows the tray icon for the current state, with the reason in its tooltip.
    fn update_tray(&self) {
        let Some(tray) = &self.tray else { return };
        let state = self.dictation.state();
        let recording = state == State::Recording || self.dictation.next() == Next::Recording;
        // On GNOME, the key that GNOME bound; it can differ from the setting.
        let talk_key = match &self.keyboard {
            Keyboard::Portal { shortcuts } => {
                shortcuts.bound_key().unwrap_or(&self.settings.talk_key)
            }
            _ => &self.settings.talk_key,
        };
        let (icon, tip) = if self.paused {
            (
                tray::IconState::Muted,
                "Paused. Choose Resume dictation in this menu.".to_owned(),
            )
        } else if recording {
            (tray::IconState::Recording, "Recording".to_owned())
        } else if matches!(state, State::Finishing | State::Pasting) {
            (tray::IconState::Busy, "Finishing".to_owned())
        } else if let Some(problem) = &self.problem {
            (tray::IconState::Muted, format!("Cannot dictate: {problem}"))
        } else if self.capture.is_failing() {
            (
                tray::IconState::Muted,
                "The microphone cannot open".to_owned(),
            )
        } else if !self.capture.is_open() {
            (
                tray::IconState::Muted,
                format!("Microphone closed. It opens when you hold {}.", talk_key),
            )
        } else {
            (
                tray::IconState::Ready,
                format!("Hold {talk_key} to dictate"),
            )
        };
        tray.set_state(icon, &tip);
        tray.set_menu(tray::MenuState {
            paused: self.paused,
            can_fix: self.fix_panel.is_some(),
            can_paste_last: self.last_text.is_some()
                && self.to_fix.is_none()
                && state == State::Idle
                && self.output.is_none()
                && !self.paused,
        });
    }

    /// Pastes the last Dictation's text again, into the window that has the focus, as on
    /// Windows. It takes the same path as a Dictation's text, without the follow-up space.
    fn paste_last(&mut self) {
        // The Talk Key can start a Dictation while the menu shows.
        if self.dictation.state() != State::Idle || self.output.is_some() || self.paused {
            log::info!("Paste Last Dictation not done: a Dictation runs");
            return;
        }
        let Some(text) = self.last_text.clone() else {
            return;
        };
        self.trace_id = None;
        let now = Instant::now();
        self.output = Some(PendingOutput {
            text,
            until: now + PASTE_LAST_DELAY + MODIFIER_WAIT,
            not_before: now + PASTE_LAST_DELAY,
            follow_up: false,
            target: None,
            replaces: None,
        });
    }

    /// Pausing cancels a Dictation that records (one that finishes still pastes) and closes the
    /// microphone. Resuming opens it again if it must be open all the time.
    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused
            && (self.dictation.state() == State::Recording
                || self.dictation.next() == Next::Recording)
        {
            self.step(Event::Escape);
        }
        self.capture.pause(self.paused);
        self.update_tray();
        self.show_message(if self.paused {
            "Dictation paused. Resume it from the tray menu."
        } else {
            "Dictation resumed."
        });
    }

    fn handle_action(&mut self, event: Event) {
        match self.dictation.handle(event) {
            Action::None => {}
            Action::Start => {
                self.recording_started_at = self.key_down_at;
                self.start_capture();
                self.start_engine(false);
            }
            Action::Cancel => {
                self.holding = false;
                self.fix_first = false;
                self.capture.stop();
                self.engine.cancel(self.generation);
                self.deadline = None;
                self.audio = None;
                self.last_activity = Instant::now();
                self.set_escape(false);
                self.pad.hide();
            }
            Action::Finish => self.finish_capture(true),
            Action::Paste => {
                self.engine.cancel(self.generation);
                self.deadline = None;
                self.last_activity = Instant::now();
                if self.dictation.next() == Next::None {
                    self.audio = None;
                    self.pad.hide();
                }
                let selection = self.selection.take().unwrap_or("deadline-draft");
                log::info!(
                    "dictation selection: {selection}, {} ms after release",
                    self.released_at.elapsed().as_millis()
                );
                let text = insertion_text(self.final_text.take(), &self.view);
                self.trace_id = self.trace.as_ref().map(|trace| {
                    let time = glib::DateTime::now_local()
                        .and_then(|now| now.format("%H:%M:%S"))
                        .map(|time| time.to_string())
                        .unwrap_or_default();
                    let mut engine = self.engine_trace.take().unwrap_or_else(|| EngineTrace {
                        selection,
                        final_text: text.clone(),
                        ..EngineTrace::default()
                    });
                    if engine.selection != selection {
                        // The release deadline won over the engine's own pick.
                        engine.selection = selection;
                        engine.final_text.clone_from(&text);
                    }
                    trace.store.borrow_mut().push(time, Some(engine))
                });
                let text = replacements::apply(
                    &replacements::load(&crate::paths::replacements_file()),
                    &text,
                );
                if text.is_empty() {
                    self.holding = false;
                    self.fix_first = false;
                    if self.dictation.next() == Next::None {
                        self.set_escape(false);
                    }
                    self.step(Event::PasteDone);
                } else {
                    self.last_text = Some(text.clone());
                    let now = Instant::now();
                    self.output = Some(PendingOutput {
                        text,
                        until: now + MODIFIER_WAIT,
                        not_before: now,
                        follow_up: true,
                        target: None,
                        replaces: None,
                    });
                }
            }
            Action::StartNext => {
                // The user speaks on: the text that finishes goes out as it is.
                self.holding = false;
                self.fix_first = false;
                self.next_recording_started_at = self.key_down_at;
                self.next_released_at = None;
                self.start_capture();
            }
            Action::CancelNext => {
                self.capture.stop();
                self.audio = None;
                if self.dictation.state() == State::Finishing {
                    self.pad.show_overlay(Status::Finishing);
                    self.pad.draft(&self.view);
                } else {
                    self.set_escape(self.output.is_some());
                    self.pad.hide();
                }
            }
            Action::FinishNext => self.finish_capture(false),
            Action::Resume { cancel, recorded } => {
                self.recording_started_at = self.next_recording_started_at;
                if cancel {
                    self.engine.cancel(self.generation);
                }
                self.deadline = None;
                self.start_engine(recorded);
            }
        }
    }

    fn start_capture(&mut self) {
        log::info!("Dictation recording started");
        let audio = Arc::new(AudioBuffer::default());
        self.capture.start(audio.clone());
        self.audio = Some(audio);
        self.message_until = None;
        self.set_escape(true);
        self.pad.show_overlay(if self.models_ready {
            Status::Listening
        } else {
            Status::Loading
        });
    }

    fn start_engine(&mut self, recorded: bool) {
        self.generation += 1;
        let audio = self.audio.clone().expect("dictation has a capture buffer");
        self.engine.start(self.generation, audio);
        self.view = DraftView::default();
        self.final_text = None;
        self.selection = None;
        self.engine_trace = None;
        if recorded {
            self.released_at = self.next_released_at.take().unwrap_or_else(Instant::now);
            self.engine.stop(self.generation);
            if self.models_ready {
                self.set_deadline(self.audio_duration() / 2);
            }
        }
    }

    fn finish_capture(&mut self, current: bool) {
        self.capture.stop();
        log::info!(
            "Dictation recording finished ({} ms of audio)",
            self.audio_duration().as_millis()
        );
        self.pad.status(Status::Finishing);
        if current {
            self.released_at = Instant::now();
            self.holding = self.fix_panel.is_some()
                && self.settings.fix_word_hold_ms > 0
                && Chord::parse(&self.settings.talk_key).is_ok_and(|chord| chord.has_modifier())
                && !self.keyboard.modifiers_released();
            self.fix_first = false;
            self.engine.stop(self.generation);
            if self.models_ready {
                self.set_deadline(Duration::ZERO);
            }
        } else {
            self.next_released_at = Some(Instant::now());
        }
    }

    fn audio_duration(&self) -> Duration {
        let samples = self.audio.as_ref().map_or(0, |audio| audio.len());
        Duration::from_millis((samples * 1000 / SAMPLE_RATE) as u64)
    }

    fn set_deadline(&mut self, extra: Duration) {
        self.deadline = Some(
            Instant::now()
                + Duration::from_millis(self.settings.release_deadline_ms.into())
                + extra,
        );
    }

    fn fail(&mut self, message: &str) {
        log::error!("{message}");
        self.problem = Some(message.trim_end_matches('.').to_owned());
        self.step(Event::Failed);
        if self.dictation.state() == State::Idle {
            self.show_message(message);
        }
    }

    fn show_message(&mut self, message: &str) {
        self.pad.show(Status::Message(message));
        self.message_until = Some(Instant::now() + MESSAGE_TIME);
    }

    /// After a paste: what a fix added, or how to fix a word.
    fn show_note_or_fix_hint(&mut self) {
        let note = self.note.take();
        if self.dictation.state() != State::Idle {
            return;
        }
        if let Some(note) = note {
            self.pad.show_small(&note);
            self.message_until = Some(Instant::now() + NOTE_TIME);
        } else if self.fix_shortcut.is_some() && self.settings.show_key_hints {
            self.pad
                .show_small(&format!("Wrong word? {}", self.settings.fix_word_key));
            self.message_until = Some(Instant::now() + FIX_HINT_TIME);
        }
    }

    /// Opens "Fix a word" if the user keeps a modifier of the Talk Key down after the release. A
    /// paste waits for the modifiers in any case, so a normal release loses no time.
    fn fix_before_paste(&mut self) {
        if self.holding {
            let hold = Duration::from_millis(self.settings.fix_word_hold_ms.into());
            if self.keyboard.modifiers_released() {
                self.holding = false;
            } else if self.released_at.elapsed() >= hold {
                self.holding = false;
                self.fix_first = true;
                if self.dictation.state() == State::Finishing {
                    self.pad.status(Status::FixNext);
                }
            }
        }
        if self.fix_first
            && let Some(panel) = &self.fix_panel
            && let Some(mut pending) = self.output.take()
        {
            self.fix_first = false;
            pending.target = self.kwin.as_ref().and_then(kwin::FocusWatch::active);
            // The panel handles Escape itself.
            self.set_escape(false);
            panel.open(&pending.text, false);
            self.to_fix = Some(pending);
        }
    }

    /// Opens "Fix a word" for the last Dictation, which is already pasted.
    fn fix_last(&mut self) {
        let Some(panel) = self.fix_panel.as_ref().filter(|panel| !panel.is_open()) else {
            return;
        };
        if self.dictation.state() != State::Idle || self.output.is_some() {
            return;
        }
        let Some(text) = &self.last_text else {
            self.show_message(&format!(
                "Nothing to fix yet. Hold {} to dictate.",
                self.settings.talk_key
            ));
            return;
        };
        self.message_until = None;
        self.pad.hide();
        panel.open(text, true);
    }

    fn fixed(&mut self, fixed: Option<Fixed>) {
        let before_paste = self.to_fix.take();
        let Some(fixed) = fixed else {
            if before_paste.is_some() {
                self.step(Event::PasteDone);
            }
            return;
        };
        self.note = save_fix(&fixed);
        let unchanged = self.last_text.as_ref() == Some(&fixed.text);
        self.last_text = Some(fixed.text.clone());
        let now = Instant::now();
        if let Some(pending) = before_paste {
            self.set_escape(true);
            self.output = Some(PendingOutput {
                text: fixed.text,
                until: now + MODIFIER_WAIT,
                not_before: now + AFTER_FIX_DELAY,
                ..pending
            });
        } else if unchanged {
            if let Some(note) = self.note.take() {
                self.show_message(&note);
            }
        } else {
            self.trace_id = None;
            let typed = self.typed.clone();
            // The space of a follow-up Dictation is part of the typed text.
            let space = typed
                .as_ref()
                .is_some_and(|typed| typed.text.starts_with(' '))
                && !fixed.text.starts_with(' ');
            self.output = Some(PendingOutput {
                text: if space {
                    format!(" {}", fixed.text)
                } else {
                    fixed.text
                },
                until: now + MODIFIER_WAIT,
                not_before: now + AFTER_FIX_DELAY,
                follow_up: false,
                target: typed.as_ref().map(|typed| typed.window),
                replaces: Some(typed.map(|typed| typed.text).unwrap_or_default()),
            });
        }
    }

    /// Changes the last Dictation in the app, if it is still before the text cursor there.
    fn replace_in_app(&mut self, pending: PendingOutput, old: String) {
        let kwin = self.kwin.as_ref();
        let typeable = |text: &str| text.bytes().all(|c| c.is_ascii_graphic() || c == b' ');
        let Some(window) = kwin
            .filter(|kwin| !kwin.is_terminal())
            .and_then(kwin::FocusWatch::active)
            .filter(|_| !old.is_empty() && typeable(&pending.text))
        else {
            self.copy_output(&pending.text);
            return;
        };
        self.typing = Some(Typed {
            text: pending.text.clone(),
            window,
        });
        let sender = self.sender.clone();
        let bus = self.session_bus.clone();
        thread::spawn(move || {
            let replaced =
                in_place::replace(&old, &pending.text, |text| type_text(text, bus.as_ref()));
            let _ = sender.unbounded_send(match replaced {
                Ok(()) => Message::OutputDone,
                Err(error) => {
                    log::info!("Fix a word: {error}; the corrected text is copied instead");
                    Message::OutputFailed(pending.text)
                }
            });
        });
    }

    fn copy_output(&mut self, text: &str) {
        let copied = self
            .session_bus
            .as_ref()
            .is_some_and(|bus| copy_to_plasma_clipboard(bus, text));
        if let Some(trace) = &self.trace {
            let result = if copied {
                "not typed; copied to the Klipper clipboard for the user to paste"
            } else {
                "not typed, and could not copy"
            };
            if trace.has_paste(self.trace_id) {
                trace.set_paste_result(self.trace_id, result);
            } else {
                trace.record_paste(
                    self.trace_id,
                    PasteTrace {
                        method: "Klipper clipboard copy".into(),
                        follow_up: None,
                        sent: text.to_owned(),
                        result: result.into(),
                    },
                );
            }
        }
        self.typing = None;
        self.step(Event::PasteDone);
        let note = self.note.take().map_or(String::new(), |note| note + " ");
        if self.dictation.state() == State::Idle {
            if copied {
                self.show_message(&format!("{note}Text copied. Press Ctrl+V to paste it."));
            } else {
                self.show_message("Could not insert or copy the dictation.");
                self.pad.draft(&DraftView {
                    checked: text.to_owned(),
                    unchecked: String::new(),
                });
            }
        } else if !copied {
            log::warn!("Could not insert or copy the last dictation.");
        }
    }

    fn paste_with_portal(&self, text: String, follow_up: bool, cancel: Rc<Cell<bool>>) {
        let trace = self.trace.clone();
        let trace_id = self.trace_id;
        let bus = self
            .session_bus
            .clone()
            .expect("portal requires a session bus");
        let shell = self.pad.shell_bus();
        let started = self.recording_started_at;
        let last_paste = self.last_portal_paste.clone();
        let sender = self.sender.clone();
        glib::spawn_future_local(async move {
            let result = async {
                // Remember which editor had focus before the portal can show its dialog.
                let expected = if let Some(shell) = &shell {
                    match pad::paste_target(shell).await {
                        Some((0, _)) => {
                            return Err("No GNOME window is focused for automatic paste.".into());
                        }
                        Some((target, _)) => Some(target),
                        None => None,
                    }
                } else {
                    None
                };
                let session = portal::PasteSession::new(&bus).await?;
                let target = if let (Some(shell), Some(expected)) = (&shell, expected) {
                    let started_waiting = Instant::now();
                    loop {
                        let Some((current, modifiers_held)) = pad::paste_target(shell).await else {
                            return Err("Could not verify GNOME focus for automatic paste.".into());
                        };
                        if cancel.get() {
                            return Err(PASTE_CANCELLED.into());
                        }
                        let elapsed = started_waiting.elapsed();
                        if current == expected {
                            // Shift, Alt or Super would change the synthetic Ctrl+V.
                            if !modifiers_held {
                                break Some(current);
                            }
                            if elapsed >= MODIFIER_WAIT {
                                return Err(
                                    "Modifiers are still held. Paste the draft manually.".into()
                                );
                            }
                        } else if elapsed >= PORTAL_FOCUS_TIMEOUT {
                            return Err("GNOME did not return focus to the original window.".into());
                        }
                        glib::timeout_future(PORTAL_FOCUS_POLL).await;
                    }
                } else {
                    // Without the optional extension, allow GNOME time to dismiss its dialog.
                    glib::timeout_future(PORTAL_FOCUS_FALLBACK).await;
                    None
                };
                if cancel.get() {
                    return Err(PASTE_CANCELLED.into());
                }
                // Terminals paste with Ctrl+Shift+V, as on Windows.
                let terminal = match (&shell, target) {
                    (Some(shell), Some(_)) => pad::paste_target_class(shell)
                        .await
                        .is_some_and(|class| portal::is_terminal_class(&class)),
                    _ => false,
                };
                let method = if terminal {
                    "Remote Desktop portal Ctrl+Shift+V (terminal)"
                } else {
                    "Remote Desktop portal Ctrl+V"
                };
                let _ = sender.unbounded_send(Message::PortalKeysGoing);
                let (sent, follow_up) = if follow_up {
                    let (sent, why) =
                        portal::follow_up_text(&text, target, started, last_paste.get());
                    (sent, Some(why))
                } else {
                    (text.clone(), None)
                };
                if let Some(trace) = &trace {
                    trace.record_paste(
                        trace_id,
                        PasteTrace {
                            method: method.into(),
                            follow_up,
                            sent: sent.clone(),
                            result: "pending".into(),
                        },
                    );
                }
                session
                    .paste(sent, terminal, async {
                        if let (Some(shell), Some(target)) = (&shell, target)
                            && pad::paste_target(shell).await != Some((target, false))
                        {
                            return Err("Focus or modifiers changed before automatic paste.".into());
                        }
                        Ok(())
                    })
                    .await?;
                last_paste.set(target.map(|target| (target, Instant::now())));
                Ok(())
            }
            .await;
            let message = match result {
                Ok(()) => {
                    log::info!("Dictation sent through the Remote Desktop paste portal");
                    Message::OutputDone
                }
                Err(error) if error == PASTE_CANCELLED => {
                    if let Some(trace) = &trace {
                        if !trace.has_paste(trace_id) {
                            trace.record_paste(
                                trace_id,
                                PasteTrace {
                                    method: "Remote Desktop portal Ctrl+V".into(),
                                    follow_up: None,
                                    sent: text.clone(),
                                    result: String::new(),
                                },
                            );
                        }
                        trace.set_paste_result(trace_id, PASTE_CANCELLED);
                    }
                    Message::OutputCancelled
                }
                Err(error) => {
                    if let Some(trace) = &trace {
                        if !trace.has_paste(trace_id) {
                            trace.record_paste(
                                trace_id,
                                PasteTrace {
                                    method: "Remote Desktop portal Ctrl+V".into(),
                                    follow_up: None,
                                    sent: text.clone(),
                                    result: String::new(),
                                },
                            );
                        }
                        trace.set_paste_result(trace_id, &format!("failed: {error}"));
                    }
                    Message::PortalOutputFailed { text, error }
                }
            };
            let _ = sender.unbounded_send(message);
        });
    }

    fn expire_deadline(&mut self) -> bool {
        if self.dictation.state() != State::Finishing
            || !self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return false;
        }
        self.step(Event::DraftFinal);
        true
    }

    /// Whether the window that this text is for has the focus again.
    fn has_focus(&self, output: &PendingOutput) -> bool {
        let active = self.kwin.as_ref().and_then(kwin::FocusWatch::active);
        output.target.is_none() || output.target == active
    }

    fn tick(&mut self, animate: bool) {
        self.expire_deadline();
        self.update_tray();
        let now = Instant::now();
        if self.message_until.is_some_and(|deadline| now >= deadline) {
            self.message_until = None;
            self.pad.hide();
        }
        self.fix_before_paste();
        if animate && let Some(audio) = &self.audio {
            if audio.is_closed() {
                self.pad.clear_meter();
            } else if let Some(level) = audio.take_level() {
                self.pad.update_meter(level);
            }
        }
        if self
            .output
            .as_ref()
            .is_some_and(|output| now >= output.not_before && self.has_focus(output))
            && self.keyboard.modifiers_released()
        {
            let pending = self.output.take().unwrap();
            let portal = matches!(self.keyboard, Keyboard::Portal { .. });
            // A portal paste can still wait for the focus: Escape stays armed until its keys go.
            if self.dictation.next() == Next::None && !portal {
                self.set_escape(false);
            }
            if portal {
                let cancel = Rc::new(Cell::new(false));
                self.portal_cancel = Some(cancel.clone());
                self.paste_with_portal(pending.text, pending.follow_up, cancel);
            } else if let Some(old) = pending.replaces.clone() {
                self.replace_in_app(pending, old);
            } else if pending
                .text
                .bytes()
                .all(|c| c.is_ascii_graphic() || c == b' ')
            {
                // The follow-up space rule, with the window from KWin, as on Windows and GNOME.
                let target = self.kwin.as_ref().and_then(kwin::FocusWatch::active);
                let (text, follow_up) = if pending.follow_up {
                    let (text, why) = portal::follow_up_text(
                        &pending.text,
                        target,
                        self.recording_started_at,
                        self.last_portal_paste.get(),
                    );
                    self.last_portal_paste
                        .set(target.map(|target| (target, Instant::now())));
                    (text, Some(why))
                } else {
                    (pending.text.clone(), None)
                };
                let pending = PendingOutput { text, ..pending };
                self.typing = target.map(|window| Typed {
                    text: pending.text.clone(),
                    window,
                });
                if let Some(trace) = &self.trace {
                    trace.record_paste(
                        self.trace_id,
                        PasteTrace {
                            method: "ydotool type".into(),
                            follow_up,
                            sent: pending.text.clone(),
                            result: "pending".into(),
                        },
                    );
                }
                let sender = self.sender.clone();
                let bus = self.session_bus.clone();
                thread::spawn(move || {
                    let event = match type_text(&pending.text, bus.as_ref()) {
                        Ok(()) => Message::OutputDone,
                        Err(error) => {
                            log::warn!("ydotool could not insert the dictation: {error}");
                            Message::OutputFailed(pending.text)
                        }
                    };
                    let _ = sender.unbounded_send(event);
                });
            } else {
                self.copy_output(&pending.text);
            }
        } else if self
            .output
            .as_ref()
            .is_some_and(|output| now >= output.until)
        {
            let pending = self.output.take().unwrap();
            if self.dictation.next() == Next::None {
                self.set_escape(false);
            }
            self.copy_output(&pending.text);
        }
        if self.dictation.state() == State::Idle
            && self.models_ready
            && self.settings.unload_after_min != 0
            && self.last_activity.elapsed()
                >= Duration::from_secs(u64::from(self.settings.unload_after_min) * 60)
        {
            self.engine.unload();
            self.models_ready = false;
        }
    }
}

/// Writes what the user chose to keep, and says so.
fn save_fix(fixed: &Fixed) -> Option<String> {
    let mut notes = Vec::new();
    if let Some(word) = &fixed.add {
        notes.push(match crate::words::add(&crate::paths::words_file(), word) {
            Ok(()) => format!("Added “{word}” to your words."),
            Err(error) => {
                log::error!("cannot add to the word list: {error}");
                "Could not add to your words. See the log.".to_owned()
            }
        });
    }
    for (heard, wanted) in &fixed.every_time {
        notes.push(
            match replacements::add(&crate::paths::replacements_file(), heard, wanted) {
                Ok(()) => format!("From now on, “{heard}” becomes “{wanted}”."),
                Err(error) => {
                    log::error!("cannot add to the automatic fixes: {error}");
                    "Could not save the automatic fix. See the log.".to_owned()
                }
            },
        );
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

// ydotool sends physical US key positions. Use the clipboard if KWin cannot confirm the layout.
fn uses_us_layout(bus: &gio::DBusConnection) -> Option<bool> {
    let query = |method| {
        bus.call_sync(
            Some("org.kde.keyboard"),
            "/Layouts",
            "org.kde.KeyboardLayouts",
            method,
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            250,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let layouts = query("getLayoutsList")?
        .try_child_get::<Vec<(String, String, String)>>(0)
        .ok()??;
    let active = query("getLayout")?.try_child_get::<u32>(0).ok()?? as usize;
    Some(is_plain_us_layout(layouts.get(active)?))
}

fn is_plain_us_layout((short_name, _, long_name): &(String, String, String)) -> bool {
    // KWin returns the layout code, the user display name, and the translated XKB name.
    short_name == "us" && long_name == "English (US)"
}

/// Opens a file in its default app, or in the default text editor if no app is set for its type
/// (for example `.toml`), as the Windows app falls back to Notepad.
fn open_file(path: &std::path::Path) {
    let file = gio::File::for_path(path);
    let Err(error) =
        gio::AppInfo::launch_default_for_uri(&file.uri(), None::<&gio::AppLaunchContext>)
    else {
        return;
    };
    let editor = gio::AppInfo::default_for_type("text/plain", false);
    let opened = editor.is_some_and(|editor| {
        editor
            .launch(&[file], None::<&gio::AppLaunchContext>)
            .is_ok()
    });
    if !opened {
        log::error!("cannot open {}: {error}", path.display());
    }
}

fn type_text(text: &str, bus: Option<&gio::DBusConnection>) -> std::io::Result<()> {
    if bus.and_then(uses_us_layout) != Some(true) {
        return Err(std::io::Error::other(
            "the active keyboard layout is not plain US",
        ));
    }
    let mut child = Command::new("ydotool")
        .args([
            "type",
            "--key-delay=1",
            "--key-hold=1",
            "--escape=0",
            "--file=-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let written = child.stdin.take().unwrap().write_all(text.as_bytes());
    // A hung ydotoold must not hang the Dictation: stop ydotool, and the Klipper fallback runs.
    let limit = ydotool_time_limit(text);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(format!(
                "ydotool did not finish in {} ms",
                limit.as_millis()
            )));
        }
        thread::sleep(Duration::from_millis(20));
    };
    written?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(status.to_string()))
    }
}

/// How long ydotool may take: it types about one character per 2 ms (key delay and hold of
/// 1 ms each); the rest is a generous margin for a slow start.
fn ydotool_time_limit(text: &str) -> Duration {
    Duration::from_secs(5) + Duration::from_millis(10) * text.chars().count() as u32
}

// A Wayland window with no keyboard focus cannot claim the seat's clipboard.
fn copy_to_plasma_clipboard(bus: &gio::DBusConnection, text: &str) -> bool {
    bus.call_sync(
        Some("org.kde.klipper"),
        "/klipper",
        "org.kde.klipper.klipper",
        "setClipboardContents",
        Some(&(text,).to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        250,
        gio::Cancellable::NONE,
    )
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::{is_plain_us_layout, ydotool_time_limit};
    use std::time::Duration;

    #[test]
    fn ydotool_gets_time_for_long_text_but_not_forever() {
        assert_eq!(ydotool_time_limit(""), Duration::from_secs(5));
        // 1000 characters type in about 2 s; the limit leaves room for a slow start.
        assert_eq!(
            ydotool_time_limit(&"a".repeat(1000)),
            Duration::from_secs(15)
        );
    }

    #[test]
    fn kde_layout_check_uses_the_long_name_and_ignores_the_display_name() {
        assert!(!is_plain_us_layout(&(
            "us".into(),
            String::new(),
            "English (Dvorak)".into(),
        )));
        assert!(is_plain_us_layout(&(
            "us".into(),
            "Work keyboard".into(),
            "English (US)".into(),
        )));
        assert!(!is_plain_us_layout(&(
            "gb".into(),
            "English (US)".into(),
            "English (UK)".into(),
        )));
    }
}
