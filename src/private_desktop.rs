#![cfg(windows)]
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::IsProcessInJob, StationsAndDesktops::*, Threading::*},
    UI::WindowsAndMessaging::*,
};
pub struct OwnedWindow {
    pub hwnd: HWND,
    pub pid: u32,
    pub title: String,
}
pub struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
    shared: bool,
}
pub(crate) struct UnboundDesktop(Desktop);
unsafe impl Send for UnboundDesktop {}
impl UnboundDesktop {
    pub(crate) fn create() -> Result<Self, String> {
        Desktop::create().map(Self)
    }
    pub(crate) fn into_desktop(self) -> Desktop {
        self.0
    }
    pub(crate) fn name(&self) -> Vec<u16> {
        self.0.name()
    }
}
impl Desktop {
    pub fn create() -> Result<Self, String> {
        let name = format!("locMCP_{}", uuid::Uuid::new_v4().simple())
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let handle = unsafe {
            CreateDesktopW(
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                DESKTOP_CREATEWINDOW
                    | DESKTOP_READOBJECTS
                    | DESKTOP_WRITEOBJECTS
                    | DESKTOP_ENUMERATE,
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(format!(
                "CreateDesktop: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self {
            handle,
            name,
            shared: false,
        })
    }
    pub fn name_ptr(&mut self) -> *mut u16 {
        self.name.as_mut_ptr()
    }
    pub fn name(&self) -> Vec<u16> {
        self.name.clone()
    }
    pub fn open(name: Vec<u16>) -> Result<Self, String> {
        let handle = unsafe {
            OpenDesktopW(
                name.as_ptr(),
                0,
                0,
                DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_ENUMERATE,
            )
        };
        if handle.is_null() {
            return Err(format!("OpenDesktop: {}", std::io::Error::last_os_error()));
        }
        Ok(Self {
            handle,
            name,
            shared: false,
        })
    }
    pub(crate) fn open_shared(name: Vec<u16>) -> Result<Self, String> {
        let mut d = Self::open(name)?;
        d.shared = true;
        Ok(d)
    }
    pub(crate) fn shared(&self) -> bool {
        self.shared
    }
    pub fn bind(&self) -> Result<(), String> {
        if unsafe { SetThreadDesktop(self.handle) } == 0 {
            return Err(format!(
                "SetThreadDesktop: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
    pub fn windows(&self, job: HANDLE) -> Result<Vec<Value>, String> {
        Ok(self
            .owned_windows(job)?
            .into_iter()
            .map(|w| json!({"title":w.title}))
            .collect())
    }
    pub fn owned_windows(&self, job: HANDLE) -> Result<Vec<OwnedWindow>, String> {
        struct Context {
            job: HANDLE,
            windows: Vec<OwnedWindow>,
            foreign: bool,
            shared: bool,
        }
        unsafe extern "system" fn visit(hwnd: HWND, param: isize) -> i32 {
            unsafe {
                let c = &mut *(param as *mut Context);
                if IsWindowVisible(hwnd) == 0 {
                    return 1;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if h.is_null() {
                    if c.shared {
                        return 1;
                    }
                    c.foreign = true;
                    return 0;
                }
                let mut inside = 0;
                let ok = IsProcessInJob(h, c.job, &mut inside);
                CloseHandle(h);
                if ok == 0 || inside == 0 {
                    if c.shared {
                        return 1;
                    }
                    c.foreign = true;
                    return 0;
                }
                let mut title = [0u16; 512];
                let n = GetWindowTextW(hwnd, title.as_mut_ptr(), 512);
                c.windows.push(OwnedWindow {
                    hwnd,
                    pid,
                    title: String::from_utf16_lossy(&title[..n.max(0) as usize]),
                });
                if c.windows.len() >= 64 {
                    return 0;
                }
                1
            }
        }
        let mut c = Context {
            job,
            windows: Vec::new(),
            foreign: false,
            shared: self.shared,
        };
        let (ok, err) = unsafe {
            SetLastError(0);
            let ok =
                EnumDesktopWindows(self.handle, Some(visit), (&mut c as *mut Context) as isize);
            (ok, GetLastError())
        };
        if c.foreign {
            return Err("Non-owned visible window on private desktop".into());
        }
        if ok == 0 && err != 0 && c.windows.len() < 64 {
            return Err(format!(
                "EnumDesktopWindows: {}",
                std::io::Error::from_raw_os_error(err as i32)
            ));
        }
        Ok(c.windows)
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.handle);
        }
    }
}
