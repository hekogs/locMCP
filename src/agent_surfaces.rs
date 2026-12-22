use super::{Session, allowed, element_bounds, element_state, name, role_name};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

const MAX_ITEMS: usize = 64;
const MAX_VISITS: usize = 200;
const BUDGET: Duration = Duration::from_millis(350);

struct Owned {
    owner: HWND,
    pid: u32,
    items: Vec<Value>,
    complete: bool,
}

unsafe extern "system" fn visit(hwnd: HWND, arg: isize) -> i32 {
    unsafe {
        let scan = &mut *(arg as *mut Owned);
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid != scan.pid
            || IsWindowVisible(hwnd) == 0
            || GetWindow(hwnd, GW_OWNER) != scan.owner
        {
            return 1;
        }
        if scan.items.len() >= MAX_ITEMS {
            scan.complete = false;
            return 0;
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            scan.complete = false;
            return 1;
        }
        let class = String::from_utf16_lossy(&buf[..n as usize]);
        let kind = match class.as_str() {
            "#32768" => "menu",
            "#32770" => "dialog",
            "tooltips_class32" => "tooltip",
            "ComboLBox" => "list",
            _ => "popup",
        };
        let mut rect = Default::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            scan.complete = false;
            return 1;
        }
        scan.items
            .push(json!({"source":"owned_window","kind":kind,"class":class,
            "bounds":[rect.left,rect.top,rect.right,rect.bottom]}));
        1
    }
}

impl Session {
    pub(crate) fn surfaces(&self) -> super::Result<Value> {
        self.verify_window()?;
        let mut scan = Owned {
            owner: self.hwnd.0,
            pid: self.pid,
            items: Vec::new(),
            complete: true,
        };
        let start = Instant::now();
        unsafe {
            if EnumWindows(Some(visit), (&raw mut scan) as isize) == 0 {
                scan.complete = false;
            }
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let tid = GetWindowThreadProcessId(self.hwnd.0, std::ptr::null_mut());
            if tid != 0
                && GetGUIThreadInfo(tid, &mut info) != 0
                && info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
                && !info.hwndMenuOwner.is_null()
                && GetAncestor(info.hwndMenuOwner, GA_ROOT) == self.hwnd.0
                && !scan.items.iter().any(|v| v["kind"] == "menu")
            {
                if scan.items.len() < MAX_ITEMS {
                    scan.items
                        .push(json!({"source":"gui_thread","kind":"menu"}));
                } else {
                    scan.complete = false;
                }
            }
            let walker = self.walker()?;
            let mut todo = vec![(self.root.clone(), 0)];
            let mut visited = 0;
            while let Some((item, depth)) = todo.pop() {
                if visited >= MAX_VISITS
                    || start.elapsed() >= BUDGET
                    || scan.items.len() >= MAX_ITEMS
                {
                    scan.complete = false;
                    break;
                }
                visited += 1;
                if !allowed(&item) || item.CurrentProcessId().ok() != Some(self.pid as i32) {
                    continue;
                }
                if depth != 0 {
                    let Ok(kind) = item.CurrentControlType() else {
                        scan.complete = false;
                        continue;
                    };
                    let role = role_name(kind.0);
                    if matches!(
                        role,
                        "menu" | "menubar" | "toolbar" | "tooltip" | "window" | "pane" | "appbar"
                    ) && element_state(&item, "visible") == Some(true)
                    {
                        scan.items.push(json!({"source":"uia","kind":role,"name":name(&item),"bounds":element_bounds(&item)}));
                    }
                }
                let mut next = walker.GetFirstChildElement(&item).ok();
                while let Some(child) = next {
                    if depth >= 12
                        || visited + todo.len() >= MAX_VISITS
                        || start.elapsed() >= BUDGET
                    {
                        scan.complete = false;
                        break;
                    }
                    next = walker.GetNextSiblingElement(&child).ok();
                    todo.push((child, depth + 1));
                }
            }
        }
        self.verify_window()?;
        Ok(
            json!({"surfaces":scan.items,"complete":scan.complete,"scope":"window_and_direct_owned_popups"}),
        )
    }
}
