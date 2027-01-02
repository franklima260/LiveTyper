//! A Scratch Pad with a non-activating overlay on layer-shell desktops.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::{gio, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::draft::DraftView;
use crate::hotkey::KeyEvent;
use crate::meter::{PeakMeter, SEGMENTS};
use crate::pad_style::*;

const SHELL: &str = "org.gnome.Shell";
const PAD_PATH: &str = "/io/github/franklima260/LiveTyper/ScratchPad";
const PAD_INTERFACE: &str = "io.github.franklima260.LiveTyper.ScratchPad";

/// From the edge of the screen, in pixels.
const SMALL_MARGIN: i32 = 4;

pub enum Status<'a> {
    Listening,
    Loading,
    Finishing,
    /// "Fix a word" opens when the text is ready.
    FixNext,
    Message(&'a str),
}

pub struct ScratchPad {
    window: gtk4::ApplicationWindow,
    /// The width and bottom margin of the pad in its normal size.
    size: (i32, i32),
    status: gtk4::Label,
    draft: gtk4::Label,
    hint: gtk4::Label,
    show_hints: bool,
    /// What the keys do during the recording.
    recording_hint: String,
    meter: gtk4::DrawingArea,
    peak: Rc<RefCell<PeakMeter>>,
    shell: Option<ShellPad>,
}

struct ShellPad {
    bus: gio::DBusConnection,
    width: u32,
    /// `scratch_pad_x` and `scratch_pad_y`: the center of the bottom edge, in layout pixels.
    position: Option<(i32, i32)>,
    /// The LiveTyper GNOME Shell extension answers: messages can use its overlay.
    extension: Rc<Cell<bool>>,
    visible: Cell<bool>,
    cancel_enabled: Cell<bool>,
    _cancel: gio::SignalSubscription,
    last_update: RefCell<Option<glib::Variant>>,
}

