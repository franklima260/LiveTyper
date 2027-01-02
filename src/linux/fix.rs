//! "Fix a word": a panel where the user corrects a word of a Dictation, before the paste or after
//! it. It looks like the Scratch Pad, but takes the keyboard. Every key is also a button.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gtk4::{gdk, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::pad_style::*;

const ACCENT: &str = "#7fb4ff";
const WRONG: &str = "#ff8f8f";

/// What the user did in the panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fixed {
    pub text: String,
    /// For the Word List.
    pub add: Option<String>,
    /// Heard and wanted: change it every time from now on.
    pub every_time: Vec<(String, String)>,
}

/// The text, and the word or words that the user chose in it.
#[derive(Debug, Clone, Default)]
struct Choice {
    text: String,
    chosen: Range<usize>,
}

impl Choice {
    fn new(text: &str) -> Self {
        let chosen = words(text).pop().unwrap_or(0..0);
        Self {
            text: text.to_owned(),
            chosen,
        }
    }

    fn word(&self) -> &str {
        &self.text[self.chosen.clone()]
    }

    /// Chooses the next word (`step` 1) or the one before (-1), and goes around at the ends.
    fn go(&mut self, step: isize) {
        let words = words(&self.text);
        if words.is_empty() {
            return;
        }
        let first = words.iter().position(|w| w.end > self.chosen.start);
        let last = words.iter().rposition(|w| w.start < self.chosen.end);
        let (first, last) = (first.unwrap_or(0) as isize, last.unwrap_or(0) as isize);
        let to = if step > 0 { last + step } else { first + step };
        self.chosen = words[to.rem_euclid(words.len() as isize) as usize].clone();
    }

    /// Also takes the word after (`step` 1) or before (-1): "plan notator" is one wrong word.
    fn grow(&mut self, step: isize) {
        let words = words(&self.text);
        if step > 0 {
            if let Some(next) = words.iter().find(|w| w.start >= self.chosen.end) {
                self.chosen.end = next.end;
            }
        } else if let Some(before) = words.iter().rev().find(|w| w.end <= self.chosen.start) {
            self.chosen.start = before.start;
        }
    }

    /// Chooses the word at this byte.
    fn at(&mut self, byte: usize) {
        if let Some(word) = words(&self.text).into_iter().find(|w| w.end >= byte) {
            self.chosen = word;
        }
    }

    fn with(&self, new: &str) -> Self {
        let Range { start, end } = self.chosen;
        Self {
            text: format!("{}{new}{}", &self.text[..start], &self.text[end..]),
            chosen: start..start + new.len(),
        }
    }
}

