//! The user's own words: names and jargon that the Recast listens for.
//!
//! One word or short phrase per line in a text file; a line that starts with `#` is a comment. On
//! Linux it is the word list of the Spellcheck app, so that a word added there also works here.

use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
const TEMPLATE: &str = "\
# One word per line. LiveTyper listens for these words, and Spellcheck accepts them.
";
#[cfg(windows)]
const TEMPLATE: &str = "\
# One word per line. LiveTyper listens for these words.
";

/// The words in `path`, or none if it does not exist.
pub fn load(path: &Path) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!("cannot read the word list {}: {e}", path.display());
            Vec::new()
        }
    }
}

/// Brackets are left out because the speech runtime refuses a whole Recast if a word is one of its
/// control tokens (for example `<unk>`). A NUL has the same effect.
fn parse(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter(|line| !line.contains(['<', '[', '\0']))
        .map(str::to_owned)
        .collect()
}

/// The word list `path` for the user to edit, made if it does not exist.
pub fn file_to_edit(path: PathBuf) -> PathBuf {
    if let Err(e) = create(&path) {
        log::error!("cannot make the word list {}: {e}", path.display());
    }
    path
}

/// Adds `word` to the end of the word list, unless it is there.
#[cfg(target_os = "linux")]
pub fn add(path: &Path, word: &str) -> std::io::Result<()> {
    create(path)?;
    let text = std::fs::read_to_string(path)?;
    if text.lines().any(|line| line.trim() == word) {
        return Ok(());
    }
    // A file edited by hand may not end with a line break.
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    std::io::Write::write_all(&mut file, format!("{gap}{word}\n").as_bytes())
}

fn create(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::File::create_new(path) {
        Ok(mut file) => std::io::Write::write_all(&mut file, TEMPLATE.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_trimmed_and_comments_are_left_out() {
        let text = "\u{feff}# mine\r\n  KiCad \r\n\r\nOSH Cut\r\n#old\r\nC#";
        assert_eq!(parse(text), ["KiCad", "OSH Cut", "C#"]);
    }

    #[test]
    fn words_that_would_stop_a_recast_are_left_out() {
        assert_eq!(parse("<unk>\n[pad]\na\0b\nVulkan"), ["Vulkan"]);
    }

    #[test]
    fn a_new_list_is_empty_and_an_old_one_is_kept() {
        let dir = std::env::temp_dir().join(format!("livetyper-words-{}", std::process::id()));
        let path = dir.join("new/words.txt");
        assert!(load(&path).is_empty());
        create(&path).unwrap();
        assert!(load(&path).is_empty());
        std::fs::write(&path, "Parakeet\n").unwrap();
        create(&path).unwrap();
        assert_eq!(load(&path), ["Parakeet"]);
        #[cfg(target_os = "linux")]
        {
            std::fs::write(&path, "Parakeet").unwrap();
            add(&path, "KiCad").unwrap();
            add(&path, "Parakeet").unwrap();
            assert_eq!(load(&path), ["Parakeet", "KiCad"]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
