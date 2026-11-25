//! Start LiveTyper at login on Linux: an XDG autostart entry, as `start_with_windows` does on
//! Windows (`src/autostart.rs`). KDE Plasma and GNOME both read `~/.config/autostart`.
//!
//! It runs at every start, so the entry follows the setting: on creates or updates it, off
//! removes it. A build in Cargo's `target` folder never registers itself, as on Windows.

use std::fs;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "io.github.franklima260.LiveTyper.desktop";

pub fn apply(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if is_dev_build(&exe) {
        log::info!("start at login: skipped for a development build");
        return Ok(());
    }
    let file = autostart_dir().join(FILE_NAME);
    if enabled {
        let text = entry(&exe);
        if fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            fs::create_dir_all(autostart_dir()).map_err(|e| e.to_string())?;
            fs::write(&file, text).map_err(|e| e.to_string())?;
            log::info!("start at login: on ({})", file.display());
        }
    } else if file.exists() {
        fs::remove_file(&file).map_err(|e| e.to_string())?;
        log::info!("start at login: off");
    }
    Ok(())
}

fn is_dev_build(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "target")
}

/// `$XDG_CONFIG_HOME/autostart`, or `~/.config/autostart`.
fn autostart_dir() -> PathBuf {
    crate::paths::roaming_dir()
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        .join("autostart")
}

fn entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=LiveTyper\n\
         Comment=Local speech-to-text dictation\n\
         Exec={}\n\
         Icon=io.github.franklima260.LiveTyper\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        exec_quote(&exe.to_string_lossy())
    )
}

/// Quotes a path for `Exec=` by the Desktop Entry rules: in double quotes, with `"`, `` ` ``,
/// `$` and `\` escaped by a backslash, and `%` doubled.
fn exec_quote(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_starts_this_program_and_quotes_its_path() {
        let text = entry(Path::new("/opt/Live Typer/livetyper"));
        assert!(text.contains("Exec=\"/opt/Live Typer/livetyper\"\n"));
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
        assert_eq!(
            exec_quote("/a/$b`c\"d\\e%f"),
            "\"/a/\\$b\\`c\\\"d\\\\e%%f\""
        );
    }

    #[test]
    fn a_cargo_build_does_not_register_itself() {
        assert!(is_dev_build(Path::new(
            "/home/u/LiveTyper/target/release/livetyper"
        )));
        assert!(!is_dev_build(Path::new("/usr/bin/livetyper")));
    }
}