impl ScratchPad {
    pub fn new(
        application: &gtk4::Application,
        width: u32,
        position: Option<(i32, i32)>,
        show_hints: bool,
        recording_hint: String,
        layer_shell: bool,
        on_key: impl Fn(KeyEvent) + 'static,
    ) -> Self {
        let window = gtk4::ApplicationWindow::builder()
            .application(application)
            .default_width(width.clamp(280, 1920) as i32)
            .title("LiveTyper")
            .decorated(!layer_shell)
            .resizable(false)
            .focusable(false)
            .build();
        if layer_shell {
            window.init_layer_shell();
            window.set_layer(Layer::Overlay);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_namespace(Some("livetyper-scratch-pad"));
            window.set_anchor(Edge::Bottom, true);
            window.set_margin(Edge::Bottom, BOTTOM_MARGIN as i32);
            if let Some(point) = position {
                place_at(&window, point, width.clamp(280, 1920) as i32);
            }
            window.connect_realize(|window| {
                if let Some(surface) = window.surface() {
                    surface.set_input_region(Some(&gtk4::cairo::Region::create()));
                }
            });
        }

        let panel = gtk4::Box::new(gtk4::Orientation::Horizontal, METER_GAP as i32);
        panel.add_css_class("livetyper-panel");
        window.add_css_class("livetyper-window");
        style(&window);

        let text = gtk4::Box::new(gtk4::Orientation::Vertical, TEXT_GAP as i32);
        text.set_hexpand(true);
        let status = gtk4::Label::new(None);
        status.add_css_class("livetyper-status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_wrap_mode(pango::WrapMode::WordChar);
        text.append(&status);
        let draft = gtk4::Label::new(None);
        draft.add_css_class("livetyper-draft");
        draft.set_xalign(0.0);
        draft.set_wrap(true);
        draft.set_selectable(!layer_shell);
        draft.set_wrap_mode(pango::WrapMode::WordChar);
        draft.set_max_width_chars(64);
        draft.set_visible(false);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::External)
            .propagate_natural_height(true)
            .max_content_height(DRAFT_HEIGHT as i32)
            .child(&draft)
            .build();
        let scroll_position = scroll.vadjustment();
        scroll_position.connect_changed(|position| {
            position.set_value(position.upper() - position.page_size());
        });
        text.append(&scroll);
        let hint = gtk4::Label::new(None);
        hint.add_css_class("livetyper-hint");
        hint.set_xalign(0.0);
        hint.set_wrap(true);
        hint.set_visible(false);
        text.append(&hint);
        panel.append(&text);

        let peak = Rc::new(RefCell::new(PeakMeter::for_microphone()));
        let draw_peak = peak.clone();
        let meter = gtk4::DrawingArea::builder()
            .content_width(METER_WIDTH as i32)
            .content_height(METER_HEIGHT as i32)
            .valign(gtk4::Align::Start)
            .build();
        meter.set_draw_func(move |_, context, width, height| {
            let height = f64::from(height);
            let width = f64::from(width);
            let gap = f64::from(SEGMENT_GAP);
            let segment_height = (height + gap) / SEGMENTS as f64 - gap;
            for (index, segment) in draw_peak.borrow().segments().enumerate() {
                let y = height - (index as f64 + 1.0) * (segment_height + gap) + gap;
                let [red, green, blue] = segment.color;
                context.set_source_rgba(
                    red.into(),
                    green.into(),
                    blue.into(),
                    if segment.lit {
                        1.0
                    } else {
                        f64::from(UNLIT_OPACITY)
                    },
                );
                context.rectangle(0.0, y, width, segment_height);
                let _ = context.fill();
                if segment.held {
                    context.set_source_rgb(0.95, 0.95, 0.95);
                    context.rectangle(0.0, y, width, 1.0);
                    let _ = context.fill();
                }
            }
        });
        panel.append(&meter);
        window.set_child(Some(&panel));

        Self {
            size: (window.default_width(), window.margin(Edge::Bottom)),
            window,
            status,
            draft,
            hint,
            show_hints,
            recording_hint,
            meter,
            peak,
            shell: if layer_shell {
                None
            } else {
                application.dbus_connection().map(|bus| ShellPad {
                    width: width.clamp(280, 1920),
                    position,
                    extension: detect_extension(&bus),
                    visible: Cell::new(false),
                    cancel_enabled: Cell::new(false),
                    _cancel: bus.subscribe_to_signal(
                        Some(SHELL),
                        Some(PAD_INTERFACE),
                        Some("Cancel"),
                        Some(PAD_PATH),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |_| on_key(KeyEvent::Escape),
                    ),
                    last_update: RefCell::new(None),
                    bus,
                })
            },
        }
    }

    /// `on_close` returns true to let the close end LiveTyper. Otherwise the window only hides.
    pub fn connect_close(&self, on_close: impl Fn() -> bool + 'static) {
        self.window.connect_close_request(move |window| {
            if on_close() {
                glib::Propagation::Proceed
            } else {
                window.set_visible(false);
                glib::Propagation::Stop
            }
        });
    }

    pub fn show_overlay(&self, status: Status<'_>) {
        if let Some(shell) = &self.shell {
            self.window.set_visible(false);
            self.reset(status);
            shell.visible.set(true);
        } else {
            self.show(status);
        }
    }

    /// Shows a message. With the GNOME Shell extension it uses the overlay, which takes no focus
    /// and cannot be closed by mistake, as on KDE and Windows.
    pub fn show(&self, status: Status<'_>) {
        if self
            .shell
            .as_ref()
            .is_some_and(|shell| shell.extension.get())
        {
            self.show_overlay(status);
        } else {
            self.show_window(status);
        }
    }

    /// Shows the pad as a normal window, for text that the user must be able to select.
    pub fn show_window(&self, status: Status<'_>) {
        if let Some(shell) = &self.shell {
            shell.visible.set(false);
        }
        self.reset(status);
        self.window.set_visible(true);
    }