/// The words of a text without the punctuation around them, in bytes.
fn words(text: &str) -> Vec<Range<usize>> {
    let edge = |c: char| c.is_ascii_punctuation() && !matches!(c, '#' | '+' | '$' | '@' | '%');
    let mut words = Vec::new();
    for part in text.split_whitespace() {
        let word = part.trim_matches(edge);
        let word = if word.is_empty() { part } else { word };
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        words.push(start..start + word.len());
    }
    words
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Do {
    Go(isize),
    Grow(isize),
    Edit,
    /// Done: paste, or change the text in the app.
    Finish,
    FinishAndAdd,
    /// Keep this fix, and choose another word.
    Keep,
    EveryTime,
    Close,
}

struct Inner {
    window: gtk4::Window,
    state: gtk4::Label,
    text: gtk4::Label,
    entry: gtk4::Entry,
    every_time: gtk4::CheckButton,
    hints: gtk4::Box,
    /// The text was already pasted.
    pasted: Cell<bool>,
    editing: Cell<bool>,
    choice: RefCell<Choice>,
    /// What earlier fixes in this panel collected.
    fixed: RefCell<Fixed>,
    on_done: Box<dyn Fn(Option<Fixed>)>,
}

#[derive(Clone)]
pub struct FixPanel(Rc<Inner>);

impl FixPanel {
    /// `on_done` gets what the user fixed, or `None` if they left with Escape.
    pub fn new(width: i32, on_done: impl Fn(Option<Fixed>) + 'static) -> Self {
        let window = gtk4::Window::builder()
            .title("LiveTyper: fix a word")
            .default_width(width)
            .resizable(false)
            .build();
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("livetyper-fix"));
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, BOTTOM_MARGIN as i32);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.add_css_class("livetyper-window");
        window.add_css_class("livetyper-fix");
        style(&window);

        let label = |class: &str| {
            let label = gtk4::Label::new(None);
            label.add_css_class(class);
            label.set_xalign(0.0);
            label
        };
        let title = label("livetyper-status");
        title.set_text("● Fix a word");
        title.set_hexpand(true);
        let state = label("livetyper-status");
        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, METER_GAP as i32);
        top.append(&title);
        top.append(&state);

        let text = label("livetyper-draft");
        text.set_wrap(true);
        text.set_wrap_mode(pango::WrapMode::WordChar);
        text.set_max_width_chars(64);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(DRAFT_HEIGHT as i32)
            .child(&text)
            .focusable(false)
            .build();
        let entry = gtk4::Entry::new();
        let every_time = gtk4::CheckButton::new();
        every_time.set_focusable(false);
        let hints = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        hints.add_css_class("hints");

        let body = gtk4::Box::new(gtk4::Orientation::Vertical, TEXT_GAP as i32 + 3);
        body.add_css_class("livetyper-panel");
        body.set_size_request(width, -1);
        body.append(&top);
        body.append(&scroll);
        body.append(&entry);
        body.append(&every_time);
        body.append(&hints);
        window.set_child(Some(&body));

        let panel = Self(Rc::new(Inner {
            window,
            state,
            text,
            entry,
            every_time,
            hints,
            pasted: Cell::new(false),
            editing: Cell::new(false),
            choice: RefCell::default(),
            fixed: RefCell::default(),
            on_done: Box::new(on_done),
        }));
        panel.connect();
        panel
    }

    fn connect(&self) {
        let p = &self.0;
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(p);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(inner) => Self(inner).key(key, state),
            None => glib::Propagation::Proceed,
        });
        p.window.add_controller(keys);

        let weak = Rc::downgrade(p);
        p.entry.connect_changed(move |_| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).draw();
            }
        });

        let click = gtk4::GestureClick::new();
        let weak = Rc::downgrade(p);
        click.connect_pressed(move |_, _, x, y| {
            let Some(inner) = weak.upgrade() else { return };
            if inner.editing.get() {
                return;
            }
            let (left, top) = inner.text.layout_offsets();
            let (_, byte, _) = inner.text.layout().xy_to_index(
                (x as i32 - left) * pango::SCALE,
                (y as i32 - top) * pango::SCALE,
            );
            inner.choice.borrow_mut().at(byte as usize);
            Self(inner).draw();
        });
        p.text.add_controller(click);
    }

    pub fn open(&self, text: &str, pasted: bool) {
        let p = &self.0;
        p.choice.replace(Choice::new(text));
        p.fixed.take();
        p.pasted.set(pasted);
        self.choose();
        p.window.present();
    }

    pub fn is_open(&self) -> bool {
        self.0.window.is_visible()
    }

    /// Shows the text with a word to choose.
    fn choose(&self) {
        let p = &self.0;
        p.editing.set(false);
        p.entry.set_visible(false);
        p.every_time.set_visible(false);
        gtk4::prelude::GtkWindowExt::set_focus(&p.window, None::<&gtk4::Widget>);
        self.draw();
        self.hints(&[
            ("←", "", Do::Go(-1)),
            ("→", "choose word", Do::Go(1)),
            ("Shift+←", "", Do::Grow(-1)),
            ("Shift+→", "more words", Do::Grow(1)),
            ("Type", "replace it", Do::Edit),
            (
                "Enter",
                match (p.pasted.get(), p.fixed.borrow().text.is_empty()) {
                    (false, true) => "paste as is",
                    (false, false) => "paste",
                    (true, true) => "close",
                    (true, false) => "fix it in the app",
                },
                Do::Finish,
            ),
            (
                "Esc",
                match (p.pasted.get(), p.fixed.borrow().text.is_empty()) {
                    (false, _) => "discard",
                    (true, true) => "close",
                    (true, false) => "drop the fix",
                },
                Do::Close,
            ),
        ]);
    }

    /// Opens the box to type the right word in, with `start` in it.
    fn edit(&self, start: &str) {
        let p = &self.0;
        p.editing.set(true);
        p.every_time.set_active(false);
        p.entry.set_text(start);
        p.entry.set_visible(true);
        p.every_time.set_visible(true);
        p.entry.grab_focus();
        p.entry.set_position(-1);
        self.draw();
        let pasted = p.pasted.get();
        self.hints(&[
            (
                "Enter",
                if pasted { "fix" } else { "fix and paste" },
                Do::Finish,
            ),
            (
                "Ctrl+Enter",
                if pasted {
                    "fix, and add to my words"
                } else {
                    "fix, add to my words, paste"
                },
                Do::FinishAndAdd,
            ),
            ("Tab", "fix, then another word", Do::Keep),
            ("Esc", "back", Do::Close),
        ]);
    }

    fn draw(&self) {
        let p = &self.0;
        let choice = p.choice.borrow();
        let typed = p.entry.text();
        let typed = typed.trim();
        let escape = |s: &str| glib::markup_escape_text(s).to_string();
        if p.editing.get() {
            let shown = choice.with(typed);
            p.text.set_markup(&format!(
                "{}<span foreground=\"{ACCENT}\" weight=\"bold\">{}</span>{}",
                escape(&shown.text[..shown.chosen.start]),
                escape(shown.word()),
                escape(&shown.text[shown.chosen.end..])
            ));
            p.state.set_markup(&format!(
                "<span foreground=\"{WRONG}\" strikethrough=\"true\">{}</span>",
                escape(choice.word())
            ));
            p.every_time.set_label(Some(&format!(
                "Every time: change “{}” to “{typed}”, also where it was right (Ctrl+E)",
                choice.word()
            )));
        } else {
            p.text.set_markup(&format!(
                "{}<span background=\"#2f5aa0\">{}</span>{}",
                escape(&choice.text[..choice.chosen.start]),
                escape(choice.word()),
                escape(&choice.text[choice.chosen.end..])
            ));
            p.state.set_text(if p.pasted.get() {
                "already pasted"
            } else {
                "not pasted yet"
            });
        }
    }

    fn hints(&self, hints: &[(&str, &str, Do)]) {
        let p = &self.0;
        while let Some(old) = p.hints.first_child() {
            p.hints.remove(&old);
        }
        for &(key, what, action) in hints {
            let label = gtk4::Label::new(None);
            label.set_markup(&format!(
                "<span foreground=\"#{CHECKED_TEXT:06x}\">{key}</span>{}{what}",
                if what.is_empty() { "" } else { " " }
            ));
            let button = gtk4::Button::builder()
                .child(&label)
                .focusable(false)
                .has_frame(false)
                .build();
            let weak = Rc::downgrade(p);
            button.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    Self(inner).act(action);
                }
            });
            p.hints.append(&button);
        }
    }

    fn key(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let p = &self.0;
        let has = |modifier| state.contains(modifier);
        let ctrl = has(gdk::ModifierType::CONTROL_MASK);
        if let Some(action) = action_for(
            key,
            ctrl,
            has(gdk::ModifierType::SHIFT_MASK),
            p.editing.get(),
        ) {
            self.act(action);
            return glib::Propagation::Stop;
        }
        if p.editing.get() {
            return glib::Propagation::Proceed;
        }
        let other =
            ctrl || state.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        if !other
            && let Some(c) = key
                .to_unicode()
                .filter(|c| !c.is_control() && !c.is_whitespace())
        {
            self.edit(&c.to_string());
        }
        glib::Propagation::Stop
    }

    fn act(&self, action: Do) {
        let p = &self.0;
        match action {
            Do::Go(step) => {
                p.choice.borrow_mut().go(step);
                self.draw();
            }
            Do::Grow(step) => {
                p.choice.borrow_mut().grow(step);
                self.draw();
            }
            Do::Edit => {
                let word = p.choice.borrow().word().to_owned();
                self.edit(&word);
                p.entry.select_region(0, -1);
            }
            Do::EveryTime => p.every_time.set_active(!p.every_time.is_active()),
            Do::Keep => {
                if self.keep(false) {
                    self.choose();
                }
            }
            Do::Finish | Do::FinishAndAdd => {
                if p.editing.get() && !self.keep(action == Do::FinishAndAdd) {
                    return;
                }
                let mut fixed = p.fixed.take();
                fixed.text = p.choice.borrow().text.clone();
                self.close(Some(fixed));
            }
            Do::Close if p.editing.get() => self.choose(),
            Do::Close => self.close(None),
        }
    }

    /// Takes the typed word into the text. `false` if there is none.
    fn keep(&self, add: bool) -> bool {
        let p = &self.0;
        let typed = p.entry.text();
        let typed = typed.trim();
        if typed.is_empty() {
            return false;
        }
        let new = p.choice.borrow().with(typed);
        let old = p.choice.replace(new);
        let mut fixed = p.fixed.borrow_mut();
        fixed.text = p.choice.borrow().text.clone();
        if add {
            fixed.add = Some(typed.to_owned());
        }
        if p.every_time.is_active() && old.word() != typed {
            fixed
                .every_time
                .push((old.word().to_owned(), typed.to_owned()));
        }
        true
    }

    fn close(&self, fixed: Option<Fixed>) {
        self.0.window.set_visible(false);
        (self.0.on_done)(fixed);
    }
}

