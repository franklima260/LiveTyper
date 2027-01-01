//! The UI thread: the hidden owner window, the tray, the Scratch Pad and the Dictation state machine.
//!
//! Other threads (keys, microphone, engine, paste) send `UiEvent`s. The owner window wakes on
//! `WM_APP_EVENT` and handles them in order, so all UI state lives on this one thread.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EVENT_SYSTEM_FOREGROUND, FindWindowW, GetClassNameW, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, IsWindow, KillTimer, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT, WM_APP, WM_DESTROY, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::{Result, w};

use crate::audio::{AudioBuffer, Capture, KeepOpen, SAMPLE_RATE};
use crate::dictation::{Action, Dictation, Event, Next, State, insertion_text};
use crate::draft::DraftView;
use crate::engine::{Engine, EngineConfig, EngineEvent, Stats};
use crate::hotkey::{Hotkeys, KeyEvent};
use crate::icon::{IconState, Icons};
use crate::paste::{self, Cancel, PasteResult};
use crate::paths;
use crate::scratch_pad::{ScratchPad, Status};
use crate::settings::{MicrophoneOpen, Settings};
use crate::trace::{EngineTrace, FollowUp, PasteTrace, ReadBack, TraceStore};
use crate::trace_window::{self, SharedStore};
use crate::tray::{self, MenuCommand, MenuState, WM_TRAY};

pub enum UiEvent {
    Key(KeyEvent),
    Engine(EngineEvent),
    MicrophoneError(String),
    /// The paste keys of the Dictation went out: Escape no longer stops its paste.
    PasteKeysSent {
        dictation: u64,
        /// Ctrl+Shift+V went out, for a terminal.
        terminal: bool,
    },
    /// What the Target Text Box showed after a paste, for the Text Trace.
    ReadBack {
        trace_id: u64,
        read_back: ReadBack,
    },
    Pasted {
        /// The generation of the Dictation, or `None` for Paste Last Dictation.
        dictation: Option<u64>,
        result: PasteResult,
    },
}

const WM_APP_EVENT: u32 = WM_APP + 2;

const TIMER_LEVEL: usize = 1;
const TIMER_DEADLINE: usize = 2;
const TIMER_IDLE: usize = 3;
const TIMER_HIDE_MESSAGE: usize = 4;
const TIMER_PASTE: usize = 5;
/// Keeps the tray icon and tooltip current, as the Linux tick does (microphone open or closed).
const TIMER_TRAY: usize = 6;
const TRAY_INTERVAL_MS: u32 = 250;

const LEVEL_INTERVAL_MS: u32 = 33;
const IDLE_CHECK_MS: u32 = 60_000;
/// A paste that takes longer (for example, a hung clipboard owner) no longer blocks the Talk Key.
/// It includes the wait for the user to release Alt or Win before the paste keys.
const PASTE_GUARD_MS: u32 = paste::MODIFIER_WAIT.as_millis() as u32 + 5_000;
const NOT_PASTED_MESSAGE: &str = "Not pasted. Push Ctrl+V.";
/// How long a message shows in the Scratch Pad, as on Linux.
const MESSAGE_TIME: Duration = Duration::from_secs(6);
/// A Dictation that starts this soon after the last paste into the same window is a follow-up:
/// its text gets a space before it, so that it does not touch the last text.
const FOLLOW_UP_WINDOW: Duration = Duration::from_secs(30);
/// The Text Trace reads the Target Text Box back this long after a paste, as on Linux.
const READ_BACK_DELAY: Duration = Duration::from_millis(300);

static EVENTS: OnceLock<Sender<UiEvent>> = OnceLock::new();
static UI_HWND: AtomicIsize = AtomicIsize::new(0);
/// Explorer sends this message when it starts again; the tray icon must then be added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// `livetyper --text-trace` sends this message to the LiveTyper that runs.
static OPEN_TEXT_TRACE: AtomicU32 = AtomicU32::new(0);
const OPEN_TEXT_TRACE_NAME: windows::core::PCWSTR = w!("LiveTyper.OpenTextTrace");

