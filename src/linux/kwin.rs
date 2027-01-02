//! The focused window on KDE Plasma, for the follow-up space rule and for "Fix a word". Windows gets it from the
//! foreground window and GNOME from the LiveTyper Shell extension; on KDE a small KWin script
//! reports each window activation to LiveTyper over D-Bus.
//!
//! The script sends KWin's internal id of the window and its class: no title or text. LiveTyper
//! uses the class only to tell whether the window is a terminal, and does not keep or log it. It
//! takes reports only from KWin, and unloads the script when it quits.

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gtk4::{gio, glib, prelude::*};

use super::portal::is_terminal_class;

const PLUGIN: &str = "livetyper-focus";
const PATH: &str = "/io/github/franklima260/LiveTyper/KWin";
const INTERFACE: &str = "io.github.franklima260.LiveTyper.KWin";
const XML: &str = r#"<node>
  <interface name="io.github.franklima260.LiveTyper.KWin">
    <method name="ActiveWindow"><arg name="id" type="s" direction="in"/><arg name="class" type="s" direction="in"/></method>
  </interface>
</node>"#;
const TIMEOUT_MS: i32 = 2000;

#[derive(Clone, Copy)]
struct Window {
    key: u32,
    terminal: bool,
}

pub struct FocusWatch {
    bus: gio::DBusConnection,
    active: Rc<Cell<Option<Window>>>,
    _registration: gio::RegistrationId,
}

impl FocusWatch {
    /// Registers the D-Bus object and loads the KWin script. Fails if KWin is not running.
    pub fn start(bus: &gio::DBusConnection, app_id: &str) -> Result<FocusWatch, String> {
        let kwin = name_owner(bus, "org.kde.KWin").ok_or("KWin is not running")?;
        let info = gio::DBusNodeInfo::for_xml(XML)
            .map_err(|e| e.to_string())?
            .lookup_interface(INTERFACE)
            .ok_or("no KWin interface")?;
        let active: Rc<Cell<Option<Window>>> = Rc::default();
        let store = active.clone();
        let registration = bus
            .register_object(PATH, &info)
            .method_call(move |_, sender, _, _, method, params, invocation| {
                // Only KWin may say which window has the focus.
                if method == "ActiveWindow" && sender == Some(kwin.as_str()) {
                    let (id, class) = params.get::<(String, String)>().unwrap_or_default();
                    store.set(window_key(&id).map(|key| Window {
                        key,
                        terminal: is_terminal_class(&class),
                    }));
                }
                invocation.return_value(None);
            })
            .build()
            .map_err(|e| format!("KWin focus: {e}"))?;

        let script = crate::paths::local_dir().join("kwin-focus.js");
        std::fs::create_dir_all(crate::paths::local_dir()).map_err(|e| e.to_string())?;
        std::fs::write(&script, script_text(app_id)).map_err(|e| e.to_string())?;
        let script = script.to_string_lossy().into_owned();
        let load_bus = bus.clone();
        glib::spawn_future_local(async move {
            if let Err(error) = load(&load_bus, &script).await {
                log::warn!("KWin focus script: {error}; follow-up Dictations get no space");
            }
        });
        Ok(FocusWatch {
            bus: bus.clone(),
            active,
            _registration: registration,
        })
    }

    /// The window that has the focus now, as a number that is the same for the same window.
    pub fn active(&self) -> Option<u32> {
        self.active.get().map(|window| window.key)
    }

    /// Whether the focused window is a terminal, where Shift+Left does not select text.
    pub fn is_terminal(&self) -> bool {
        self.active.get().is_some_and(|window| window.terminal)
    }
}

impl Drop for FocusWatch {
    fn drop(&mut self) {
        let _ = scripting(&self.bus, "unloadScript", (PLUGIN,).to_variant());
    }
}

