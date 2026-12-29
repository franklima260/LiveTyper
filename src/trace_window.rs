//! The Text Trace window on Windows: choose Dictations and parts, see exactly what will be
//! exported, and export or clear. Nothing is written to disk except by "Export selected".
//!
//! The same window, texts and rules as the Linux one (`src/linux/trace_window.rs`). The export
//! folder gets an owner-only access list, as the Linux folder gets mode 0700 (ADR 0010).

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HLOCAL, HWND, LPARAM, LRESULT, LocalFree, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontIndirectW, DT_CALCRECT, DT_WORDBREAK, DeleteObject, DrawTextW, GetDC,
    HBRUSH, HFONT, ReleaseDC, SelectObject,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Controls::{
    EM_SETLIMITTEXT, ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, LVCF_WIDTH,
    LVCOLUMNW, LVIF_PARAM, LVIF_STATE, LVIF_TEXT, LVIS_STATEIMAGEMASK, LVITEMW, LVM_DELETEALLITEMS,
    LVM_GETITEMSTATE, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVN_ITEMCHANGED, LVS_EX_CHECKBOXES,
    LVS_EX_FULLROWSELECT, LVS_NOCOLUMNHEADER, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NMHDR,
    NMLISTVIEW, WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_PUSHBUTTON, CW_USEDEFAULT,
    CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY,
    GetClientRect, HMENU, IsDialogMessageW, IsWindow, MSG, NONCLIENTMETRICSW, RegisterClassW,
    SPI_GETNONCLIENTMETRICS, SW_RESTORE, SW_SHOWNORMAL, SWP_NOMOVE, SWP_NOZORDER, SendMessageW,
    SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_NOTIFY, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_BORDER,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::trace::{ExportOptions, TraceStore};

pub type SharedStore = Rc<RefCell<TraceStore>>;

const ID_LIST: usize = 101;
const ID_PASTE: usize = 102;
const ID_STEPS: usize = 103;
const ID_REAL_WORDS: usize = 104;
const ID_AUDIO: usize = 105;
const ID_REFRESH: usize = 108;
const ID_CLEAR: usize = 109;
const ID_EXPORT: usize = 110;

const INTRO: &str = "These Dictations are kept in memory only. Quitting LiveTyper or Clear all deletes them. \
Tick the Dictations and parts to export, check the preview, then export. \
The export is the only thing written to disk.";

/// The window size in device-independent pixels, as on Linux.
const WIDTH: i32 = 760;
const HEIGHT: i32 = 640;
const MARGIN: i32 = 12;
const GAP: i32 = 8;
const LIST_HEIGHT: i32 = 160;
const ROW_HEIGHT: i32 = 24;
const BUTTON_HEIGHT: i32 = 28;
const STATUS_HEIGHT: i32 = 40;

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

struct Ui {
    hwnd: HWND,
    store: Option<SharedStore>,
    /// The off-state text, or the intro.
    intro: HWND,
    list: HWND,
    options: [HWND; 4],
    preview_label: HWND,
    preview: HWND,
    status: HWND,
    buttons: [HWND; 3],
    selected: HashSet<u64>,
    /// The ids of the list rows, top to bottom.
    rows: Vec<u64>,
    /// True while the list is being filled: its check notifications are not the user's.
    filling: bool,
    font: HFONT,
    mono: HFONT,
}

/// Opens the window, or brings it to the front. `store` is `None` while the trace is off.
pub fn open(store: Option<SharedStore>) {
    let existing = UI.with(|ui| ui.borrow().as_ref().map(|ui| ui.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                return;
            }
        }
    }
    if let Err(e) = create(store) {
        log::error!("Text Trace window: {e}");
    }
}

/// Lets Tab and Enter move between the window's controls. Call it for each message of the loop.
pub fn is_dialog_message(msg: &MSG) -> bool {
    let hwnd = UI.with(|ui| ui.borrow().as_ref().map(|ui| ui.hwnd));
    hwnd.is_some_and(|hwnd| unsafe { IsDialogMessageW(hwnd, msg).as_bool() })
}