/// Asks the LiveTyper that already runs to open its Text Trace window.
pub fn open_text_trace_in_running_app() {
    unsafe {
        let message = RegisterWindowMessageW(OPEN_TEXT_TRACE_NAME);
        let Ok(hwnd) = FindWindowW(w!("LiveTyperTray"), None) else {
            log::warn!("--text-trace: the running LiveTyper has no window yet");
            return;
        };
        // This process was started by the user, so it may hand the foreground on.
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
    }
}
/// The last foreground window of another app, for Paste Last Dictation from the tray menu.
static LAST_TARGET: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Sends an event to the UI thread. Safe to call from any thread.
pub fn post(event: UiEvent) {
    if let Some(sender) = EVENTS.get() {
        let _ = sender.send(event);
        let hwnd = UI_HWND.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_APP_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Runs `f` on the app, unless the app is already in use further up the stack.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn paint_scratch_pad() {
    with_app(|app| app.pad.paint());
}

struct App {
    hwnd: HWND,
    settings: Settings,
    dictation: Dictation,
    generation: u64,
    hotkeys: Option<Hotkeys>,
    capture: Capture,
    engine: Engine,
    pad: ScratchPad,
    icons: Icons,
    events: Receiver<UiEvent>,
    audio: Option<Arc<AudioBuffer>>,
    key_down_at: Instant,
    released_at: Instant,
    /// When the Talk Key went up for the next Dictation, while the current one finished.
    next_released_at: Option<Instant>,
    view: DraftView,
    final_text: Option<String>,
    stats: Option<Stats>,
    /// For Paste Last Dictation. In memory only.
    last_text: Option<String>,
    /// The window of the last paste, and when the paste started.
    last_paste: Option<(isize, Instant)>,
    last_activity: Instant,
    /// True until the engine reports that the models are ready, and again after an unload.
    models_unloaded: bool,
    /// The Talk Key is up but the models still load: the release deadline starts when they are
    /// ready. The value is the recorded audio, which the engine must then decode first.
    deadline_waits_for_models: Option<Duration>,
    deadline: Option<Instant>,
    /// Stops the Dictation's paste while it waits for the paste keys (Escape).
    paste_cancel: Option<Cancel>,
    /// Dictation is paused from the tray menu: the Talk Key does nothing and the microphone is
    /// closed.
    paused: bool,
    /// Why the last Dictation failed, for the tray tooltip, until a Dictation works again.
    problem: Option<String>,
    /// The tray icon and tooltip that show now.
    shown_tray: (IconState, String),
    /// The Text Trace, in memory only, when `text_trace` is on (ADR 0010).
    trace: Option<SharedStore>,
    /// The Text Trace entry of the text that is being pasted.
    trace_id: Option<u64>,
}

/// Creates the windows and the worker threads, then runs the message loop until Quit.
pub fn run(settings: Settings, startup_warning: Option<String>, open_trace: bool) -> Result<()> {
    let (sender, events) = mpsc::channel();
    let _ = EVENTS.set(sender);

    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        let class_name = w!("LiveTyperTray");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        });
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        OPEN_TEXT_TRACE.store(
            RegisterWindowMessageW(OPEN_TEXT_TRACE_NAME),
            Ordering::Relaxed,
        );
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("LiveTyper"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?
    };
    UI_HWND.store(hwnd.0 as isize, Ordering::Release);

    let icons = Icons::new()?;
    tray::add_icon(hwnd, icons.get(IconState::Ready), "LiveTyper")?;

    let mut warning = startup_warning;
    let hotkeys = match Hotkeys::new(&settings.talk_key, |key| post(UiEvent::Key(key))) {
        Ok(h) => Some(h),
        Err(message) => {
            log::error!("{message}");
            warning = Some(message);
            None
        }
    };
    if let Some(text) = &warning {
        tray::show_warning(hwnd, text);
    }

    let keep_open = match settings.microphone_open {
        MicrophoneOpen::Always => KeepOpen::Always,
        MicrophoneOpen::AfterUse => KeepOpen::After(Duration::from_secs(
            u64::from(settings.microphone_open_after_use_min) * 60,
        )),
        MicrophoneOpen::Dictation => KeepOpen::Never,
    };
    let capture = Capture::new(settings.microphone.clone(), keep_open, |message| {
        post(UiEvent::MicrophoneError(message));
    });
    let engine = Engine::new(
        EngineConfig {
            models_dir: settings.models_dir(),
            words_file: paths::words_file(),
            lookahead_ms: settings.lookahead_ms,
            recast_interval: Duration::from_millis(settings.recast_interval_ms.into()),
            recast_window_ms: i64::from(settings.recast_window_s) * 1000,
            live_threads: settings.live_threads,
            recast_threads: settings.recast_threads,
            text_trace: settings.text_trace,
        },
        |event| post(UiEvent::Engine(event)),
    );
    // Memory only; it exists only while the setting is on (ADR 0010).
    let trace: Option<SharedStore> = settings.text_trace.then(|| {
        Rc::new(RefCell::new(TraceStore::new(
            settings.text_trace_keep as usize,
        )))
    });
    if trace.is_some() {
        log::info!("Text Trace is on: the last Dictations are kept in memory only");
    }
    let anchor = settings.scratch_pad_x.zip(settings.scratch_pad_y);
    let pad = ScratchPad::new(anchor, settings.scratch_pad_width, settings.show_key_hints)?;

    unsafe {
        SetTimer(Some(hwnd), TIMER_IDLE, IDLE_CHECK_MS, None);
        SetTimer(Some(hwnd), TIMER_TRAY, TRAY_INTERVAL_MS, None);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }

    APP.with(|cell| {
        *cell.borrow_mut() = Some(App {
            hwnd,
            dictation: Dictation::new(Duration::from_millis(settings.min_hold_ms.into())),
            settings,
            generation: 0,
            hotkeys,
            capture,
            engine,
            pad,
            icons,
            events,
            audio: None,
            key_down_at: Instant::now(),
            released_at: Instant::now(),
            next_released_at: None,
            view: DraftView::default(),
            final_text: None,
            stats: None,
            last_text: None,
            last_paste: None,
            last_activity: Instant::now(),
            models_unloaded: true,
            deadline_waits_for_models: None,
            deadline: None,
            paste_cancel: None,
            paused: false,
            problem: None,
            shown_tray: (IconState::Ready, "LiveTyper".to_owned()),
            trace,
            trace_id: None,
        })
    });
    with_app(App::update_tray);
    if open_trace {
        with_app(App::open_text_trace);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            // Tab and Enter move between the controls of the Text Trace window.
            if trace_window::is_dialog_message(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    UI_HWND.store(0, Ordering::Release);
    APP.with(|cell| cell.borrow_mut().take());
    Ok(())
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                on_tray_click(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_EVENT => {
            if with_app(App::drain_events).is_none() {
                // The app is busy further up the stack: try again from the message loop.
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_EVENT, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with_app(|app| app.on_timer(wparam.0));
            LRESULT(0)
        }
        WM_DESTROY => {
            tray::remove_icon(hwnd);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m != 0 && m == OPEN_TEXT_TRACE.load(Ordering::Relaxed) => {
            with_app(App::open_text_trace);
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_app(|app| {
                let (state, tip) = app.shown_tray.clone();
                if let Err(e) = tray::add_icon(hwnd, app.icons.get(state), &tip) {
                    log::error!("tray icon after Explorer restart: {e}");
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The menu runs its own message loop, so the app must not be borrowed while it shows.
fn on_tray_click(hwnd: HWND) {
    let state = with_app(|app| MenuState {
        can_paste_last: app.last_text.is_some()
            && app.dictation.state() == State::Idle
            && !app.paused,
        paused: app.paused,
    })
    .unwrap_or_default();
    match tray::show_menu(hwnd, state) {
        Some(MenuCommand::TextTrace) => {
            with_app(App::open_text_trace);
        }
        Some(MenuCommand::TogglePause) => {
            with_app(App::toggle_pause);
        }
        Some(MenuCommand::PasteLast) => {
            let target = HWND(LAST_TARGET.load(Ordering::Relaxed) as *mut _);
            unsafe {
                if IsWindow(Some(target)).as_bool() {
                    let _ = SetForegroundWindow(target);
                }
            }
            with_app(App::paste_last);
        }
        Some(MenuCommand::EditWords) => {
            tray::open_file(&crate::words::file_to_edit(paths::words_file()))
        }
        Some(MenuCommand::OpenSettings) => tray::open_file(&paths::settings_file()),
        Some(MenuCommand::OpenLog) => tray::open_file(&paths::log_file()),
        Some(MenuCommand::Quit) => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        None => {}
    }
}

/// Remembers the foreground window of other apps (not the taskbar, which takes the focus on a tray click).
unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let mut pid = 0;
    let mut class = [0u16; 64];
    let class = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let len = GetClassNameW(hwnd, &mut class);
        String::from_utf16_lossy(&class[..len.max(0) as usize])
    };
    let shell = [
        "Shell_TrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
    ];
    if pid != unsafe { GetCurrentProcessId() } && !shell.contains(&class.as_str()) {
        LAST_TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
    }
}

impl App {
    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event);
        }
        self.update_tray();
    }

    fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
            && matches!(self.dictation.state(), State::Recording | State::Finishing)
    }

    fn handle(&mut self, event: UiEvent) {
        match event {
            UiEvent::Key(KeyEvent::TalkDown) if self.paused => {
                self.show_message(
                    "Dictation is paused. Resume it from the tray menu.".into(),
                    MESSAGE_TIME,
                );
            }
            UiEvent::Key(KeyEvent::TalkUp) if self.paused => {}
            UiEvent::Key(KeyEvent::TalkDown) => {
                self.key_down_at = Instant::now();
                if self.dictation.next() == Next::Recorded {
                    log::warn!("Talk Key push ignored: a next Dictation already waits");
                }
                self.step(Event::TalkKeyDown);
            }
            UiEvent::Key(KeyEvent::TalkUp) => {
                let held = self.key_down_at.elapsed();
                self.step(Event::TalkKeyUp { held });
            }
            UiEvent::Key(KeyEvent::Escape) => {
                // A paste that still waits for its keys (Alt or Win is down) can be stopped,
                // as on Linux. With a next Dictation, Escape cancels that one instead.
                if self.dictation.state() == State::Pasting
                    && self.dictation.next() == Next::None
                    && let Some(cancel) = self.paste_cancel.take()
                {
                    log::info!("paste cancelled before the paste keys");
                    cancel.cancel();
                    self.set_escape(false);
                } else {
                    self.step(Event::Escape);
                }
            }
            UiEvent::Engine(EngineEvent::Loading { generation }) => {
                if self.is_current(generation) && self.dictation.state() == State::Recording {
                    self.pad.set_status(Status::Loading);
                }
            }
            UiEvent::Engine(EngineEvent::Ready { generation }) => {
                self.models_unloaded = false;
                self.problem = None;
                if self.is_current(generation) && self.dictation.state() == State::Recording {
                    self.pad.set_status(Status::Listening);
                }
                // Also for an older generation: the models are ready for the current Dictation too.
                // The engine must first decode all audio recorded while they loaded.
                if let Some(backlog) = self.deadline_waits_for_models
                    && self.dictation.state() == State::Finishing
                {
                    self.start_deadline_after(backlog);
                }
            }
            UiEvent::Engine(EngineEvent::Draft { generation, view }) => {
                if self.is_current(generation) && self.expire_deadline() {
                    return;
                }
                if self.is_current(generation) {
                    self.problem = None;
                    self.view = view.clone();
                    // While a next Dictation records, the Scratch Pad shows that one.
                    if self.dictation.next() == Next::None {
                        self.pad.set_draft(view);
                    }
                }
            }
            UiEvent::Engine(EngineEvent::Final {
                generation,
                text,
                stats,
            }) => {
                if self.is_current(generation) && self.expire_deadline() {
                    return;
                }
                if self.is_current(generation) && self.dictation.state() == State::Finishing {
                    self.problem = None;
                    self.final_text = Some(text);
                    self.stats = Some(stats);
                    self.step(Event::DraftFinal);
                }
            }
            UiEvent::Engine(EngineEvent::Error {
                generation,
                message,
            }) => {
                if self.is_current(generation) {
                    let had_next = self.dictation.next() != Next::None;
                    self.step(Event::Failed);
                    if had_next {
                        log::error!("the last Dictation failed; the next one continues: {message}");
                    } else {
                        self.problem = Some(message.trim_end_matches('.').to_owned());
                        self.show_message(message, MESSAGE_TIME);
                    }
                }
            }
            UiEvent::MicrophoneError(message) => {
                if self.dictation.next() != Next::None {
                    // The microphone records for the next Dictation: only that one stops.
                    self.step(Event::Escape);
                    self.show_message(message, MESSAGE_TIME);
                } else if matches!(self.dictation.state(), State::Recording | State::Finishing) {
                    self.step(Event::Failed);
                    self.problem = Some(message.trim_end_matches('.').to_owned());
                    self.show_message(message, MESSAGE_TIME);
                }
            }
            UiEvent::PasteKeysSent {
                dictation,
                terminal,
            } => {
                if terminal {
                    self.update_trace_paste(|paste| {
                        paste.method = "clipboard, then Ctrl+Shift+V (terminal)".into();
                    });
                }
                if dictation == self.generation && self.dictation.state() == State::Pasting {
                    self.paste_cancel = None;
                    if self.dictation.next() == Next::None {
                        self.set_escape(false);
                    }
                }
            }
            UiEvent::ReadBack {
                trace_id,
                read_back,
            } => {
                if let Some(store) = &self.trace
                    && let Some(item) = store.borrow_mut().get_mut(trace_id)
                {
                    item.read_back = Some(read_back);
                }
            }
            UiEvent::Pasted { dictation, result } => {
                if let Some(generation) = dictation {
                    if generation == self.generation && self.dictation.state() == State::Pasting {
                        self.kill_timer(TIMER_PASTE);
                        self.paste_cancel = None;
                        self.log_dictation(result);
                        self.trace_paste_result(result);
                        if result == PasteResult::NotPasted && self.dictation.next() != Next::None {
                            log::warn!("not pasted; the next Dictation shows, so no message");
                        }
                        self.step(Event::PasteDone);
                        if self.dictation.state() == State::Idle {
                            self.set_escape(false);
                        }
                    } else {
                        log::info!("late paste result {result:?}: the paste guard ended it before");
                    }
                }
                if result == PasteResult::NotPasted && self.dictation.state() == State::Idle {
                    self.show_message(NOT_PASTED_MESSAGE.into(), MESSAGE_TIME);
                }
            }
        }
    }

    fn step(&mut self, event: Event) {
        let action = self.dictation.handle(event);
        self.act(action);
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Start => {
                self.generation += 1;
                let audio = Arc::new(AudioBuffer::default());
                self.capture.start(audio.clone());
                self.engine.start(self.generation, audio.clone());
                self.audio = Some(audio);
                self.view = DraftView::default();
                self.final_text = None;
                self.stats = None;
                self.set_escape(true);
                self.kill_timer(TIMER_HIDE_MESSAGE);
                self.pad.show(if self.models_unloaded {
                    Status::Loading
                } else {
                    Status::Listening
                });
                unsafe { SetTimer(Some(self.hwnd), TIMER_LEVEL, LEVEL_INTERVAL_MS, None) };
                self.update_tray();
            }
            Action::Cancel => {
                self.capture.stop();
                self.engine.cancel(self.generation);
                self.end_dictation();
                self.pad.hide();
                log::info!("dictation cancelled");
            }
            Action::Finish => {
                self.capture.stop();
                self.engine.stop(self.generation);
                self.released_at = Instant::now();
                self.pad.set_status(Status::Finishing);
                if self.models_unloaded {
                    // The deadline must not paste an empty Draft while the models load.
                    log::info!("release deadline waits for the models");
                    self.deadline_waits_for_models = Some(self.audio_duration());
                } else {
                    self.start_deadline();
                }
                self.update_tray();
            }
            Action::Paste => {
                self.engine.cancel(self.generation);
                let selection = self
                    .stats
                    .as_ref()
                    .map_or("deadline-draft", |s| s.final_selection.as_str());
                let text = insertion_text(self.final_text.take(), &self.view);
                self.trace_id = self.trace.clone().map(|store| {
                    let mut engine = self
                        .stats
                        .as_mut()
                        .and_then(|s| s.trace.take())
                        .map(|trace| *trace)
                        .unwrap_or_else(|| EngineTrace {
                            selection,
                            final_text: text.clone(),
                            ..EngineTrace::default()
                        });
                    if engine.selection != selection {
                        // The release deadline won over the engine's own pick.
                        engine.selection = selection;
                        engine.final_text.clone_from(&text);
                    }
                    store
                        .borrow_mut()
                        .push(trace_window::clock_time(), Some(engine))
                });
                log::info!(
                    "dictation selection: {selection}, {} ms after release, preview cancellation {:?} ms, final decode {:?} ms",
                    self.released_at.elapsed().as_millis(),
                    self.stats.as_ref().and_then(|s| s.preview_cancel_ms),
                    self.stats.as_ref().and_then(|s| s.final_recast_ms)
                );
                if self.dictation.next() == Next::None {
                    self.end_dictation();
                    self.pad.hide();
                } else {
                    // The next Dictation records: keep its microphone, Scratch Pad and Escape key.
                    self.end_finishing();
                }
                if text.trim().is_empty() {
                    match &self.stats {
                        Some(s) => log::info!(
                            "dictation: no text to paste; audio {:.1} s, speech starts at {}",
                            s.audio_ms as f64 / 1000.0,
                            s.speech_onset_ms
                                .map_or("-".to_owned(), |ms| format!("{ms} ms"))
                        ),
                        None => log::info!("dictation: no text to paste"),
                    }
                    self.step(Event::PasteDone);
                    return;
                }
                self.last_text = Some(text.clone());
                let (text, follow_up) = self.with_follow_up_space(text);
                if let (Some(store), Some(id)) = (&self.trace, self.trace_id)
                    && let Some(item) = store.borrow_mut().get_mut(id)
                {
                    item.paste = Some(PasteTrace {
                        method: "clipboard, then Ctrl+V".into(),
                        follow_up: Some(follow_up),
                        sent: text.clone(),
                        result: "pending".into(),
                    });
                }
                let generation = self.generation;
                // Escape stays with LiveTyper until the paste keys go out (see `PasteKeysSent`).
                let cancel = Cancel::default();
                self.paste_cancel = Some(cancel.clone());
                self.set_escape(true);
                paste::start(
                    text,
                    cancel,
                    move |terminal| {
                        post(UiEvent::PasteKeysSent {
                            dictation: generation,
                            terminal,
                        })
                    },
                    move |result| {
                        post(UiEvent::Pasted {
                            dictation: Some(generation),
                            result,
                        })
                    },
                );
                unsafe { SetTimer(Some(self.hwnd), TIMER_PASTE, PASTE_GUARD_MS, None) };
            }
            Action::StartNext => {
                // The microphone opens now, so that no word is lost. The engine gets the audio
                // when the last Dictation is pasted, and then decodes it faster than real time.
                log::info!("next Dictation starts while the last one finishes");
                let audio = Arc::new(AudioBuffer::default());
                self.capture.start(audio.clone());
                self.audio = Some(audio);
                self.next_released_at = None;
                self.set_escape(true);
                self.kill_timer(TIMER_HIDE_MESSAGE);
                self.pad.set_draft(DraftView::default());
                self.pad.show(Status::Listening);
                unsafe { SetTimer(Some(self.hwnd), TIMER_LEVEL, LEVEL_INTERVAL_MS, None) };
                self.update_tray();
            }
            Action::CancelNext => {
                self.capture.stop();
                self.next_released_at = None;
                log::info!("next Dictation cancelled");
                if self.dictation.state() == State::Finishing {
                    self.audio = None;
                    self.kill_timer(TIMER_LEVEL);
                    self.pad.set_draft(self.view.clone());
                    self.pad.show(Status::Finishing);
                    self.update_tray();
                } else {
                    // The last Dictation already pastes: end everything, as a paste without a next
                    // Dictation does.
                    self.end_dictation();
                    self.pad.hide();
                    // Its paste can still wait for its keys: a second Escape stops it.
                    if self.paste_cancel.is_some() {
                        self.set_escape(true);
                    }
                }
            }
            Action::FinishNext => {
                self.capture.stop();
                self.next_released_at = Some(Instant::now());
                self.pad.set_status(Status::Finishing);
                self.update_tray();
            }
            Action::Resume { cancel, recorded } => {
                if cancel {
                    self.engine.cancel(self.generation);
                    self.end_finishing();
                }
                self.generation += 1;
                let audio = self.audio.clone().unwrap_or_default();
                self.engine.start(self.generation, audio.clone());
                self.view = DraftView::default();
                self.final_text = None;
                self.stats = None;
                if recorded {
                    self.engine.stop(self.generation);
                    self.released_at = self.next_released_at.take().unwrap_or_else(Instant::now);
                    // The engine must first decode all of the recorded audio.
                    let recorded = samples_duration(audio.len());
                    if self.models_unloaded {
                        self.deadline_waits_for_models = Some(recorded);
                    } else {
                        self.start_deadline_after(recorded);
                    }
                } else {
                    self.update_tray();
                }
            }
        }
    }

    /// Adds a space before the text if it follows the last paste into the same window. Also
    /// returns why, for the Text Trace.
    fn with_follow_up_space(&mut self, text: String) -> (String, FollowUp) {
        let target = unsafe { GetForegroundWindow() }.0 as isize;
        let audio =
            Duration::from_millis(self.stats.as_ref().map_or(0, |s| s.audio_ms.max(0) as u64));
        let window = FOLLOW_UP_WINDOW + audio;
        let same_target = self.last_paste.is_some_and(|(hwnd, _)| hwnd == target);
        let since_last = self.last_paste.map(|(_, at)| at.elapsed());
        let follow_up = same_target && since_last.is_some_and(|since| since < window);
        self.last_paste = Some((target, Instant::now()));
        let space_added = follow_up && needs_space_before(&text);
        let reason = FollowUp {
            same_target,
            seconds_since_last: since_last.map(|since| since.as_secs_f64()),
            window_seconds: window.as_secs_f64(),
            space_added,
        };
        let text = if space_added {
            format!(" {text}")
        } else {
            text
        };
        (text, reason)
    }

    /// Changes the paste record of the Dictation that is being pasted, if the trace is on.
    fn update_trace_paste(&self, change: impl FnOnce(&mut PasteTrace)) {
        if let (Some(store), Some(id)) = (&self.trace, self.trace_id)
            && let Some(paste) = store
                .borrow_mut()
                .get_mut(id)
                .and_then(|item| item.paste.as_mut())
        {
            change(paste);
        }
    }

    /// Records the paste result and, after a paste, reads the Target Text Box back (Text Trace).
    fn trace_paste_result(&mut self, result: PasteResult) {
        let text = match result {
            PasteResult::Pasted => "ok",
            PasteResult::NotPasted => "not pasted; the text is on the clipboard",
            PasteResult::Cancelled => "cancelled with Escape before the paste keys",
        };
        let mut sent_chars = None;
        self.update_trace_paste(|paste| {
            paste.result = text.into();
            sent_chars = Some(paste.sent.chars().count());
        });
        if let (PasteResult::Pasted, Some(trace_id), Some(sent_chars)) =
            (result, self.trace_id, sent_chars)
        {
            thread::spawn(move || {
                // As on Linux: give the target a moment to show the text.
                thread::sleep(READ_BACK_DELAY);
                let read_back = crate::read_back::read_back(sent_chars);
                post(UiEvent::ReadBack {
                    trace_id,
                    read_back,
                });
            });
        }
    }

    /// Ends the parts of the Dictation that finishes, but not the next Dictation.
    fn end_finishing(&mut self) {
        self.kill_timer(TIMER_DEADLINE);
        self.deadline = None;
        self.deadline_waits_for_models = None;
        self.last_activity = Instant::now();
    }

    /// Starts the release deadline: after it, the current Draft pastes without the last Recast.
    fn start_deadline(&mut self) {
        self.start_deadline_after(Duration::ZERO);
    }

    /// Starts the release deadline, longer by half of `audio` that the engine has not decoded yet.
    fn start_deadline_after(&mut self, audio: Duration) {
        self.deadline_waits_for_models = None;
        let ms = deadline_ms(self.settings.release_deadline_ms, audio);
        self.deadline = Some(Instant::now() + Duration::from_millis(ms.into()));
        unsafe { SetTimer(Some(self.hwnd), TIMER_DEADLINE, ms, None) };
    }

    /// The audio of the current Dictation's buffer.
    fn audio_duration(&self) -> Duration {
        samples_duration(self.audio.as_ref().map_or(0, |audio| audio.len()))
    }

    fn end_dictation(&mut self) {
        self.set_escape(false);
        self.kill_timer(TIMER_LEVEL);
        self.kill_timer(TIMER_DEADLINE);
        self.deadline = None;
        self.deadline_waits_for_models = None;
        self.audio = None;
        self.update_tray();
        self.last_activity = Instant::now();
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

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_LEVEL => {
                // As on Linux: a closed buffer clears the meter; no new audio keeps it as it is.
                if let Some(audio) = &self.audio {
                    if audio.is_closed() {
                        self.pad.clear_meter();
                    } else if let Some(level) = audio.take_level() {
                        self.pad.set_level(level);
                    }
                }
            }
            TIMER_DEADLINE => {
                self.expire_deadline();
            }
            TIMER_PASTE => {
                self.kill_timer(TIMER_PASTE);
                if self.dictation.state() == State::Pasting {
                    log::error!(
                        "paste did not end in {PASTE_GUARD_MS} ms: the Dictation ends without a paste result"
                    );
                    // A paste that still waits must not send its keys after the Dictation ended.
                    if let Some(cancel) = self.paste_cancel.take() {
                        cancel.cancel();
                    }
                    self.update_trace_paste(|paste| {
                        paste.result = format!("no paste result within {PASTE_GUARD_MS} ms");
                    });
                    self.step(Event::PasteDone);
                    if self.dictation.state() == State::Idle {
                        self.set_escape(false);
                    }
                }
            }
            TIMER_IDLE => {
                let limit = Duration::from_secs(u64::from(self.settings.unload_after_min) * 60);
                if self.settings.unload_after_min > 0
                    && !self.models_unloaded
                    && self.dictation.state() == State::Idle
                    && self.last_activity.elapsed() >= limit
                {
                    self.engine.unload();
                    self.models_unloaded = true;
                }
            }
            TIMER_HIDE_MESSAGE => {
                self.kill_timer(TIMER_HIDE_MESSAGE);
                if self.dictation.state() == State::Idle {
                    self.pad.hide();
                }
            }
            _ => {}
        }
        // TIMER_TRAY lands here too: the microphone can open or close without an event.
        self.update_tray();
    }

    fn show_message(&mut self, text: String, duration: Duration) {
        self.pad.show(Status::Message(text));
        unsafe {
            SetTimer(
                Some(self.hwnd),
                TIMER_HIDE_MESSAGE,
                duration.as_millis() as u32,
                None,
            )
        };
    }

    fn paste_last(&mut self) {
        // The Talk Key can start a Dictation while the menu shows.
        if self.dictation.state() != State::Idle {
            log::info!("Paste Last Dictation not done: a Dictation runs");
            return;
        }
        let Some(text) = self.last_text.clone() else {
            return;
        };
        // Give the target window a moment to take the focus back from the menu.
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            paste::start(
                text,
                Cancel::default(),
                |_| {},
                |result| {
                    post(UiEvent::Pasted {
                        dictation: None,
                        result,
                    })
                },
            );
        });
    }

    fn log_dictation(&self, result: PasteResult) {
        let after_release = self.released_at.elapsed().as_millis();
        match &self.stats {
            Some(s) => {
                let optional = |v: Option<u128>| v.map_or("-".to_owned(), |ms| format!("{ms} ms"));
                let mean = if s.recasts > 0 {
                    format!("{} ms", s.recast_total_ms / u128::from(s.recasts))
                } else {
                    "-".into()
                };
                let at = |v: Option<i64>| v.map_or("-".to_owned(), |ms| format!("{ms} ms"));
                log::info!(
                    "dictation: audio {:.1} s, speech starts at {}, first word shown at {} of audio, {} words; load {}, first text {}, recasts {} (mean {}), last recast {}, paste {:?} {} ms after release",
                    s.audio_ms as f64 / 1000.0,
                    at(s.speech_onset_ms),
                    at(s.first_text_audio_ms),
                    s.final_words,
                    optional(s.load_ms),
                    optional(s.first_text_ms),
                    s.recasts,
                    mean,
                    optional(s.final_recast_ms),
                    result,
                    after_release
                );
            }
            None => log::info!(
                "dictation: paste {result:?} {after_release} ms after release (no final Recast)"
            ),
        }
    }

    fn set_escape(&mut self, on: bool) {
        if let Some(hotkeys) = self.hotkeys.as_mut() {
            hotkeys.set_escape(on);
        }
    }

    /// Shows the tray icon for the current state, with the reason in its tooltip. The rules and
    /// texts are those of the Linux tray (`update_tray` in `src/linux.rs`).
    fn update_tray(&mut self) {
        let shown = tray_state(&TrayInput {
            paused: self.paused,
            recording: self.dictation.state() == State::Recording
                || self.dictation.next() == Next::Recording,
            finishing: matches!(self.dictation.state(), State::Finishing | State::Pasting),
            problem: self.problem.as_deref(),
            microphone_failing: self.capture.is_failing(),
            microphone_open: self.capture.is_open(),
            talk_key: &self.settings.talk_key,
        });
        if shown != self.shown_tray {
            tray::set_icon(
                self.hwnd,
                self.icons.get(shown.0),
                &format!("LiveTyper\n{}", shown.1),
            );
            self.shown_tray = shown;
        }
    }

    fn open_text_trace(&mut self) {
        trace_window::open(self.trace.clone());
    }

    /// Pausing cancels a Dictation that records (one that finishes still pastes) and closes the
    /// microphone. Resuming opens it again if it must be open all the time. As on Linux.
    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused
            && (self.dictation.state() == State::Recording
                || self.dictation.next() == Next::Recording)
        {
            self.step(Event::Escape);
        }
        self.capture.pause(self.paused);
        log::info!(
            "dictation {}",
            if self.paused { "paused" } else { "resumed" }
        );
        self.show_message(
            if self.paused {
                "Dictation paused. Resume it from the tray menu."
            } else {
                "Dictation resumed."
            }
            .into(),
            MESSAGE_TIME,
        );
        self.update_tray();
    }

    fn kill_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }
}