/// Unloads an old copy, loads the script and runs it (the paths of KWin 6 and of KWin 5).
async fn load(bus: &gio::DBusConnection, script: &str) -> Result<(), String> {
    let _ = scripting(bus, "unloadScript", (PLUGIN,).to_variant());
    let reply = bus
        .call_future(
            Some("org.kde.KWin"),
            "/Scripting",
            "org.kde.kwin.Scripting",
            "loadScript",
            Some(&(script, PLUGIN).to_variant()),
            Some(glib::VariantTy::new("(i)").unwrap()),
            gio::DBusCallFlags::NO_AUTO_START,
            TIMEOUT_MS,
        )
        .await
        .map_err(|e| e.to_string())?;
    let (id,) = reply.get::<(i32,)>().ok_or("no script id")?;
    if id < 0 {
        return Err("KWin did not load the script".into());
    }
    for path in [format!("/Scripting/Script{id}"), format!("/{id}")] {
        let ran = bus
            .call_future(
                Some("org.kde.KWin"),
                &path,
                "org.kde.kwin.Script",
                "run",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                TIMEOUT_MS,
            )
            .await;
        if ran.is_ok() {
            log::info!("KWin focus script runs");
            return Ok(());
        }
    }
    Err("KWin did not run the script".into())
}

fn scripting(
    bus: &gio::DBusConnection,
    method: &str,
    args: glib::Variant,
) -> Result<glib::Variant, glib::Error> {
    bus.call_sync(
        Some("org.kde.KWin"),
        "/Scripting",
        "org.kde.kwin.Scripting",
        method,
        Some(&args),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        500,
        gio::Cancellable::NONE,
    )
}

fn name_owner(bus: &gio::DBusConnection, name: &str) -> Option<String> {
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        Some(&(name,).to_variant()),
        Some(glib::VariantTy::new("(s)").unwrap()),
        gio::DBusCallFlags::NONE,
        500,
        gio::Cancellable::NONE,
    )
    .ok()?
    .get::<(String,)>()
    .map(|(owner,)| owner)
}

/// The KWin script. KWin 6 names it `windowActivated` and `activeWindow`; KWin 5 `clientActivated`
/// and `activeClient`.
fn script_text(app_id: &str) -> String {
    format!(
        "// LiveTyper: tells LiveTyper which window has the focus (its id and class), so that\n\
         // a Dictation that follows the last one in the same window starts with a space.\n\
         function report(window) {{\n\
         \x20   callDBus(\"{app_id}\", \"{PATH}\", \"{INTERFACE}\", \"ActiveWindow\",\n\
         \x20       window ? String(window.internalId) : \"\",\n\
         \x20       window ? String(window.resourceClass) : \"\");\n\
         }}\n\
         (workspace.windowActivated || workspace.clientActivated).connect(report);\n\
         report(workspace.activeWindow || workspace.activeClient);\n"
    )
}

/// The same number for the same window id; `None` when no window has the focus.
fn window_key(id: &str) -> Option<u32> {
    if id.is_empty() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    Some(hasher.finish() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_reports_no_title_to_livetyper() {
        let text = script_text("io.github.franklima260.LiveTyper");
        assert!(text.contains("callDBus(\"io.github.franklima260.LiveTyper\", \"/io/github/franklima260/LiveTyper/KWin\""));
        assert!(text.contains("String(window.internalId)"));
        assert!(!text.contains("caption"));
    }

    #[test]
    fn the_same_window_gives_the_same_key() {
        let a = "{3f2504e0-4f89-11d3-9a0c-0305e82c3301}";
        assert_eq!(window_key(a), window_key(a));
        assert_ne!(window_key(a), window_key("{other}"));
        assert_eq!(window_key(""), None);
    }

    #[test]
    fn the_interface_parses() {
        assert!(
            gio::DBusNodeInfo::for_xml(XML)
                .unwrap()
                .lookup_interface(INTERFACE)
                .is_some()
        );
    }
}