fn action_for(key: gdk::Key, ctrl: bool, shift: bool, editing: bool) -> Option<Do> {
    use gdk::Key;
    Some(match key {
        Key::Escape => Do::Close,
        Key::Return | Key::KP_Enter if ctrl && editing => Do::FinishAndAdd,
        Key::Return | Key::KP_Enter => Do::Finish,
        Key::Tab | Key::ISO_Left_Tab if editing => Do::Keep,
        Key::e | Key::E if ctrl && editing => Do::EveryTime,
        _ if editing => return None,
        Key::Left | Key::KP_Left if shift => Do::Grow(-1),
        Key::Right | Key::KP_Right if shift => Do::Grow(1),
        Key::Left | Key::KP_Left => Do::Go(-1),
        Key::Right | Key::KP_Right => Do::Go(1),
        Key::BackSpace | Key::Delete | Key::F2 => Do::Edit,
        _ => return None,
    })
}

fn style(window: &gtk4::Window) {
    super::pad::style(window);
    let css = gtk4::CssProvider::new();
    css.load_from_data(&format!(
        ".livetyper-fix button {{ box-shadow: none; min-height: 0; min-width: 0; font-weight: normal;
             background: transparent; color: #{UNCHECKED_TEXT:06x}; font-size: {STATUS_SIZE}px;
             padding: 2px 5px; border-radius: 6px; }}
         .livetyper-fix button:hover {{ background: #24242b; }}
         .livetyper-fix .hints {{ margin-left: -5px; }}
         .livetyper-fix entry {{ color: #{CHECKED_TEXT:06x}; background: #101014; caret-color: {ACCENT};
             border: 1px solid {ACCENT}; border-radius: 8px; font-size: 14px; outline: none; box-shadow: none; }}
         .livetyper-fix entry selection {{ color: #{CHECKED_TEXT:06x}; background: #2f4f7d; }}
         .livetyper-fix checkbutton {{ color: #{STATUS_TEXT:06x}; font-size: {STATUS_SIZE}px; }}
         .livetyper-fix check:not(:checked) {{ background: #101014; border-color: #{UNCHECKED_TEXT:06x}; }}"
    ));
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::WidgetExt::display(window),
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_choose_a_word_and_go_around() {
        let mut choice = Choice::new("Send the \"bait\" stamped copies.");
        assert_eq!(choice.word(), "copies");
        choice.go(1);
        assert_eq!(choice.word(), "Send");
        choice.go(-1);
        choice.go(-1);
        choice.go(-1);
        assert_eq!(choice.word(), "bait");
        let fixed = choice.with("Bates");
        assert_eq!(fixed.text, "Send the \"Bates\" stamped copies.");
        assert_eq!(fixed.word(), "Bates");
    }

    #[test]
    fn several_words_can_be_one_wrong_word() {
        let mut choice = Choice::new("Open plan notator now");
        choice.go(-1);
        choice.grow(-1);
        assert_eq!(choice.word(), "plan notator");
        assert_eq!(choice.with("Plannotator").text, "Open Plannotator now");
        choice.grow(1);
        choice.grow(1);
        assert_eq!(choice.word(), "plan notator now");
        choice.go(-1);
        assert_eq!(choice.word(), "Open");
    }

    #[test]
    fn words_keep_their_own_signs() {
        let found = |text: &'static str| -> Vec<&str> {
            words(text).into_iter().map(|w| &text[w]).collect()
        };
        assert_eq!(
            found("(C#, C++) don't K-Win … é!"),
            ["C#", "C++", "don't", "K-Win", "…", "é"]
        );
        assert!(found("").is_empty());
        let mut none = Choice::new("");
        none.go(1);
        none.grow(1);
        assert_eq!(none.word(), "");
    }

    #[test]
    fn a_click_chooses_the_word_under_it() {
        let mut choice = Choice::new("one two three");
        choice.at(5);
        assert_eq!(choice.word(), "two");
    }

    #[test]
    fn keys_match_the_hints() {
        use gdk::Key;
        assert_eq!(
            action_for(Key::Return, true, false, false),
            Some(Do::Finish)
        );
        assert_eq!(
            action_for(Key::Return, true, false, true),
            Some(Do::FinishAndAdd)
        );
        assert_eq!(
            action_for(Key::Left, false, true, false),
            Some(Do::Grow(-1))
        );
        // In the box, arrows move the text cursor.
        assert_eq!(action_for(Key::Left, false, false, true), None);
        assert_eq!(action_for(Key::e, false, false, true), None);
        assert_eq!(action_for(Key::e, true, false, true), Some(Do::EveryTime));
    }

    #[test]
    #[ignore = "requires a wlroots compositor; run tests/linux/fix_word.sh"]
    fn the_panel_answers_to_real_keys() {
        gtk4::init().unwrap();
        let answers = Rc::new(RefCell::new(Vec::new()));
        let store = answers.clone();
        let panel = FixPanel::new(640, move |fixed| store.borrow_mut().push(fixed));
        let keys = |args: &[&str]| {
            // The wait lets the window see the keyboard that wtype makes.
            let mut wtype = std::process::Command::new("wtype");
            let mut wtype = wtype.args(["-s", "150"]).args(args).spawn().unwrap();
            while wtype.try_wait().unwrap().is_none() {
                glib::MainContext::default().iteration(false);
            }
            settle();
        };
        let shot = |name: &str| {
            if let Some(dir) = std::env::var_os("LIVETYPER_TEST_SHOTS") {
                let path = std::path::Path::new(&dir).join(name);
                let ok = std::process::Command::new("grim").arg(path).status();
                assert!(ok.unwrap().success());
            }
        };
        let said = "Please send the bait stamped copies by Friday.";
        let (left, type_bates) = (["-k", "Left"], ["Bates"]);

        panel.open(said, false);
        settle();
        for _ in 0..4 {
            keys(&left);
        }
        shot("choose.png");
        keys(&type_bates);
        shot("type.png");
        keys(&["-M", "ctrl", "-k", "e", "-m", "ctrl"]);
        shot("every-time.png");
        keys(&["-M", "ctrl", "-k", "Return", "-m", "ctrl"]);
        assert!(!panel.is_open());
        let fixed = answers.borrow_mut().pop().unwrap().unwrap();
        assert_eq!(
            fixed.text,
            "Please send the Bates stamped copies by Friday."
        );
        assert_eq!(fixed.add.as_deref(), Some("Bates"));
        assert_eq!(fixed.every_time, [("bait".into(), "Bates".into())]);

        // Two words in one visit, and the box is off again.
        panel.open("open plan notator and clipper", true);
        settle();
        shot("after-paste.png");
        keys(&["Klipper"]);
        keys(&["-k", "Tab"]);
        for _ in 0..2 {
            keys(&left);
        }
        keys(&["-M", "shift", "-k", "Left", "-m", "shift"]);
        shot("more-words.png");
        keys(&["Plannotator"]);
        keys(&["-k", "Return"]);
        let fixed = answers.borrow_mut().pop().unwrap().unwrap();
        assert_eq!(fixed.text, "open Plannotator and Klipper");
        assert_eq!((fixed.add, fixed.every_time), (None, vec![]));

        // Escape goes back from the box first, then leaves.
        panel.open(said, false);
        settle();
        keys(&["x"]);
        keys(&["-k", "Escape"]);
        assert!(panel.is_open());
        keys(&["-k", "Escape"]);
        assert!(!panel.is_open());
        assert_eq!(answers.borrow_mut().pop(), Some(None));
    }

    fn settle() {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}
