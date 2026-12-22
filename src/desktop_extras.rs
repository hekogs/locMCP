use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::{
    Foundation::CloseHandle, System::Threading::*, UI::Input::KeyboardAndMouse::*,
};

#[derive(Default)]
pub(crate) struct Permissions {
    pub monitor: AtomicU64,
    extra: [std::sync::Arc<AtomicU64>; 5],
    pub shell: AtomicU64,
}
impl Permissions {
    pub fn set(&self, monitor: bool, shell: bool) {
        for (slot, enabled) in [(&self.monitor, monitor), (&self.shell, shell)] {
            slot.update(Ordering::AcqRel, Ordering::Acquire, |old| {
                if old & 1 == u64::from(enabled) {
                    old
                } else {
                    old.wrapping_add(1)
                }
            });
        }
    }
    pub(crate) fn apply_profile(&self, mode: crate::policy::Mode) {
        use DesktopPermission::*;
        let control = mode.can_control();
        let unlock = mode == crate::policy::Mode::Unlock;
        self.set(control, unlock);
        self.set_extra(Pointer, control);
        for permission in [Shortcuts, Drag, Close, Discover] {
            self.set_extra(permission, unlock);
        }
    }
    pub(crate) fn current(&self) -> (bool, bool) {
        (
            self.monitor.load(Ordering::Acquire) & 1 == 1,
            self.shell.load(Ordering::Acquire) & 1 == 1,
        )
    }
}

pub(crate) fn application(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]);
        std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

pub(crate) fn apps(windows: impl Iterator<Item = (u32, Value)>) -> Value {
    let mut by_pid = std::collections::BTreeMap::<u32, Vec<Value>>::new();
    for (pid, window) in windows {
        by_pid.entry(pid).or_default().push(window);
    }
    let apps = by_pid
        .into_iter()
        .map(|(pid, windows)| json!({"pid":pid,"application":application(pid),"windows":windows}))
        .collect::<Vec<_>>();
    json!({"apps":apps,"scope":"visible_windows"})
}

fn shortcut(surface: &str) -> Result<Option<u16>, String> {
    match surface {
        "start" => Ok(None),
        "search" => Ok(Some(VK_S)),
        "settings" => Ok(Some(VK_I)),
        "quick_settings" | "action_center" => Ok(Some(VK_A)),
        "notifications" => Ok(Some(VK_N)),
        "taskbar" => Ok(Some(VK_T)),
        "system_tray" => Ok(Some(VK_B)),
        _ => Err("Unsupported Windows surface".into()),
    }
}
pub(crate) fn open(surface: &str, active: impl Fn() -> bool) -> Result<Value, String> {
    let key = shortcut(surface)?;
    let event = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let mut input = vec![event(VK_LWIN, 0)];
    if let Some(vk) = key {
        input.extend([event(vk, 0), event(vk, KEYEVENTF_KEYUP)]);
    }
    input.push(event(VK_LWIN, KEYEVENTF_KEYUP));
    unsafe {
        if (1..=254).any(|k| GetAsyncKeyState(k) < 0) {
            return Err("USER_INPUT_ACTIVE".into());
        }
        if !active() {
            return Err("Desktop permission revoked".into());
        }
        let _invalid = crate::agent_bridge::InvalidateOnDrop(true);
        let size = std::mem::size_of::<INPUT>() as i32;
        let n = SendInput(input.len() as u32, input.as_ptr(), size) as usize;
        if n != input.len() {
            if n > 0 {
                let remain = if n == 2 {
                    &input[2..]
                } else {
                    &input[input.len() - 1..]
                };
                SendInput(remain.len() as u32, remain.as_ptr(), size);
            }
            return Err("System shortcut incomplete. Inspect the desktop before retrying.".into());
        }
    }
    Ok(
        json!({"surface":surface,"requested":true,"verified":false,"next":"Inspect the desktop. Windows shortcuts may focus or toggle a panel."}),
    )
}

#[test]
fn explicit_grants_and_fixed_shortcuts() {
    let p = Permissions::default();
    assert_eq!(p.current(), (false, false));
    p.set(true, false);
    let old = p.monitor.load(Ordering::Acquire);
    p.set(false, false);
    p.set(true, false);
    assert_ne!(p.monitor.load(Ordering::Acquire), old);
    assert_eq!(p.current(), (true, false));
    assert!(shortcut("run").is_err());
    assert_eq!(shortcut("start").unwrap(), None);
    assert_eq!(shortcut("system_tray").unwrap(), Some(VK_B));
}

#[derive(Clone, Copy)]
pub enum DesktopPermission {
    Pointer,
    Shortcuts,
    Drag,
    Close,
    Discover,
}

#[derive(Clone)]
pub(crate) struct Ticket(std::sync::Arc<AtomicU64>, u64);
impl Ticket {
    pub(crate) fn active(&self) -> bool {
        self.1 & 1 != 0 && self.0.load(Ordering::Acquire) == self.1
    }
}
impl Permissions {
    pub(crate) fn ticket(&self, permission: DesktopPermission) -> Ticket {
        let counter = &self.extra[permission as usize];
        Ticket(counter.clone(), counter.load(Ordering::Acquire))
    }
    pub(crate) fn set_extra(&self, permission: DesktopPermission, on: bool) {
        self.extra[permission as usize].update(Ordering::AcqRel, Ordering::Acquire, |old| {
            if (old & 1 != 0) == on {
                old
            } else {
                old.wrapping_add(1)
            }
        });
    }
    pub(crate) fn reset(&self) {
        self.set(false, false);
        for flag in &self.extra {
            flag.update(Ordering::AcqRel, Ordering::Acquire, |old| {
                old.wrapping_add(old & 1)
            });
        }
    }
    pub(crate) fn status(&self, desktop: bool) -> Value {
        use DesktopPermission::*;
        let on = |p| desktop && self.ticket(p).active();
        json!({"global_pointer":on(Pointer),"extended_shortcuts":on(Shortcuts),
        "cross_window_drag":on(Drag),"external_close":on(Close),"desktop_surfaces":on(Discover)})
    }
}

