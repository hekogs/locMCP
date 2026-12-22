#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
fn main() {
    use std::{
        ptr::null_mut,
        sync::atomic::{AtomicIsize, Ordering},
    };
    use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
    static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if msg == WM_COMMAND && matches!(w & 0xffff, 1 | 2) && l != 0 {
                let title = if w & 0xffff == 1 {
                    "Fixture invoked\0"
                } else {
                    "Fixture second invoked\0"
                }
                .encode_utf16()
                .collect::<Vec<_>>();
                SetWindowTextW(l as HWND, title.as_ptr());
                return 0;
            }
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
            let old = ORIGINAL.load(Ordering::Acquire);
            if old != 0 {
                CallWindowProcW(
                    Some(std::mem::transmute::<
                        isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(old)),
                    hwnd,
                    msg,
                    w,
                    l,
                )
            } else {
                DefWindowProcW(hwnd, msg, w, l)
            }
        }
    }
    let class = "STATIC\0".encode_utf16().collect::<Vec<_>>();
    let title = "locMCP private desktop fixture\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            20,
            20,
            320,
            180,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        if hwnd.is_null() {
            std::process::exit(1);
        }
        ORIGINAL.store(
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as *const () as isize),
            Ordering::Release,
        );
        let button = "BUTTON\0".encode_utf16().collect::<Vec<_>>();
        let text = "Fixture invoke\0".encode_utf16().collect::<Vec<_>>();
        if CreateWindowExW(
            0,
            button.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            20,
            20,
            180,
            40,
            hwnd,
            1usize as HMENU,
            null_mut(),
            null_mut(),
        )
        .is_null()
        {
            std::process::exit(2);
        }
        let text = "Fixture second\0".encode_utf16().collect::<Vec<_>>();
        if CreateWindowExW(
            0,
            button.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            20,
            70,
            180,
            40,
            hwnd,
            2usize as HMENU,
            null_mut(),
            null_mut(),
        )
        .is_null()
        {
            std::process::exit(3);
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
#[cfg(not(windows))]
fn main() {}
