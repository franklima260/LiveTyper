//! The "Fix a word" shortcut on KDE, registered with KGlobalAccel, so that the app in front does
//! not get the keys. From Spellcheck, which has used it since its first version.

use gtk4::{gio, glib, prelude::*};

const SERVICE: &str = "org.kde.kglobalaccel";
/// KGlobalAccel::SetPresent and NoAutoloading: active now, and the settings file wins over what
/// KDE remembers.
const ACTIVE_FROM_SETTINGS: u32 = 2 | 4;

fn action() -> Vec<&'static str> {
    vec!["livetyper", "fix-word", "LiveTyper", "Fix a word"]
}

pub struct Shortcut {
    bus: gio::DBusConnection,
    _pressed: gio::SignalSubscription,
}

impl Shortcut {
    pub fn register(
        bus: &gio::DBusConnection,
        keys: &str,
        on_press: impl Fn() + 'static,
    ) -> Result<Self, String> {
        let code = parse(keys)?;
        let pressed = bus.subscribe_to_signal(
            Some(SERVICE),
            Some("org.kde.kglobalaccel.Component"),
            Some("globalShortcutPressed"),
            Some("/component/livetyper"),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| on_press(),
        );
        let shortcut = Self {
            bus: bus.clone(),
            _pressed: pressed,
        };
        shortcut.call("doRegister", &(action(),).to_variant())?;
        let wanted = (action(), vec![code], ACTIVE_FROM_SETTINGS).to_variant();
        let got = shortcut.call("setShortcut", &wanted)?;
        let got = got.child_value(0).get::<Vec<i32>>().unwrap_or_default();
        if got.first() != Some(&code) {
            return Err(format!("{keys} is already used by something else"));
        }
        Ok(shortcut)
    }

    fn call(&self, method: &str, args: &glib::Variant) -> Result<glib::Variant, String> {
        self.bus
            .call_sync(
                Some(SERVICE),
                "/kglobalaccel",
                "org.kde.KGlobalAccel",
                method,
                Some(args),
                None,
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
            )
            .map_err(|e| format!("KDE did not take the shortcut: {e}"))
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        let _ = self.call("setInactive", &(action(),).to_variant());
    }
}

/// "Meta+Space" as a Qt key code.
fn parse(text: &str) -> Result<i32, String> {
    let bad = || format!("fix_word_key: \"{text}\" is not a shortcut, such as Meta+Shift+Space");
    let (mods, key) = text.trim().rsplit_once('+').unwrap_or(("", text.trim()));
    let mut code = 0;
    for part in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
        code |= match part.to_lowercase().as_str() {
            "shift" => 0x0200_0000,
            "ctrl" | "control" => 0x0400_0000,
            "alt" => 0x0800_0000,
            "meta" | "super" | "win" => 0x1000_0000,
            _ => return Err(bad()),
        };
    }
    let key = key.trim().to_uppercase();
    let function = key
        .strip_prefix('F')
        .and_then(|n| n.parse::<i32>().ok())
        .filter(|n| (1..=35).contains(n));
    let mut chars = key.chars();
    let key = match (function, chars.next(), chars.next()) {
        (Some(n), ..) => 0x0100_0030 + n - 1,
        (None, Some(c), None) if c.is_ascii_graphic() => c as i32,
        _ if key == "SPACE" => ' ' as i32,
        _ => return Err(bad()),
    };
    // A plain letter would stop working everywhere.
    if code & !0x0200_0000 == 0 && function.is_none() {
        return Err(bad());
    }
    Ok(code | key)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn shortcuts_become_qt_codes() {
        assert_eq!(parse("Meta+Shift+Space"), Ok(0x1200_0020));
        assert_eq!(parse("ctrl + alt + s"), Ok(0x0c00_0053));
        assert_eq!(parse("F9"), Ok(0x0100_0038));
        for bad in ["", ";", "Shift+a", "Meta+", "Hyper+a", "Meta+Banana"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