fn create(store: Option<SharedStore>) -> windows::core::Result<()> {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class_name = w!("LiveTyperTextTrace");
        if !REGISTERED.swap(true, Ordering::SeqCst) {
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_LISTVIEW_CLASSES,
            });
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class_name,
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut _),
                // The app icon, resource 1 (assets\livetyper.rc).
                hIcon: windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                    Some(instance.into()),
                    // MAKEINTRESOURCE(1): an id, not an address.
                    PCWSTR(std::ptr::without_provenance(1)),
                )
                .unwrap_or_default(),
                hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(
                    None,
                    windows::Win32::UI::WindowsAndMessaging::IDC_ARROW,
                )
                .unwrap_or_default(),
                ..Default::default()
            });
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("LiveTyper Text Trace"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            WIDTH,
            HEIGHT,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = |v: i32| v * GetDpiForWindow(hwnd) as i32 / 96;
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            scale(WIDTH),
            scale(HEIGHT),
            SWP_NOMOVE | SWP_NOZORDER,
        );

        let child =
            |class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: usize| {
                CreateWindowExW(
                    ex,
                    class,
                    &HSTRING::from(text),
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(id as *mut _)),
                    Some(instance.into()),
                    None,
                )
                .unwrap_or_default()
            };
        let no_ex = WINDOW_EX_STYLE(0);
        let label = |text: &str| child(w!("STATIC"), text, WINDOW_STYLE(0), no_ex, 0);

        let mut ui = Ui {
            hwnd,
            store: store.clone(),
            intro: HWND::default(),
            list: HWND::default(),
            options: [HWND::default(); 4],
            preview_label: HWND::default(),
            preview: HWND::default(),
            status: HWND::default(),
            buttons: [HWND::default(); 3],
            selected: HashSet::new(),
            rows: Vec::new(),
            filling: false,
            font: HFONT::default(),
            mono: HFONT::default(),
        };
        if store.is_none() {
            ui.intro = label(&format!(
                "The Text Trace is off, so nothing is recorded.\r\n\r\n\
                 To turn it on, set text_trace = true in {} and restart LiveTyper. \
                 Read the Text Trace section of the README first.",
                crate::paths::settings_file().display()
            ));
        } else {
            ui.intro = label(INTRO);
            ui.list = child(
                WC_LISTVIEWW,
                "",
                WINDOW_STYLE(LVS_REPORT | LVS_NOCOLUMNHEADER | LVS_SINGLESEL | LVS_SHOWSELALWAYS)
                    | WS_TABSTOP,
                WS_EX_CLIENTEDGE,
                ID_LIST,
            );
            let extended = (LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT) as isize;
            SendMessageW(
                ui.list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                Some(WPARAM(extended as usize)),
                Some(LPARAM(extended)),
            );
            let column = LVCOLUMNW {
                mask: LVCF_WIDTH,
                cx: 400,
                ..Default::default()
            };
            SendMessageW(
                ui.list,
                LVM_INSERTCOLUMNW,
                Some(WPARAM(0)),
                Some(LPARAM(&column as *const _ as isize)),
            );
            let defaults = ExportOptions::default();
            let check = |text: &str, id: usize, on: bool| {
                let button = child(
                    w!("BUTTON"),
                    text,
                    WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
                    no_ex,
                    id,
                );
                SendMessageW(button, BM_SETCHECK, Some(WPARAM(usize::from(on))), None);
                button
            };
            ui.options = [
                check("Paste details and read-back", ID_PASTE, defaults.paste),
                check("Recast steps", ID_STEPS, defaults.steps),
                check("Real words", ID_REAL_WORDS, defaults.real_words),
                check("Audio", ID_AUDIO, defaults.audio),
            ];
            ui.preview_label = label("Preview of the export:");
            ui.preview = child(
                w!("EDIT"),
                "",
                WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32)
                    | WS_VSCROLL
                    | WS_BORDER
                    | WS_TABSTOP,
                no_ex,
                0,
            );
            // No 32K limit: a long trace must show in full.
            SendMessageW(ui.preview, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            // Read-only, but selectable, like the Linux status label.
            ui.status = child(
                w!("EDIT"),
                "",
                WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
                no_ex,
                0,
            );
            let button = |text: &str, id: usize| {
                child(
                    w!("BUTTON"),
                    text,
                    WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
                    no_ex,
                    id,
                )
            };
            ui.buttons = [
                button("Refresh", ID_REFRESH),
                button("Clear all", ID_CLEAR),
                button("Export selected\u{2026}", ID_EXPORT),
            ];
        }
        UI.with(|cell| *cell.borrow_mut() = Some(ui));
        with_ui(|ui| {
            ui.set_fonts();
            ui.layout();
            ui.fill_list();
        });
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        with_ui(|ui| {
            let first = if ui.list.is_invalid() {
                ui.intro
            } else {
                ui.list
            };
            let _ = SetFocus(Some(first));
        });
    }
    Ok(())
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            with_ui(|ui| ui.layout());
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER,
                );
            }
            with_ui(|ui| {
                ui.set_fonts();
                ui.layout();
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                match id {
                    ID_PASTE | ID_STEPS | ID_REAL_WORDS | ID_AUDIO => {
                        with_ui(|ui| ui.update_preview());
                    }
                    ID_REFRESH => {
                        with_ui(|ui| ui.fill_list());
                    }
                    ID_CLEAR => {
                        with_ui(|ui| ui.clear_all());
                    }
                    ID_EXPORT => {
                        with_ui(|ui| ui.export());
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_NOTIFY => {
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            if header.idFrom == ID_LIST && header.code == LVN_ITEMCHANGED {
                let change = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
                let check_changed = (change.uChanged.0 & LVIF_STATE.0) != 0
                    && ((change.uNewState ^ change.uOldState) & LVIS_STATEIMAGEMASK.0) != 0;
                if check_changed {
                    with_ui(|ui| ui.on_check(change.iItem));
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            UI.with(|cell| {
                if let Some(ui) = cell.borrow_mut().take() {
                    unsafe {
                        let _ = DeleteObject(ui.font.into());
                        let _ = DeleteObject(ui.mono.into());
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Ui {
    fn dpi(&self) -> i32 {
        unsafe { GetDpiForWindow(self.hwnd) as i32 }
    }

    fn scale(&self, v: i32) -> i32 {
        v * self.dpi() / 96
    }

    /// The system message font, and a monospace font for the preview, at the window's DPI.
    fn set_fonts(&mut self) {
        unsafe {
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            let _ = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some(&mut metrics as *mut _ as *mut _),
                0,
                self.dpi() as u32,
            );
            let font = CreateFontIndirectW(&metrics.lfMessageFont);
            let mut mono_face = metrics.lfMessageFont;
            mono_face.lfFaceName = [0; 32];
            for (d, s) in mono_face
                .lfFaceName
                .iter_mut()
                .zip("Consolas".encode_utf16())
            {
                *d = s;
            }
            let mono = CreateFontIndirectW(&mono_face);
            for control in self.controls() {
                let f = if control == self.preview { mono } else { font };
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(f.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.mono.into());
            self.font = font;
            self.mono = mono;
        }
    }

    fn controls(&self) -> Vec<HWND> {
        let mut all = vec![
            self.intro,
            self.list,
            self.preview_label,
            self.preview,
            self.status,
        ];
        all.extend(self.options);
        all.extend(self.buttons);
        all.into_iter().filter(|h| !h.is_invalid()).collect()
    }

    /// The height of `text` in the message font when wrapped at `width` pixels.
    fn text_height(&self, text: &str, width: i32) -> i32 {
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            let old = SelectObject(dc, self.font.into());
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let mut rect = RECT {
                right: width,
                ..Default::default()
            };
            DrawTextW(dc, &mut wide, &mut rect, DT_CALCRECT | DT_WORDBREAK);
            SelectObject(dc, old);
            ReleaseDC(Some(self.hwnd), dc);
            rect.bottom
        }
    }

    fn text_width(&self, text: &str) -> i32 {
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            let old = SelectObject(dc, self.font.into());
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let mut rect = RECT::default();
            DrawTextW(dc, &mut wide, &mut rect, DT_CALCRECT);
            SelectObject(dc, old);
            ReleaseDC(Some(self.hwnd), dc);
            rect.right
        }
    }

    fn layout(&self) {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let margin = self.scale(MARGIN);
        let gap = self.scale(GAP);
        let width = (client.right - 2 * margin).max(self.scale(100));
        let place = |hwnd: HWND, x: i32, y: i32, w: i32, h: i32| unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER);
        };
        let intro_text = if self.list.is_invalid() {
            get_text(self.intro)
        } else {
            INTRO.to_owned()
        };
        let intro_height = self.text_height(&intro_text, width);
        place(self.intro, margin, margin, width, intro_height);
        if self.list.is_invalid() {
            return;
        }
        let mut y = margin + intro_height + gap;
        let list_height = self.scale(LIST_HEIGHT);
        place(self.list, margin, y, width, list_height);
        unsafe {
            SendMessageW(
                self.list,
                LVM_SETCOLUMNWIDTH,
                Some(WPARAM(0)),
                Some(LPARAM((width - self.scale(24)) as isize)),
            );
        }
        y += list_height + gap;
        let row = self.scale(ROW_HEIGHT);
        let mut x = margin;
        for option in self.options {
            let w = self.text_width(&get_text(option)) + self.scale(28);
            place(option, x, y, w, row);
            x += w + self.scale(12);
        }
        y += row + gap;
        let label_height = self.text_height("Preview", width);
        place(self.preview_label, margin, y, width, label_height);
        y += label_height + self.scale(4);
        let button_height = self.scale(BUTTON_HEIGHT);
        let status_height = self.scale(STATUS_HEIGHT);
        let bottom = client.bottom - margin;
        let preview_height =
            (bottom - button_height - gap - status_height - gap - y).max(self.scale(60));
        place(self.preview, margin, y, width, preview_height);
        y += preview_height + gap;
        place(self.status, margin, y, width, status_height);
        y += status_height + gap;
        let mut x = margin;
        for button in self.buttons {
            let w = self.text_width(&get_text(button)) + self.scale(32);
            place(button, x, y, w, button_height);
            x += w + gap;
        }
    }

    fn options(&self) -> ExportOptions {
        let on = |hwnd: HWND| unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None).0 == 1 };
        ExportOptions {
            paste: on(self.options[0]),
            steps: on(self.options[1]),
            real_words: on(self.options[2]),
            audio: on(self.options[3]),
        }
    }

    fn ids(&self) -> Vec<u64> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        store
            .borrow()
            .items()
            .map(|item| item.id)
            .filter(|id| self.selected.contains(id))
            .collect()
    }

    fn fill_list(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.filling = true;
        unsafe {
            SendMessageW(self.list, LVM_DELETEALLITEMS, None, None);
        }
        self.rows.clear();
        let store = store.borrow();
        // Forget selections of Dictations that are no longer kept.
        self.selected
            .retain(|id| store.items().any(|item| item.id == *id));
        let lines: Vec<(Option<u64>, String)> = if store.is_empty() {
            vec![(
                None,
                "No Dictations recorded yet. Dictate, then press Refresh.".to_owned(),
            )]
        } else {
            store
                .items()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|item| {
                    let words = item
                        .engine
                        .as_ref()
                        .map(|engine| first_words(&engine.final_text))
                        .unwrap_or_default();
                    (
                        Some(item.id),
                        format!(
                            "Dictation {} \u{b7} {} \u{b7} {}",
                            item.id, item.time, words
                        ),
                    )
                })
                .collect()
        };
        drop(store);
        for (index, (id, text)) in lines.into_iter().enumerate() {
            let mut wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let item = LVITEMW {
                mask: LVIF_TEXT | LVIF_PARAM,
                iItem: index as i32,
                pszText: PWSTR(wide.as_mut_ptr()),
                lParam: LPARAM(id.map_or(-1, |id| id as isize)),
                ..Default::default()
            };
            unsafe {
                SendMessageW(
                    self.list,
                    LVM_INSERTITEMW,
                    Some(WPARAM(0)),
                    Some(LPARAM(&item as *const _ as isize)),
                );
            }
            match id {
                Some(id) => {
                    self.rows.push(id);
                    self.set_checked(index, self.selected.contains(&id));
                }
                // The "no Dictations" line has no box to tick.
                None => self.set_state_image(index, 0),
            }
        }
        self.filling = false;
        self.update_preview();
    }

    fn set_checked(&self, index: usize, checked: bool) {
        self.set_state_image(index, if checked { 2 } else { 1 });
    }

    /// The check box image of a row: 0 none, 1 unticked, 2 ticked.
    fn set_state_image(&self, index: usize, image: u32) {
        let item = LVITEMW {
            stateMask: LVIS_STATEIMAGEMASK,
            state: windows::Win32::UI::Controls::LIST_VIEW_ITEM_STATE_FLAGS(image << 12),
            ..Default::default()
        };
        unsafe {
            SendMessageW(
                self.list,
                LVM_SETITEMSTATE,
                Some(WPARAM(index)),
                Some(LPARAM(&item as *const _ as isize)),
            );
        }
    }

    fn is_checked(&self, index: usize) -> bool {
        let state = unsafe {
            SendMessageW(
                self.list,
                LVM_GETITEMSTATE,
                Some(WPARAM(index)),
                Some(LPARAM(LVIS_STATEIMAGEMASK.0 as isize)),
            )
        };
        (state.0 as u32 >> 12) == 2
    }

    fn on_check(&mut self, index: i32) {
        if self.filling || index < 0 {
            return;
        }
        let Some(&id) = self.rows.get(index as usize) else {
            return;
        };
        if self.is_checked(index as usize) {
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
        }
        self.update_preview();
    }

    fn update_preview(&self) {
        let Some(store) = &self.store else { return };
        let ids = self.ids();
        let text = if ids.is_empty() {
            "Tick at least one Dictation to see what would be exported.".to_owned()
        } else {
            store.borrow().render(&ids, self.options())
        };
        set_text(self.preview, &text);
    }

    fn clear_all(&mut self) {
        let Some(store) = &self.store else { return };
        store.borrow_mut().clear();
        self.selected.clear();
        self.fill_list();
        set_text(
            self.status,
            "All recorded Dictations were deleted from memory.",
        );
    }

    fn export(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let ids = self.ids();
        if ids.is_empty() {
            set_text(self.status, "Tick at least one Dictation to export.");
            return;
        }
        let folder = export_base().join(format!("livetyper-text-trace-{}", timestamp()));
        match write_export(&store.borrow(), &ids, self.options(), &folder) {
            Ok(folder) => {
                log::info!("Text Trace: {} Dictations exported", ids.len());
                set_text(
                    self.status,
                    &format!(
                        "Exported to {}\nCheck the files before you send them. Delete the folder when you no longer need it.",
                        folder.display()
                    ),
                );
                crate::tray::open_file(&folder);
            }
            Err(error) => {
                log::warn!("Text Trace export failed: {error}");
                set_text(self.status, &format!("Export failed: {error}"));
            }
        }
    }
}

/// Edit controls need CR LF line ends.
fn set_text(hwnd: HWND, text: &str) {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
    }
}

fn get_text(hwnd: HWND) -> String {
    let mut buffer = [0u16; 1024];
    let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn first_words(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(5).collect();
    let more = text.split_whitespace().count() > words.len();
    format!("{}{}", words.join(" "), if more { "\u{2026}" } else { "" })
}

/// The Downloads folder, or the profile folder if there is none.
fn export_base() -> PathBuf {
    unsafe {
        if let Ok(path) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let text = path.to_string().unwrap_or_default();
            CoTaskMemFree(Some(path.0 as *const _));
            let dir = PathBuf::from(text);
            if dir.is_dir() {
                return dir;
            }
        }
    }
    std::env::var_os("USERPROFILE").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// Local time as `YYYYmmdd-HHMMSS`.
fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Local time as `HH:MM:SS`, for the Dictation list.
pub fn clock_time() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

/// Writes the export into `folder`, a new folder that only the user can open.
fn write_export(
    store: &TraceStore,
    ids: &[u64],
    options: ExportOptions,
    folder: &Path,
) -> std::io::Result<PathBuf> {
    create_private_dir(folder)?;
    write_new(
        &folder.join("text-trace.txt"),
        store.render(ids, options).as_bytes(),
    )?;
    if options.audio {
        for &id in ids {
            if let Some(wav) = store.wav(id) {
                write_new(&folder.join(format!("dictation-{id}.wav")), &wav)?;
            }
        }
    }
    Ok(folder.to_owned())
}

/// Creates `folder` with an access list that allows only the current user, protected from the
/// parent's entries. Files created in it inherit that list. Fails if the folder exists.
fn create_private_dir(folder: &Path) -> std::io::Result<()> {
    let sid = current_user_sid()?;
    let sddl = HSTRING::from(format!("D:P(A;OICI;FA;;;{sid})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(std::io::Error::other)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let created = CreateDirectoryW(&HSTRING::from(folder), Some(&attributes));
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        created.map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
    }
}

/// The SID of the user that runs LiveTyper, as `S-1-5-…`.
fn current_user_sid() -> std::io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(std::io::Error::other)?;
        let mut size = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        let mut buffer = vec![0u8; size as usize];
        let result = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr() as *mut _),
            size,
            &mut size,
        );
        let _ = CloseHandle(token);
        result.map_err(std::io::Error::other)?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(std::io::Error::other)?;
        let sid = text.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(text.0 as *mut _)));
        Ok(sid)
    }
}

