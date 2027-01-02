//! "Every time" fixes: text that LiveTyper always hears wrong, and what it types in its place.
//!
//! One `heard => wanted` per line in a text file. Only the user makes these, one by one, because a
//! rule also changes the heard word where it is right. Nothing here guesses by sound (ADR 0011).

use std::path::Path;

const TEMPLATE: &str = "\
# What LiveTyper changes every time: heard => wanted. Delete a line to stop it.
# A rule also changes the word where it was right.
";

type Rule = (String, String);

pub fn load(path: &Path) -> Vec<Rule> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!("cannot read the automatic fixes {}: {e}", path.display());
            Vec::new()
        }
    }
}

fn parse(text: &str) -> Vec<Rule> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once("=>"))
        .map(|(heard, wanted)| (heard.trim().to_owned(), wanted.trim().to_owned()))
        .filter(|(heard, wanted)| !heard.is_empty() && !wanted.is_empty())
        .collect()
}

/// Adds a rule, in place of an older one for the same heard text.
pub fn add(path: &Path, heard: &str, wanted: &str) -> std::io::Result<()> {
    create(path)?;
    let old = std::fs::read_to_string(path)?;
    let same = |line: &str| {
        parse(line)
            .first()
            .is_some_and(|(old, _)| old.to_lowercase() == heard.to_lowercase())
    };
    let mut text: String = old
        .lines()
        .filter(|line| !same(line))
        .flat_map(|line| [line, "\n"])
        .collect();
    text.push_str(&format!("{heard} => {wanted}\n"));
    std::fs::write(path, text)
}

pub fn create(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::File::create_new(path) {
        Ok(mut file) => std::io::Write::write_all(&mut file, TEMPLATE.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Changes each heard text that stands as whole words, in any case. The result of a rule is not
/// changed again. Where two rules fit, the longer one wins.
pub fn apply(rules: &[Rule], text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut after_word = false;
    while let Some(c) = text[at..].chars().next() {
        let hit = (!after_word)
            .then(|| {
                rules
                    .iter()
                    .filter_map(|(heard, wanted)| Some((match_len(&text[at..], heard)?, wanted)))
                    .max_by_key(|(len, _)| *len)
            })
            .flatten();
        let end = if let Some((len, wanted)) = hit {
            out.push_str(wanted);
            at + len
        } else {
            out.push(c);
            at + c.len_utf8()
        };
        after_word = text[at..end]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        at = end;
    }
    out
}

/// The bytes of `text` that `heard` takes at its start, if it ends there as a whole word.
fn match_len(text: &str, heard: &str) -> Option<usize> {
    let mut rest = text.chars();
    let mut last = None;
    for h in heard.chars() {
        let c = rest.next()?;
        if c != h && !c.to_lowercase().eq(h.to_lowercase()) {
            return None;
        }
        last = Some(c);
    }
    let inside = last?.is_alphanumeric()
        && rest
            .clone()
            .next()
            .is_some_and(|next| next.is_alphanumeric());
    (!inside).then(|| text.len() - rest.as_str().len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(list: &[(&str, &str)]) -> Vec<Rule> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn whole_words_change_in_any_case() {
        let rules = rules(&[("clipper", "Klipper"), ("plan notator", "Plannotator")]);
        assert_eq!(
            apply(&rules, "Clipper's log, clippers, eclipper. Plan notator!"),
            "Klipper's log, clippers, eclipper. Plannotator!"
        );
    }

    #[test]
    fn the_longer_rule_wins_and_results_do_not_change_again() {
        let rules = rules(&[("a", "b"), ("b", "c"), ("a b", "x a")]);
        assert_eq!(apply(&rules, "a b, a, b"), "x a, b, c");
    }

    #[test]
    fn other_scripts_and_no_rules_are_safe() {
        assert_eq!(apply(&[], "Größe, 東京"), "Größe, 東京");
        assert_eq!(
            apply(&rules(&[("größe", "Maß")]), "GRÖßE größen"),
            "Maß größen"
        );
    }

    #[test]
    fn a_new_rule_takes_the_place_of_the_old_one() {
        let dir = std::env::temp_dir().join(format!("livetyper-fixes-{}", std::process::id()));
        let path = dir.join("replacements.txt");
        add(&path, "Oshkut", "Osh Cut").unwrap();
        add(&path, "Clipper", "Klipper").unwrap();
        add(&path, "oshkut", "OSH Cut").unwrap();
        assert_eq!(
            load(&path),
            rules(&[("Clipper", "Klipper"), ("oshkut", "OSH Cut")])
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("# What")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
