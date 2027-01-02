//! The clipboard, for a fix in place: save and restore everything on it, and read what the app
//! copied. From Spellcheck, which has used it in the same way since its first version.

use std::collections::HashSet;
use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;

use wl_clipboard_rs::{copy, paste};

/// Every type on the clipboard with its contents.
pub type Offer = Vec<(String, Vec<u8>)>;

/// Offered before a copy. When it is gone, the app has answered.
const MARKER: &str = "application/x-spellcheck-marker";
/// Klipper marks contents it re-offers with this. KWin ignores a new offer that
/// carries it unless the clipboard is empty, so it must not be saved.
const ONLY_IF_EMPTY: &str = "application/x-kde-onlyReplaceEmpty";
/// Keeps an offer out of Klipper's history. Password managers set it too, so
/// it must survive a save and restore.
const NO_HISTORY: &str = "x-kde-passwordManagerHint";
/// An app that does not answer must not hang a fix.
const READ_LIMIT: Duration = Duration::from_secs(3);

fn types() -> HashSet<String> {
    paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified)
        .unwrap_or_default()
}

fn read(mime: &str) -> Option<Vec<u8>> {
    let (mut pipe, _) = paste::get_contents(
        paste::ClipboardType::Regular,
        paste::Seat::Unspecified,
        paste::MimeType::Specific(mime),
    )
    .ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if pipe.read_to_end(&mut bytes).is_ok() {
            let _ = tx.send(bytes);
        }
    });
    rx.recv_timeout(READ_LIMIT).ok()
}

pub fn read_text() -> Option<String> {
    let have = types();
    // Copied files come with their names as text. They are not a text field.
    if have.contains("text/uri-list") {
        return None;
    }
    let mime = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
        .into_iter()
        .find(|m| have.contains(*m))?;
    String::from_utf8(read(mime)?).ok()
}

pub fn save() -> Offer {
    let mut all: Vec<_> = types().into_iter().filter(|m| worth_saving(m)).collect();
    all.sort();
    drop_converted_images(&mut all);
    all.into_iter()
        .filter_map(|m| read(&m).map(|b| (m, b)))
        .collect()
}

fn worth_saving(mime: &str) -> bool {
    // Names without a slash are X11 aliases and requests such as TARGETS.
    (mime.contains('/') || mime == NO_HISTORY) && mime != ONLY_IF_EMPTY && mime != MARKER
}

/// Apps offer a picture in every format they can convert it to (Spectacle: 37),
/// and converting them all takes seconds. One is enough: PNG loses nothing and
/// every app reads it.
fn drop_converted_images(types: &mut Vec<String>) {
    if types.iter().any(|m| m == "image/png") {
        types.retain(|m| {
            m == "image/png" || !(m.starts_with("image/") || m == "application/x-qt-image")
        });
    }
}

pub fn offer(items: Offer) -> Result<(), String> {
    if items.is_empty() {
        return copy::clear(copy::ClipboardType::Regular, copy::Seat::All)
            .map_err(|e| e.to_string());
    }
    let sources = items
        .into_iter()
        .map(|(mime, bytes)| copy::MimeSource {
            source: copy::Source::Bytes(bytes.into()),
            mime_type: copy::MimeType::Specific(mime),
        })
        .collect();
    let mut options = copy::Options::new();
    options.omit_additional_text_mime_types(true);
    options.copy_multi(sources).map_err(|e| e.to_string())
}

pub fn offer_marker() -> Result<(), String> {
    offer(vec![
        (MARKER.into(), b"1".to_vec()),
        (NO_HISTORY.into(), b"secret".to_vec()),
    ])
}

pub fn has_marker() -> bool {
    types().contains(MARKER)
}

pub fn has_new_contents() -> bool {
    let have = types();
    !have.is_empty() && !have.contains(MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_saved_once() {
        let picture = ["image/bmp", "image/png", "image/webp", "text/html"];
        let mut types = picture.map(String::from).to_vec();
        drop_converted_images(&mut types);
        assert_eq!(types, ["image/png", "text/html"]);
        let mut types = vec!["image/svg+xml".to_string()];
        drop_converted_images(&mut types);
        assert_eq!(types, ["image/svg+xml"]);
    }

    #[test]
    fn saves_contents_and_the_password_hint_but_no_aliases() {
        for mime in ["text/plain", "image/png", NO_HISTORY] {
            assert!(worth_saving(mime), "{mime}");
        }
        for mime in ["TARGETS", "UTF8_STRING", ONLY_IF_EMPTY, MARKER] {
            assert!(!worth_saving(mime), "{mime}");
        }
    }
}