    /// Shows one short line in a small pad at the edge of the screen, so that it covers little of
    /// the app that just got the text.
    pub fn show_small(&self, text: &str) {
        self.show(Status::Message(text));
        self.set_small(true);
    }

    fn set_small(&self, small: bool) {
        if self.shell.is_some() {
            return;
        }
        let (width, margin) = self.size;
        if small {
            self.window.add_css_class("livetyper-small");
        } else {
            self.window.remove_css_class("livetyper-small");
        }
        self.status.set_wrap(!small);
        self.window
            .set_default_size(if small { -1 } else { width }, -1);
        self.window.set_margin(
            Edge::Bottom,
            if small {
                margin.min(SMALL_MARGIN)
            } else {
                margin
            },
        );
    }

    fn reset(&self, status: Status<'_>) {
        self.set_small(false);
        *self.peak.borrow_mut() = PeakMeter::for_microphone();
        self.meter.queue_draw();
        self.draft.set_visible(false);
        self.status(status);
    }

    pub fn hide(&self) {
        if let Some(shell) = &self.shell {
            shell.visible.set(false);
        }
        self.window.set_visible(false);
    }

    pub fn status(&self, status: Status<'_>) {
        let text = match status {
            Status::Listening => "● Listening",
            Status::Loading => "● Recording · loading models…",
            Status::Finishing => "● Finishing…",
            Status::FixNext => "● Fix a word opens next…",
            Status::Message(message) => message,
        };
        self.status.set_text(text);
        let hint = match status {
            Status::Listening | Status::Loading => &self.recording_hint,
            Status::Finishing | Status::FixNext => FINISHING_HINT,
            Status::Message(_) => "",
        };
        let hint = if self.show_hints { hint } else { "" };
        self.hint.set_text(hint);
        self.hint.set_visible(!hint.is_empty());
        self.meter
            .set_visible(matches!(status, Status::Listening | Status::Loading));
    }

    pub fn draft(&self, view: &DraftView) {
        let checked = glib::markup_escape_text(&view.checked);
        let unchecked = glib::markup_escape_text(&view.unchecked);
        let space = if checked.is_empty() || unchecked.is_empty() {
            ""
        } else {
            " "
        };
        self.draft.set_markup(&format!(
            "{checked}{space}<span foreground=\"#{UNCHECKED_TEXT:06x}\">{unchecked}</span>"
        ));
        self.draft
            .set_visible(!checked.is_empty() || !unchecked.is_empty());
    }

    pub fn update_meter(&self, level: f32) {
        let visible = self.meter.is_visible()
            || self
                .shell
                .as_ref()
                .is_some_and(|shell| shell.visible.get() && self.meter.get_visible());
        if visible && self.peak.borrow_mut().update(level) {
            self.meter.queue_draw();
        }
    }

    pub fn clear_meter(&self) {
        if self.peak.borrow_mut().clear() {
            self.meter.queue_draw();
        }
    }

    pub fn shell_bus(&self) -> Option<gio::DBusConnection> {
        self.shell.as_ref().map(|shell| shell.bus.clone())
    }

    pub fn set_escape(&self, enabled: bool) {
        if let Some(shell) = &self.shell {
            shell.cancel_enabled.set(enabled);
        }
    }

