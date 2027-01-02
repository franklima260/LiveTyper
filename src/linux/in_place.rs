//! Fixes a word of the last Dictation in the app where it was typed.
//!
//! The text cursor is still behind the dictated text if the user did nothing since. So LiveTyper
//! selects that many characters backwards, and has the app copy them. Only if the copy is exactly
//! the dictated text does it type the corrected text over it. Else the app keeps its text, and the
//! caller gives the corrected text to the clipboard.
//!
//! Ctrl+Insert copies everywhere that Ctrl+C does, except in a terminal, where Ctrl+C would stop
//! the running command.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::clipboard;

const CTRL: u16 = 29;
const SHIFT: u16 = 42;
const LEFT: u16 = 105;
const RIGHT: u16 = 106;
const COPY: u16 = 110;
const STEP: Duration = Duration::from_millis(5);

/// Replaces `old`, which must be ASCII and end at the text cursor, using `type_text` to type. This
/// blocks, so it runs on a thread of its own. An error means that the app still has its text.
pub fn replace(
    old: &str,
    new: &str,
    type_text: impl FnOnce(&str) -> std::io::Result<()>,
) -> Result<(), String> {
    let saved = clipboard::save();
    let result = select(old).and_then(|()| {
        type_text(new).map_err(|e| {
            let _ = press(&[(RIGHT, 1), (RIGHT, 0)]);
            e.to_string()
        })
    });
    if let Err(error) = clipboard::offer(saved) {
        log::warn!("cannot bring the clipboard back: {error}");
    }
    result
}

/// Selects `old` before the text cursor.
fn select(old: &str) -> Result<(), String> {
    let count = old.chars().count();
    // One character first: where Shift+Left does something else, such as in a terminal inside
    // another app, only one key goes wrong.
    for (steps, wanted) in [(1, &old[old.len() - 1..]), (count - 1, old)] {
        let mut keys = vec![(SHIFT, 1)];
        keys.extend([(LEFT, 1), (LEFT, 0)].repeat(steps));
        keys.extend([(SHIFT, 0), (CTRL, 1), (COPY, 1), (COPY, 0), (CTRL, 0)]);
        let copied = copy_with(&keys, count)?;
        if copied.as_deref().map(plain).as_deref() != Some(wanted) {
            if copied.is_some() {
                press(&[(RIGHT, 1), (RIGHT, 0)])?;
            }
            return Err("the dictated text is not before the text cursor".into());
        }
    }
    Ok(())
}

/// What the app puts on the clipboard for these keys, if anything.
fn copy_with(keys: &[(u16, u8)], count: usize) -> Result<Option<String>, String> {
    clipboard::offer_marker()?;
    if !wait(Duration::from_secs(1), clipboard::has_marker) {
        return Err("cannot use the clipboard".into());
    }
    press(keys)?;
    let limit = Duration::from_millis(700 + 2 * count as u64);
    let answered = wait(limit, clipboard::has_new_contents);
    Ok(answered.then(clipboard::read_text).flatten())
}

/// Web pages show some spaces as no-break spaces.
fn plain(text: &str) -> String {
    text.replace('\u{a0}', " ")
}

fn wait(limit: Duration, done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() >= limit {
            return false;
        }
        thread::sleep(STEP);
    }
    true
}

fn press(keys: &[(u16, u8)]) -> Result<(), String> {
    let status = Command::new("ydotool")
        .args(["key", "--key-delay=1"])
        .args(keys.iter().map(|(key, down)| format!("{key}:{down}")))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ydotool: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("ydotool: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::{glib, prelude::*};

    fn type_text(text: &str) -> std::io::Result<()> {
        // The wait lets the window see the keyboard that wtype makes.
        let status = Command::new("wtype").args(["-s", "150", text]).status()?;
        assert!(status.success());
        thread::sleep(Duration::from_millis(200));
        Ok(())
    }

    #[test]
    #[ignore = "requires a wlroots compositor; run tests/linux/fix_word.sh"]
    fn only_the_dictated_text_changes() {
        gtk4::init().unwrap();
        let view = gtk4::TextView::new();
        let window = gtk4::Window::builder().child(&view).build();
        window.present();
        let keys = thread::spawn(|| {
            thread::sleep(Duration::from_millis(500));
            let picture = vec![("image/png".to_owned(), vec![1, 2, 3])];
            clipboard::offer(picture.clone()).unwrap();
            type_text("Before. Send the bait copies.").unwrap();
            let old = " Send the bait copies.";
            replace(old, " Send the Bates copies.", type_text).unwrap();
            assert_eq!(clipboard::save(), picture);
            // The user typed on: nothing changes, and the text cursor stays at the end.
            type_text(" More.").unwrap();
            assert!(replace(" Send the Bates copies.", "wrong", type_text).is_err());
            type_text("!").unwrap();
            // The last character fits, the rest does not.
            assert!(replace("no More.!", "wrong", type_text).is_err());
            type_text("?").unwrap();
            assert_eq!(clipboard::save(), picture);
        });
        while !keys.is_finished() {
            glib::MainContext::default().iteration(false);
            thread::sleep(Duration::from_millis(1));
        }
        keys.join().unwrap();
        let text = view.buffer();
        let text = text.text(&text.start_iter(), &text.end_iter(), false);
        assert_eq!(text, "Before. Send the Bates copies. More.!?");
    }
}
