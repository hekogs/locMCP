use std::{
    ptr::{null, null_mut},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::{
    Input::{KeyboardAndMouse::*, *},
    WindowsAndMessaging::*,
};

const BUSY: &str = "USER_MOUSE_ACTIVE: foreground pointer paused. This step needs the shared mouse. Wait for the user to finish, then observe again before retrying. Background work can continue.";
const IDLE: Duration = Duration::from_millis(1200);
static MOTION: Mutex<Option<Instant>> = Mutex::new(None);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static WATCH: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static HELD: Mutex<Vec<INPUT>> = Mutex::new(Vec::new());
fn busy(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) < IDLE)
}
pub(crate) fn moving() -> bool {
    busy(
        *MOTION.lock().unwrap_or_else(|e| e.into_inner()),
        Instant::now(),
    )
}
fn watch(epoch: u64, ready: std::sync::mpsc::SyncSender<bool>) {
    unsafe {
        let class: Vec<_> = "STATIC\0".encode_utf16().collect();
        let h = CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        if h.is_null() {
            return;
        }
        let mut devices = [RAWINPUTDEVICE::default(); 64];
        let mut count = devices.len() as u32;
        let size = size_of::<RAWINPUTDEVICE>() as u32;
        let used = GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size);
        let mut mouse = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: h,
        };
        if used as usize > devices.len()
            || devices[..used as usize]
                .iter()
                .any(|d| d.usUsagePage == 1 && d.usUsage == 2)
            || RegisterRawInputDevices(&mouse, 1, size) == 0
        {
            DestroyWindow(h);
            return;
        }
        let _ = ready.send(true);
        let mut m = MSG::default();
        while EPOCH.load(SeqCst) == epoch {
            while PeekMessageW(&mut m, h, 0, 0, PM_REMOVE) != 0 {
                if m.message == WM_INPUT {
                    let mut raw = RAWINPUT::default();
                    let mut len = size_of::<RAWINPUT>() as u32;
                    let n = GetRawInputData(
                        m.lParam as HRAWINPUT,
                        RID_INPUT,
                        (&mut raw as *mut RAWINPUT).cast(),
                        &mut len,
                        size_of::<RAWINPUTHEADER>() as u32,
                    );
                    if n != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE {
                        let r = raw.data.mouse;
                        if r.lLastX != 0 || r.lLastY != 0 {
                            *MOTION.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(Instant::now());
                        }
                    }
                }
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        mouse.dwFlags = RIDEV_REMOVE;
        mouse.hwndTarget = null_mut();
        RegisterRawInputDevices(&mouse, 1, size);
        DestroyWindow(h);
    }
}
pub(crate) fn start() -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let mut slot = WATCH.lock().map_err(|_| "Mouse monitor unavailable")?;
    if slot.as_ref().is_some_and(|t| !t.is_finished()) {
        return Ok(());
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let epoch = EPOCH.load(SeqCst);
    *slot = Some(
        std::thread::Builder::new()
            .name("locmcp-pointer".into())
            .spawn(move || watch(epoch, tx))
            .map_err(|e| e.to_string())?,
    );
    if rx.recv_timeout(Duration::from_secs(1)).is_ok() {
        Ok(())
    } else {
        Err("Cannot monitor physical mouse movement. Use a background action.".into())
    }
}
pub(crate) fn check() -> Result<(), String> {
    start()?;
    if moving() { Err(BUSY.into()) } else { Ok(()) }
}
fn track(held: &mut Vec<INPUT>, events: &[INPUT]) {
    for event in events {
        unsafe {
            let mut up = *event;
            let released = match event.r#type {
                INPUT_KEYBOARD => {
                    let k = event.Anonymous.ki;
                    up.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP;
                    held.retain(|x| {
                        x.r#type != INPUT_KEYBOARD
                            || x.Anonymous.ki.wVk != k.wVk
                            || x.Anonymous.ki.wScan != k.wScan
                    });
                    k.dwFlags & KEYEVENTF_KEYUP != 0
                }
                INPUT_MOUSE => {
                    let flags = event.Anonymous.mi.dwFlags;
                    let pair = match flags {
                        MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_LEFTUP => MOUSEEVENTF_LEFTUP,
                        MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_RIGHTUP => MOUSEEVENTF_RIGHTUP,
                        MOUSEEVENTF_MIDDLEDOWN | MOUSEEVENTF_MIDDLEUP => MOUSEEVENTF_MIDDLEUP,
                        _ => continue,
                    };
                    up.Anonymous.mi.dwFlags = pair;
                    held.retain(|x| x.r#type != INPUT_MOUSE || x.Anonymous.mi.dwFlags != pair);
                    flags == pair
                }
                _ => continue,
            };
            if !released {
                held.push(up)
            }
        }
    }
}
fn release(held: &mut Vec<INPUT>) {
    while let Some(up) = held.last() {
        if unsafe { SendInput(1, up, size_of::<INPUT>() as i32) } != 1 {
            break;
        }
        held.pop();
    }
}
pub(crate) fn send(events: &[INPUT]) -> usize {
    send_current(events, generation())
}
pub(crate) fn send_current(events: &[INPUT], expected: u64) -> usize {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if generation() != expected {
        return 0;
    }
    let n = unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    } as usize;
    track(&mut held, &events[..n]);
    if n != events.len() {
        release(&mut held)
    }
    n
}
pub(crate) fn owned_released() -> bool {
    HELD.lock().is_ok_and(|h| h.is_empty())
}
pub(crate) fn release_owned() {
    release(&mut HELD.lock().unwrap_or_else(|e| e.into_inner()));
}
static CANCEL: AtomicU64 = AtomicU64::new(0);
pub(crate) fn generation() -> u64 {
    CANCEL.load(SeqCst)
}
pub(crate) fn cancel() {
    CANCEL.fetch_add(1, SeqCst);
    release_owned();
}
pub(crate) fn stop() {
    cancel();
    let mut slot = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    EPOCH.fetch_add(1, SeqCst);
    if let Some(t) = slot.take() {
        let _ = t.join();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn motion_timeout_and_owned_releases() {
        let t = Instant::now();
        assert!(!busy(None, t));
        assert!(busy(Some(t), t));
        assert!(!busy(Some(t), t + IDLE));
        let mut held = vec![];
        let key = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_SHIFT,
                    ..Default::default()
                },
            },
        };
        let mouse = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: MOUSEEVENTF_LEFTDOWN,
                    ..Default::default()
                },
            },
        };
        track(&mut held, &[key, mouse]);
        assert_eq!(held.len(), 2);
        let ups = held.clone();
        unsafe {
            assert_eq!(ups[1].Anonymous.mi.dwFlags, MOUSEEVENTF_LEFTUP);
            assert_eq!(ups[0].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
        }
        track(&mut held, &ups);
        assert!(held.is_empty());
    }
}
