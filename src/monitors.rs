#![cfg(windows)]
use serde::Serialize;
use windows_sys::Win32::{
    Foundation::{LPARAM, RECT},
    Graphics::Gdi::*,
};
#[derive(Debug, Serialize)]
pub struct Monitor {
    pub monitor_id: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
    pub work_area: [i32; 4],
}
pub fn list() -> Result<Vec<Monitor>, String> {
    unsafe extern "system" fn visit(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        unsafe {
            let out = &mut *(data as *mut Vec<Monitor>);
            if out.len() >= 32 {
                return 0;
            }
            let mut device: MONITORINFOEXW = std::mem::zeroed();
            let info = &mut device.monitorInfo;
            info.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(m, info) == 0 {
                return 0;
            }
            let r = info.rcMonitor;
            let w = info.rcWork;
            let len = device
                .szDevice
                .iter()
                .position(|&v| v == 0)
                .unwrap_or(device.szDevice.len());
            let name = String::from_utf16_lossy(&device.szDevice[..len]);
            out.push(Monitor {
                monitor_id: format!("{name}@{},{},{},{}", r.left, r.top, r.right, r.bottom),
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
                primary: info.dwFlags & 1 != 0,
                work_area: [w.left, w.top, w.right, w.bottom],
            });
            1
        }
    }
    let mut out = Vec::new();
    if unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(visit),
            (&mut out as *mut Vec<Monitor>) as isize,
        )
    } == 0
    {
        return Err("Monitor enumeration failed or limit exceeded".into());
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    #[test]
    fn monitor_dimensions() {
        let m = super::list().unwrap();
        assert!(!m.is_empty());
        assert!(m.iter().all(|m| m.width > 0 && m.height > 0));
    }
}