/// What the tray icon depends on.
struct TrayInput<'a> {
    paused: bool,
    recording: bool,
    finishing: bool,
    problem: Option<&'a str>,
    microphone_failing: bool,
    microphone_open: bool,
    talk_key: &'a str,
}

/// The tray icon and tooltip text, by the rules of the Linux tray, in the same order.
fn tray_state(input: &TrayInput) -> (IconState, String) {
    if input.paused {
        (
            IconState::Muted,
            "Paused. Choose Resume dictation in this menu.".to_owned(),
        )
    } else if input.recording {
        (IconState::Recording, "Recording".to_owned())
    } else if input.finishing {
        (IconState::Busy, "Finishing".to_owned())
    } else if let Some(problem) = input.problem {
        (IconState::Muted, format!("Cannot dictate: {problem}"))
    } else if input.microphone_failing {
        (IconState::Muted, "The microphone cannot open".to_owned())
    } else if !input.microphone_open {
        (
            IconState::Muted,
            format!(
                "Microphone closed. It opens when you hold {}.",
                input.talk_key
            ),
        )
    } else {
        (
            IconState::Ready,
            format!("Hold {} to dictate", input.talk_key),
        )
    }
}

/// The length of `samples` of microphone audio.
fn samples_duration(samples: usize) -> Duration {
    Duration::from_millis((samples * 1000 / SAMPLE_RATE) as u64)
}