/// Writes a new file; never overwrites one.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Closes the window, if it is open.
#[allow(dead_code)]
pub fn close() {
    let hwnd = UI.with(|ui| ui.borrow().as_ref().map(|ui| ui.hwnd));
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::DACL_SECURITY_INFORMATION;

    use crate::trace::EngineTrace;

    /// The access list of `path` in SDDL, for example `D:P(A;OICI;FA;;;S-1-5-21-…)`.
    fn dacl(path: &Path) -> String {
        unsafe {
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            let error = GetNamedSecurityInfoW(
                &HSTRING::from(path),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                &mut descriptor,
            );
            assert!(error.is_ok(), "GetNamedSecurityInfoW: {error:?}");
            let sddl = dacl_text(descriptor);
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            sddl
        }
    }

    /// `sddl` as Windows writes it back. Windows writes some accounts by a short name,
    /// such as `LA` for the built-in Administrator that CI runs as, not by their SID.
    fn written_by_windows(sddl: &str) -> String {
        unsafe {
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .unwrap();
            let text = dacl_text(descriptor);
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            text
        }
    }

    /// The access list of `descriptor` in SDDL.
    unsafe fn dacl_text(descriptor: PSECURITY_DESCRIPTOR) -> String {
        unsafe {
            let mut text = PWSTR::null();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
            .unwrap();
            let sddl = text.to_string().unwrap();
            let _ = LocalFree(Some(HLOCAL(text.0 as *mut _)));
            sddl
        }
    }

    #[test]
    fn export_writes_only_the_chosen_parts_into_a_private_folder() {
        let mut store = TraceStore::new(5);
        let chosen = store.push(
            "10:00:00".into(),
            Some(EngineTrace {
                final_text: "Hello there".into(),
                audio: Some(vec![0; 16]),
                ..EngineTrace::default()
            }),
        );
        let other = store.push(
            "10:01:00".into(),
            Some(EngineTrace {
                final_text: "Other secret".into(),
                audio: Some(vec![0; 16]),
                ..EngineTrace::default()
            }),
        );
        let folder =
            std::env::temp_dir().join(format!("livetyper-export-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);

        write_export(&store, &[chosen], ExportOptions::default(), &folder).unwrap();
        // Only this user, and not inherited from the parent: like mode 0700 and 0600 on Linux.
        let sid = current_user_sid().unwrap();
        let only_me = written_by_windows(&format!("D:P(A;OICI;FA;;;{sid})"));
        assert_eq!(dacl(&folder), only_me);
        // The user as Windows writes it: the SID, or a short name such as `LA`.
        let me = only_me.trim_end_matches(')').rsplit(";;;").next().unwrap();
        let text_file = folder.join("text-trace.txt");
        let file_dacl = dacl(&text_file);
        assert!(
            file_dacl.contains(&format!(";;;{me})"))
                && !file_dacl.contains(";;;BA)")
                && !file_dacl.contains(";;;BU)"),
            "the file allows others: {file_dacl}"
        );
        let text = fs::read_to_string(&text_file).unwrap();
        assert!(text.contains("Aaaaa·aaaaa"));
        assert!(!text.contains("Hello") && !text.contains("Other") && !text.contains("secret"));
        assert!(!text.contains(&format!("Dictation {other} ")));
        // Audio stays out unless it is ticked.
        assert!(!folder.join(format!("dictation-{chosen}.wav")).exists());
        // An export never overwrites an existing folder.
        assert!(write_export(&store, &[chosen], ExportOptions::default(), &folder).is_err());
        fs::remove_dir_all(&folder).unwrap();

        let with_audio = ExportOptions {
            audio: true,
            ..ExportOptions::default()
        };
        write_export(&store, &[chosen], with_audio, &folder).unwrap();
        assert!(folder.join(format!("dictation-{chosen}.wav")).exists());
        assert!(!folder.join(format!("dictation-{other}.wav")).exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_list_shows_the_first_five_words() {
        assert_eq!(first_words("one two three"), "one two three");
        assert_eq!(first_words("a b c d e f"), "a b c d e\u{2026}");
    }
}