    pub fn flush_overlay(&self) {
        let Some(shell) = &self.shell else { return };
        let visible = shell.visible.get();
        let frame = if visible {
            let draft = if self.draft.get_visible() {
                self.draft.label()
            } else {
                glib::GString::default()
            };
            let segments: Vec<_> = self
                .peak
                .borrow()
                .segments()
                .map(|segment| {
                    let [red, green, blue] = segment.color.map(f64::from);
                    (segment.lit, segment.held, red, green, blue)
                })
                .collect();
            (
                true,
                self.status.text().as_str(),
                draft.as_str(),
                self.meter.get_visible(),
                shell.width,
                segments,
                shell.cancel_enabled.get(),
                shell.position.is_some(),
                shell.position.map_or(0, |(x, _)| x),
                shell.position.map_or(0, |(_, y)| y),
                self.hint.text().as_str(),
            )
                .to_variant()
        } else {
            (
                false,
                "",
                "",
                false,
                shell.width,
                Vec::<(bool, bool, f64, f64, f64)>::new(),
                shell.cancel_enabled.get(),
                shell.position.is_some(),
                shell.position.map_or(0, |(x, _)| x),
                shell.position.map_or(0, |(_, y)| y),
                "",
            )
                .to_variant()
        };
        if shell.last_update.borrow().as_ref() != Some(&frame) {
            if let Err(error) = shell.bus.emit_signal(
                Some(SHELL),
                PAD_PATH,
                PAD_INTERFACE,
                "Changed",
                Some(&frame),
            ) {
                log::warn!("GNOME Scratch Pad: {error}");
            }
            shell.last_update.replace(Some(frame));
        }
    }
}