/// The release deadline in ms: the setting, plus half of the audio that the engine has not decoded
/// yet (it decodes faster than real time). The Linux app uses the same rule.
fn deadline_ms(release_deadline_ms: u32, undecoded: Duration) -> u32 {
    release_deadline_ms.saturating_add((undecoded.as_millis() / 2).min(u32::MAX as u128) as u32)
}

/// True if a text that follows other text needs a space before it.
fn needs_space_before(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && !".,;:!?)]}'\"".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_up_gets_a_space_unless_it_starts_with_punctuation() {
        assert!(needs_space_before("This is attempt seven."));
        assert!(!needs_space_before(", and then"));
        assert!(!needs_space_before(" already"));
        assert!(!needs_space_before(""));
    }

    #[test]
    fn the_deadline_grows_with_audio_the_engine_must_still_decode() {
        assert_eq!(deadline_ms(2_000, Duration::ZERO), 2_000);
        // A 15 s take recorded while the models loaded: the engine decodes it after the release.
        assert_eq!(deadline_ms(2_000, Duration::from_secs(15)), 9_500);
        assert_eq!(deadline_ms(u32::MAX, Duration::from_secs(15)), u32::MAX);
    }

    fn tray(input: impl FnOnce(&mut TrayInput)) -> (IconState, String) {
        let mut base = TrayInput {
            paused: false,
            recording: false,
            finishing: false,
            problem: None,
            microphone_failing: false,
            microphone_open: true,
            talk_key: "Ctrl+Space",
        };
        input(&mut base);
        tray_state(&base)
    }

    #[test]
    fn the_tray_follows_the_linux_rules_in_order() {
        assert_eq!(
            tray(|_| {}),
            (IconState::Ready, "Hold Ctrl+Space to dictate".into())
        );
        assert_eq!(
            tray(|i| i.microphone_open = false),
            (
                IconState::Muted,
                "Microphone closed. It opens when you hold Ctrl+Space.".into()
            )
        );
        assert_eq!(
            tray(|i| i.microphone_failing = true),
            (IconState::Muted, "The microphone cannot open".into())
        );
        assert_eq!(
            tray(|i| i.problem = Some("no models")),
            (IconState::Muted, "Cannot dictate: no models".into())
        );
        assert_eq!(
            tray(|i| i.finishing = true),
            (IconState::Busy, "Finishing".into())
        );
        // Recording wins over finishing (a next Dictation records while the last one finishes).
        assert_eq!(
            tray(|i| {
                i.recording = true;
                i.finishing = true;
            }),
            (IconState::Recording, "Recording".into())
        );
        // Paused wins over everything.
        assert_eq!(
            tray(|i| {
                i.paused = true;
                i.recording = true;
            }),
            (
                IconState::Muted,
                "Paused. Choose Resume dictation in this menu.".into()
            )
        );
    }

    #[test]
    fn sixteen_thousand_samples_are_one_second() {
        assert_eq!(samples_duration(SAMPLE_RATE), Duration::from_secs(1));
        assert_eq!(samples_duration(0), Duration::ZERO);
    }
}
