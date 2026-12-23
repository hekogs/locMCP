#![allow(non_snake_case)]
use super::{Control, Motion, Result, Ticket, chord};
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::Input::KeyboardAndMouse::*,
};
fn inject(input: &[INPUT]) -> usize {
    unsafe {
        SendInput(
            input.len() as u32,
            input.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}
fn mouse_ready() -> Result<()> {
    Ok(())
}
mod events {
    include!("events.rs");
}
use events::{pointer, send_keys};
use mock_hit as hit;
use mock_hit as target;
fn point(args: &Value, x: &str, y: &str) -> Result<POINT> {
    Ok(POINT {
        x: args[x].as_i64().unwrap() as i32,
        y: args[y].as_i64().unwrap() as i32,
    })
}
use std::sync::Mutex;
static EVENTS: Mutex<Vec<(u32, u32, i32)>> = Mutex::new(Vec::new());
static POS: Mutex<(i32, i32)> = Mutex::new((0, 0));
static DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
use std::sync::atomic::Ordering::SeqCst;
pub(super) unsafe fn SendInput(n: u32, p: *const INPUT, _: i32) -> u32 {
    for e in unsafe { std::slice::from_raw_parts(p, n as usize) } {
        if e.r#type == INPUT_MOUSE {
            let m = unsafe { e.Anonymous.mi };
            if m.dwFlags == MOUSEEVENTF_LEFTDOWN {
                DOWN.store(true, SeqCst)
            }
            if m.dwFlags == MOUSEEVENTF_LEFTUP {
                DOWN.store(false, SeqCst)
            }
            EVENTS
                .lock()
                .unwrap()
                .push((e.r#type, m.dwFlags, m.mouseData as i32));
        } else {
            let k = unsafe { e.Anonymous.ki };
            EVENTS
                .lock()
                .unwrap()
                .push((e.r#type, k.dwFlags, k.wVk as i32));
        }
    }
    n
}
pub(super) unsafe fn GetAsyncKeyState(k: i32) -> i16 {
    if k == VK_LBUTTON as i32 && DOWN.load(SeqCst) {
        -1
    } else {
        0
    }
}
pub(super) unsafe fn GetCursorPos(p: &mut POINT) -> i32 {
    (p.x, p.y) = *POS.lock().unwrap();
    1
}
pub(super) unsafe fn SetCursorPos(x: i32, y: i32) -> i32 {
    *POS.lock().unwrap() = (x, y);
    1
}
pub(super) unsafe fn GetForegroundWindow() -> HWND {
    1usize as HWND
}
pub(super) fn mock_hit(p: POINT) -> Result<(HWND, u32)> {
    if p.x < 100 {
        Ok((1usize as HWND, 32))
    } else {
        Ok((2usize as HWND, 64))
    }
}
#[test]
fn desktop_input_simulation() {
    let p = crate::desktop_extras::Permissions::default();
    p.set_extra(crate::DesktopPermission::Shortcuts, true);
    let t = p.ticket(crate::DesktopPermission::Shortcuts);
    let keys = chord("Ctrl+Alt+Shift+F24", true).unwrap();
    send_keys(&keys, &t, 1usize as HWND).unwrap();
    let events = || std::mem::take(&mut *EVENTS.lock().unwrap());
    let s = events();
    assert_eq!(s.len(), 8);
    for i in 0..4 {
        assert_eq!(s[i].2, s[7 - i].2);
        assert_eq!(s[7 - i].1, KEYEVENTF_KEYUP)
    }
    p.reset();
    assert!(send_keys(&keys, &t, 1usize as HWND).is_err());
    let c = Control::default();
    let mut a = json!({"scope":"desktop","coordinate_space":"screen","x":160,"y":40});
    for (name, n) in [
        ("point_click", 2),
        ("point_right_click", 2),
        ("point_double_click", 4),
        ("point_hover", 0),
    ] {
        a["action"] = json!(name);
        pointer(&a, &c, || true).unwrap();
        assert_eq!(events().len(), n);
    }
    a["action"] = json!("point_wheel");
    a["delta"] = json!(-240);
    pointer(&a, &c, || true).unwrap();
    assert_eq!(events(), [(INPUT_MOUSE, MOUSEEVENTF_WHEEL, -240)]);
    let drag = json!({"scope":"desktop","coordinate_space":"screen","action":"drag_to","from_x":25,"from_y":40,"x":160,"y":40});
    pointer(&drag, &c, || true).unwrap();
    assert_eq!(*POS.lock().unwrap(), (160, 40));
    assert_eq!(
        events(),
        [
            (INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, 0),
            (INPUT_MOUSE, MOUSEEVENTF_LEFTUP, 0)
        ]
    );
    let n = std::cell::Cell::new(0);
    assert!(
        pointer(&drag, &c, || {
            n.set(n.get() + 1);
            n.get() < 8
        })
        .is_err()
    );
    assert_eq!(events().last().unwrap().1, MOUSEEVENTF_LEFTUP);
    assert!(!DOWN.load(SeqCst));
}
