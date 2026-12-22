use crate::i18n::Language;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};
const KEY_SELECT: u32 = NIN_SELECT | 1;
const CALLBACK: u32 = WM_APP + 41;
const HIDE: u32 = WM_APP + 42;
const ID: u32 = 1;
const OPEN: usize = 1;
const CLOSE: usize = 2;
const TUNNEL_UI: usize = 3;
const WORKSPACE: usize = 4;
const LOGS: usize = 5;
const CLASS: &str = "locMCP.Tray.1";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    pub close: bool,
    pub tunnel_ui: bool,
    pub workspace: bool,
    pub logs: bool,
}
impl Actions {
    fn request(&mut self, command: usize, tunnel_ui_available: bool) {
        match command {
            CLOSE => self.close = true,
            TUNNEL_UI if tunnel_ui_available => self.tunnel_ui = true,
            WORKSPACE => self.workspace = true,
            LOGS => self.logs = true,
            _ => {}
        }
    }
}
#[derive(Clone, Copy)]
struct State {
    main: HWND,
    helper: HWND,
    icon: HICON,
    taskbar_created: u32,
    registered: bool,
    version4: bool,
    language: Language,
    actions: Actions,
    tunnel_ui_available: bool,
}
thread_local! {static STATE:Cell<Option<State>>=const{Cell::new(None)};}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn data(s: State) -> NOTIFYICONDATAW {
    let mut n: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    n.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = s.helper;
    n.uID = ID;
    n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    n.uCallbackMessage = CALLBACK;
    n.hIcon = s.icon;
    for (a, b) in n.szTip.iter_mut().zip("locMCP".encode_utf16()) {
        *a = b;
    }
    n
}
fn register(mut s: State) -> State {
    let mut n = data(s);
    s.registered = unsafe { Shell_NotifyIconW(NIM_ADD, &n) } != 0;
    s.version4 = false;
    if s.registered {
        n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        s.version4 = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &n) } != 0;
    }
    s
}
fn show(s: State) {
    unsafe {
        if IsWindow(s.main) != 0 {
            ShowWindow(
                s.main,
                if IsIconic(s.main) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(s.main);
        }
    }
}
pub fn open_folder(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_dir() {
        return false;
    }
    let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            wide("open").as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}
fn create_menu(language: Language, available: bool) -> Option<HMENU> {
    unsafe {
        let m = CreatePopupMenu();
        if m.is_null() {
            return None;
        }
        let open = wide(language.text("Open"));
        let close = wide(language.text("Close app"));
        let tunnel = wide(language.text("Open Tunnel UI"));
        let workspace = wide(language.text("Workspace"));
        let logs = wide(language.text("Open logs"));
        if AppendMenuW(m, MF_STRING, OPEN, open.as_ptr()) == 0
            || AppendMenuW(
                m,
                MF_STRING | if available { 0 } else { MF_GRAYED },
                TUNNEL_UI,
                tunnel.as_ptr(),
            ) == 0
            || AppendMenuW(m, MF_STRING, WORKSPACE, workspace.as_ptr()) == 0
            || AppendMenuW(m, MF_STRING, LOGS, logs.as_ptr()) == 0
            || AppendMenuW(m, MF_SEPARATOR, 0, ptr::null()) == 0
            || AppendMenuW(m, MF_STRING, CLOSE, close.as_ptr()) == 0
        {
            DestroyMenu(m);
            return None;
        }
        SetMenuDefaultItem(m, OPEN as u32, 0);
        Some(m)
    }
}
fn menu(s: State) {
    let Some(m) = create_menu(s.language, s.tunnel_ui_available) else {
        return;
    };
    unsafe {
        let mut p: POINT = std::mem::zeroed();
        GetCursorPos(&mut p);
        SetForegroundWindow(s.helper);
        let command = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            p.x,
            p.y,
            0,
            s.helper,
            ptr::null(),
        );
        DestroyMenu(m);
        PostMessageW(s.helper, WM_NULL, 0, 0);
        let command = command as usize;
        if matches!(command, OPEN | CLOSE) {
            show(s);
        }
        if matches!(command, CLOSE | TUNNEL_UI | WORKSPACE | LOGS) {
            STATE.with(|slot| {
                if let Some(mut current) = slot.get() {
                    current
                        .actions
                        .request(command, current.tunnel_ui_available);
                    slot.set(Some(current));
                }
            });
        }
    }
}
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(s) = STATE.with(Cell::get).filter(|s| s.helper == hwnd) {
        if msg == s.taskbar_created && msg != 0 {
            let s = register(s);
            STATE.with(|slot| slot.set(Some(s)));
            if !s.registered {
                show(s);
            }
            return 0;
        }
        match msg {
            HIDE => {
                if s.registered {
                    unsafe {
                        ShowWindow(s.main, SW_HIDE);
                    }
                } else {
                    show(s);
                }
                return 0;
            }
            CALLBACK => {
                let event = if s.version4 {
                    (l as u32) & 0xffff
                } else {
                    l as u32
                };
                if event == WM_LBUTTONUP
                    || event == WM_LBUTTONDBLCLK
                    || event == NIN_SELECT
                    || event == KEY_SELECT
                {
                    show(s);
                } else if (s.version4 && event == WM_CONTEXTMENU)
                    || (!s.version4 && event == WM_RBUTTONUP)
                {
                    menu(s);
                }
                return 0;
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
pub struct Tray {
    helper: HWND,
    instance: HINSTANCE,
}
impl Tray {
    pub fn new(
        window: &gpui::Window,
        language: Language,
        app_icon: Option<HICON>,
    ) -> Result<Self, String> {
        let handle = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return Err("Windows tray requires a Win32 window".into());
        };
        let main = raw.hwnd.get() as HWND;
        if STATE.with(|s| s.get().is_some()) {
            return Err("Tray already initialized".into());
        }
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let class = wide(CLASS);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            if RegisterClassW(&wc) == 0 {
                return Err(format!(
                    "Register tray window: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let helper = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            if helper.is_null() {
                UnregisterClassW(class.as_ptr(), instance);
                return Err("Could not create tray window".into());
            }
            let mut icon = app_icon
                .unwrap_or_else(|| SendMessageW(main, WM_GETICON, ICON_SMALL as usize, 0) as HICON);
            if icon.is_null() {
                icon = GetClassLongPtrW(main, GCLP_HICONSM) as HICON;
            }
            if icon.is_null() {
                icon = LoadIconW(ptr::null_mut(), IDI_APPLICATION);
            }
            let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            let state = register(State {
                main,
                helper,
                icon,
                taskbar_created,
                registered: false,
                version4: false,
                language,
                actions: Actions::default(),
                tunnel_ui_available: false,
            });
            STATE.with(|s| s.set(Some(state)));
            let tray = Self { helper, instance };
            if !state.registered {
                return Err(
                    "Windows notification area unavailable; X will close safely instead".into(),
                );
            }
            Ok(tray)
        }
    }
    pub fn hide(&self) -> bool {
        STATE.with(|s| {
            s.get()
                .is_some_and(|s| s.helper == self.helper && s.registered)
        }) && unsafe { PostMessageW(self.helper, HIDE, 0, 0) } != 0
    }
    pub fn show(&self) {
        if let Some(s) = STATE.with(Cell::get).filter(|s| s.helper == self.helper) {
            show(s);
        }
    }
    pub fn take_actions(&self, language: Language, available: bool) -> Actions {
        STATE.with(|slot| {
            let Some(mut s) = slot.get().filter(|s| s.helper == self.helper) else {
                return Actions::default();
            };
            let actions = std::mem::take(&mut s.actions);
            s.tunnel_ui_available = available;
            s.language = language;
            slot.set(Some(s));
            actions
        })
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        let state = STATE.with(|slot| slot.take());
        if let Some(s) = state.filter(|s| s.helper == self.helper) {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data(s));
            }
        }
        unsafe {
            DestroyWindow(self.helper);
            UnregisterClassW(wide(CLASS).as_ptr(), self.instance);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_tray_menu_labels_order_and_disabled_state() {
        for language in Language::ALL {
            for available in [false, true] {
                let menu = create_menu(language, available).expect("Create native popup");
                unsafe {
                    let (workspace, logs) = match language {
                        Language::English => ("Workspace", "Open logs"),
                        Language::Russian => ("Рабочая папка", "Открыть логи"),
                    };
                    for (item, id, label) in [
                        (0, OPEN, language.text("Open")),
                        (1, TUNNEL_UI, language.text("Open Tunnel UI")),
                        (2, WORKSPACE, workspace),
                        (3, LOGS, logs),
                        (5, CLOSE, language.text("Close app")),
                    ] {
                        assert_eq!(GetMenuItemID(menu, item), id as u32);
                        let mut buf = [0u16; 128];
                        let n = GetMenuStringW(
                            menu,
                            id as u32,
                            buf.as_mut_ptr(),
                            buf.len() as i32,
                            MF_BYCOMMAND,
                        );
                        assert!(n > 0);
                        assert_eq!(String::from_utf16_lossy(&buf[..n as usize]), label);
                    }
                    assert_eq!(GetMenuItemCount(menu), 6);
                    for id in [WORKSPACE, LOGS] {
                        let flags = GetMenuState(menu, id as u32, MF_BYCOMMAND);
                        assert_ne!(flags, u32::MAX);
                        assert_eq!(flags & (MF_DISABLED | MF_GRAYED), 0);
                    }
                    let flags = GetMenuState(menu, TUNNEL_UI as u32, MF_BYCOMMAND);
                    assert_ne!(flags, u32::MAX);
                    assert_eq!(flags & (MF_DISABLED | MF_GRAYED) != 0, !available);
                    DestroyMenu(menu);
                }
            }
        }
    }

    #[test]
    fn folder_commands_are_independent_of_tunnel() {
        let mut actions = Actions::default();
        for command in [TUNNEL_UI, WORKSPACE, LOGS] {
            actions.request(command, false);
        }
        assert_eq!(
            std::mem::take(&mut actions),
            Actions {
                workspace: true,
                logs: true,
                ..Actions::default()
            }
        );
        assert_eq!(actions, Actions::default());
        actions.request(TUNNEL_UI, true);
        actions.request(CLOSE, true);
        assert_eq!(
            actions,
            Actions {
                close: true,
                tunnel_ui: true,
                ..Actions::default()
            }
        );
    }
}