use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

pub(crate) fn class_name(hwnd: HWND) -> String {
    let mut buf = [0; 256];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
fn panel_kind(class: &str, app: &str, owned: bool, popup: bool) -> Option<&'static str> {
    Some(match class {
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => "taskbar",
        "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" => "system_tray",
        "#32768" => "menu",
        "#32770" => "dialog",
        "tooltips_class32" => "tooltip",
        "ComboLBox" => "list",
        "Progman" | "WorkerW" => "desktop",
        _ if app == "startmenuexperiencehost.exe" => "start",
        _ if matches!(app, "searchhost.exe" | "searchapp.exe") => "search",
        _ if matches!(
            app,
            "shellexperiencehost.exe" | "sihost.exe" | "shellhost.exe" | "textinputhost.exe"
        ) =>
        {
            "system_panel"
        }
        _ if owned => "owned_popup",
        _ if popup => "popup",
        _ => return None,
    })
}
pub(crate) fn discover() -> Result<Value, String> {
    struct Scan {
        items: Vec<Value>,
        truncated: bool,
    }
    unsafe extern "system" fn collect(hwnd: HWND, data: isize) -> i32 {
        unsafe {
            let scan = &mut *(data as *mut Scan);
            if scan.items.len() >= 128 {
                scan.truncated = true;
                return 0;
            }
            let mut pid = 0;
            if IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || pid == std::process::id()
            {
                return 1;
            }
            let class = class_name(hwnd);
            let app = application(pid).unwrap_or_default().to_ascii_lowercase();
            let owned = !GetWindow(hwnd, GW_OWNER).is_null();
            let popup = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_POPUP != 0;
            let Some(kind) = panel_kind(&class, &app, owned, popup) else {
                return 1;
            };
            let mut r = Default::default();
            if GetWindowRect(hwnd, &mut r) == 0 || r.right <= r.left || r.bottom <= r.top {
                return 1;
            }
            let mut buf = [0; 256];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            scan.items.push(
                json!({"kind":kind,"pid":pid,"class":class,"title":title,"owned":owned,
                "foreground":hwnd==GetForegroundWindow(),"bounds":[r.left,r.top,r.right,r.bottom]}),
            );
            1
        }
    }
    let mut scan = Scan {
        items: Vec::new(),
        truncated: false,
    };
    if unsafe { EnumWindows(Some(collect), (&raw mut scan) as isize) } == 0 && !scan.truncated {
        return Err("Desktop enumeration failed".into());
    }
    Ok(json!({"scope":"desktop","surfaces":scan.items,"complete":!scan.truncated}))
}

fn main_window(hwnd: HWND) -> bool {
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER);
        owner.is_null() || IsWindowVisible(owner) == 0
    }
}
pub(crate) fn external_close(
    anchor: crate::desktop::Target,
    authorized: impl Fn() -> bool,
) -> Result<Value, String> {
    let pid = anchor.identity.pid;
    let app = application(pid)
        .ok_or("Cannot identify application")?
        .to_ascii_lowercase();
    if !anchor.has_process_identity()
        || pid <= 4
        || pid == std::process::id()
        || matches!(
            app.as_str(),
            "explorer.exe"
                | "locmcp.exe"
                | "consent.exe"
                | "winlogon.exe"
                | "logonui.exe"
                | "credentialuibroker.exe"
                | "shellexperiencehost.exe"
                | "startmenuexperiencehost.exe"
                | "taskmgr.exe"
                | "applicationframehost.exe"
        )
    {
        return Err("Not an eligible desktop application".into());
    }
    let targets: Vec<_> = crate::desktop::targets()
        .into_iter()
        .filter(|t| anchor.same_process(t) && main_window(t.identity.handle as HWND))
        .collect();
    if targets.is_empty() || targets.len() > 32 || anchor.current().is_none() {
        return Err("Refresh agent_apps before closing".into());
    }
    let mut requested = 0;
    let _guard = crate::agent_bridge::InvalidateOnDrop(true);
    for t in &targets {
        let hwnd = t.identity.handle as HWND;
        if t.current().is_none() || unsafe { IsWindowEnabled(hwnd) == 0 } || !main_window(hwnd) {
            continue;
        }
        if !authorized() {
            return Err("Permission revoked. Check application state before retrying.".into());
        }
        requested += usize::from(unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0);
    }
    if requested == 0 {
        return Err("WM_CLOSE not delivered. Check for a modal dialog.".into());
    }
    Ok(
        json!({"pid":pid,"requested_windows":requested,"eligible_windows":targets.len(),"verified":false,
        "next":"Check agent_apps and any save prompts. No forced termination."}),
    )
}
#[test]
fn temporary_rights_and_dialog_types() {
    use DesktopPermission::*;
    let p = Permissions::default();
    for perm in [Pointer, Shortcuts, Drag, Close, Discover] {
        assert!(!p.ticket(perm).active());
        p.set_extra(perm, true);
        let t = p.ticket(perm);
        assert!(t.active());
        p.reset();
        p.set_extra(perm, true);
        assert!(!t.active());
    }
    assert_eq!(panel_kind("#32770", "", false, true), Some("dialog"));
    assert_eq!(
        panel_kind("Shell_TrayWnd", "", false, true),
        Some("taskbar")
    );
    assert_eq!(panel_kind("ordinary", "", false, false), None);
}