/// The look of the Scratch Pad, which "Fix a word" shares.
pub fn style(window: &impl IsA<gtk4::Widget>) {
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(&format!(
            ".livetyper-window {{ background: transparent; }}
             .livetyper-panel {{ background: #{BACKGROUND:06x}; border: {BORDER}px solid #{OUTLINE:06x};
                                 border-radius: {CORNER_RADIUS}px; padding: {VERTICAL_PADDING}px {HORIZONTAL_PADDING}px; }}
             .livetyper-small .livetyper-panel {{ border-radius: 9px; padding: 2px 10px; }}
             .livetyper-status {{ color: #{STATUS_TEXT:06x}; font-size: {STATUS_SIZE}px; }}
             .livetyper-draft {{ color: #{CHECKED_TEXT:06x}; font-size: {DRAFT_SIZE}px; }}
             .livetyper-hint {{ color: #{UNCHECKED_TEXT:06x}; font-size: {STATUS_SIZE}px; }}
             .livetyper-panel scrollbar slider {{ min-width: 4px; min-height: 4px; margin: 0; }}"
        ));
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::WidgetExt::display(window),
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Places the layer-shell Scratch Pad so that the center of its bottom edge is at point, on the
/// monitor that contains it, as `scratch_pad_x` and `scratch_pad_y` do on Windows.
fn place_at(window: &gtk4::ApplicationWindow, point: (i32, i32), width: i32) {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let monitors = display.monitors();
    let all: Vec<gtk4::gdk::Monitor> = (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gtk4::gdk::Monitor>())
        .collect();
    let rects: Vec<(i32, i32, i32, i32)> = all
        .iter()
        .map(|m| {
            let g = m.geometry();
            (g.x(), g.y(), g.width(), g.height())
        })
        .collect();
    let Some((index, (left, bottom))) = margins_for(&rects, point, width) else {
        return;
    };
    window.set_monitor(Some(&all[index]));
    window.set_anchor(Edge::Left, true);
    window.set_margin(Edge::Left, left);
    window.set_margin(Edge::Bottom, bottom);
}

/// The monitor that contains point (or the first one), and the left and bottom margins that put
/// the bottom center of a width-wide pad at point on it, kept on the monitor.
fn margins_for(
    monitors: &[(i32, i32, i32, i32)],
    point: (i32, i32),
    width: i32,
) -> Option<(usize, (i32, i32))> {
    let (x, y) = point;
    let index = monitors
        .iter()
        .position(|&(mx, my, mw, mh)| x >= mx && x < mx + mw && y >= my && y < my + mh)
        .or((!monitors.is_empty()).then_some(0))?;
    let (mx, my, mw, mh) = monitors[index];
    let left = (x - mx - width / 2).clamp(0, (mw - width).max(0));
    let bottom = (my + mh - y).clamp(0, mh);
    Some((index, (left, bottom)))
}

/// Asks the GNOME Shell extension a harmless question. Any answer means that it runs, also
/// "access denied": it answers only the LiveTyper that has sent it a frame, which this one has not
/// yet. No such object or method means that it is not installed or not enabled.
fn detect_extension(bus: &gio::DBusConnection) -> Rc<Cell<bool>> {
    let present = Rc::new(Cell::new(false));
    let store = present.clone();
    let bus = bus.clone();
    glib::spawn_future_local(async move {
        let reply = bus
            .call_future(
                Some(SHELL),
                PAD_PATH,
                PAD_INTERFACE,
                "GetTalkControl",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1000,
            )
            .await;
        let answered = match &reply {
            Ok(_) => true,
            Err(error) => error.to_string().contains("AccessDenied"),
        };
        if !answered {
            log::info!("GNOME Shell extension not found: messages use a window");
        }
        store.set(answered);
    });
    present
}

pub async fn paste_target(bus: &gio::DBusConnection) -> Option<(u32, bool)> {
    bus.call_future(
        Some(SHELL),
        PAD_PATH,
        PAD_INTERFACE,
        "GetPasteTarget",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        1000,
    )
    .await
    .ok()?
    .get()
}

/// The window class of the focused window (for example "org.gnome.Ptyxis"), or `None` if the
/// extension does not have this method (an older version) or cannot tell.
pub async fn paste_target_class(bus: &gio::DBusConnection) -> Option<String> {
    let (class,) = bus
        .call_future(
            Some(SHELL),
            PAD_PATH,
            PAD_INTERFACE,
            "GetPasteTargetClass",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
        .await
        .ok()?
        .get::<(String,)>()?;
    (!class.is_empty()).then_some(class)
}

pub async fn talk_control_held(bus: &gio::DBusConnection) -> Option<bool> {
    let (held,) = bus
        .call_future(
            Some(SHELL),
            PAD_PATH,
            PAD_INTERFACE,
            "GetTalkControl",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
        .await
        .ok()?
        .get::<(bool,)>()?;
    Some(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn the_pad_goes_to_the_monitor_with_the_point_and_stays_on_it() {
        let monitors = [(0, 0, 1920, 1080), (1920, 0, 2560, 1440)];
        // Bottom center at (960, 1000) on the first monitor: 640 wide, 80 above its bottom.
        assert_eq!(
            margins_for(&monitors, (960, 1000), 640),
            Some((0, (640, 80)))
        );
        // On the second monitor, relative to it.
        assert_eq!(
            margins_for(&monitors, (1920 + 1280, 1400), 640),
            Some((1, (960, 40)))
        );
        // A point outside every monitor uses the first one, kept on screen.
        assert_eq!(margins_for(&monitors, (-500, 5000), 640), Some((0, (0, 0))));
        assert_eq!(margins_for(&[], (0, 0), 640), None);
    }

    #[test]
    #[ignore = "requires GTK on Plasma and a prepared recorded-speech fixture in LIVETYPER_TEST_AUDIO"]
    fn scratch_pad_responds_to_recorded_speech_and_pauses() {
        use crate::audio::{AudioBuffer, Capture, KeepOpen, SAMPLE_RATE};

        assert!(std::env::var_os("LIVETYPER_TEST_AUDIO").is_some());
        gtk4::init().unwrap();
        assert!(gtk4_layer_shell::is_supported());
        let app = gtk4::Application::builder()
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let pad = ScratchPad::new(
            &app,
            480,
            None,
            true,
            RECORDING_HINT.to_owned(),
            true,
            |_| {},
        );
        pad.show_overlay(Status::Listening);
        let buffer = Arc::new(AudioBuffer::default());
        let capture = Capture::new(String::new(), KeepOpen::Always, |error| panic!("{error}"));
        capture.start(buffer.clone());
        let context = glib::MainContext::default();
        let started = Instant::now();
        let mut states = Vec::new();
        while buffer.len() < 14 * SAMPLE_RATE {
            assert!(
                started.elapsed() < Duration::from_secs(18),
                "fixture stalled"
            );
            while context.pending() {
                context.iteration(false);
            }
            if let Some(level) = buffer.take_level() {
                pad.update_meter(level);
                let peak = pad.peak.borrow();
                states.push((
                    buffer.len() * 1000 / SAMPLE_RATE,
                    peak.segments().filter(|segment| segment.lit).count(),
                    peak.segments().any(|segment| segment.held),
                ));
            }
            std::thread::sleep(Duration::from_millis(33));
        }
        capture.stop();
        pad.clear_meter();
        assert!(
            pad.peak
                .borrow()
                .segments()
                .all(|segment| !segment.lit && !segment.held)
        );
        pad.hide();
        // The test fixture contains five seconds of real speech, 1.5 seconds
        // of digital silence, five seconds of softer speech, then digital zero.
        for (label, start, end, baseline) in [
            ("first speech", 1000, 6000, 3),
            ("soft speech", 7500, 12500, 0),
        ] {
            let frames: Vec<_> = states
                .iter()
                .filter(|(at, _, _)| (start..end).contains(at))
                .collect();
            let visible = frames.iter().filter(|frame| frame.1 > baseline).count();
            let peak = frames.iter().map(|frame| frame.1).max().unwrap();
            let first = frames
                .iter()
                .find(|frame| frame.1 > baseline)
                .map(|frame| frame.0 - start);
            println!(
                "{label}: {visible}/{} updates above {baseline} bars, peak {peak}, first rise {first:?} ms",
                frames.len()
            );
            assert!(visible >= 10, "{label} must visibly drive the bar");
            assert!(
                first.is_some_and(|ms| ms <= 1000),
                "{label} must light within the first second"
            );
        }
        let background: Vec<_> = states
            .iter()
            .filter(|(at, _, _)| (400..1000).contains(at))
            .collect();
        assert!(background.len() >= 12 && background.iter().all(|frame| frame.1 == 3));
        println!(
            "quiet background: {} updates at three bars",
            background.len()
        );
        for (label, start, end) in [
            ("between takes", 6900, 7500),
            ("final silence", 13400, 14000),
        ] {
            let frames: Vec<_> = states
                .iter()
                .filter(|(at, _, _)| (start..end).contains(at))
                .collect();
            assert!(frames.len() >= 12);
            assert!(
                frames.iter().all(|frame| frame.1 == 0 && !frame.2),
                "{label} must clear bar and marker"
            );
            println!("{label}: all {} updates clear", frames.len());
        }
    }

    #[test]
    #[ignore = "requires a wlroots compositor; run tests/linux/fix_word.sh"]
    fn a_hint_after_the_paste_is_small() {
        gtk4::init().unwrap();
        let app = gtk4::Application::builder()
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let pad = ScratchPad::new(
            &app,
            640,
            None,
            true,
            RECORDING_HINT.to_owned(),
            true,
            |_| {},
        );
        let size = |name: &str| {
            let until = Instant::now() + Duration::from_millis(400);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
            if let Some(dir) = std::env::var_os("LIVETYPER_TEST_SHOTS") {
                let path = std::path::Path::new(&dir).join(name);
                let grim = std::process::Command::new("grim").arg(path).status();
                assert!(grim.unwrap().success());
            }
            (pad.window.width(), pad.window.height())
        };
        pad.show_overlay(Status::Listening);
        let normal = size("pad.png");
        pad.hide();
        pad.show_small("Wrong word? Ctrl+Meta+Space");
        let small = size("hint.png");
        println!("normal {normal:?}, small {small:?}");
        assert!(small.0 < 300 && small.1 < 40, "{small:?}");
        pad.hide();
        pad.show_overlay(Status::Listening);
        assert_eq!(size("pad-again.png"), normal);
    }
}
