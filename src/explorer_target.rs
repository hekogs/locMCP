#![cfg(windows)]
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::{
    Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
    core::{GUID, HRESULT, IUnknown, Interface},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::IsProcessInJob, Threading::*},
    UI::WindowsAndMessaging::*,
};
type Result<T> = std::result::Result<T, String>;
const PUBLIC: GUID = GUID::from_u128(0xa5cd92ff_29be_454c_8d04_d82879fb3f1b);
const VDM: GUID = GUID::from_u128(0xaa509086_5ca9_4c25_8f95_589d3c07b48a);
const IMMERSIVE: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const PROVIDER: GUID = GUID::from_u128(0x6d5140c1_7436_11ce_8034_00aa006009fa);
const INTERNAL_SVC: GUID = GUID::from_u128(0xc5e0cdca_7b6e_41b2_9fc4_d93975cc467b);
const INTERNAL: GUID = GUID::from_u128(0x53f5ca0b_158f_4124_900c_057158060b27);
const COLLECTION: GUID = GUID::from_u128(0x1841c6d7_4f9d_42c0_af41_8747538f10e5);
fn hr(h: HRESULT) -> Result<()> {
    h.ok().map_err(|e| format!("Explorer desktop COM: {e}"))
}
struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        hr(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) })?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
type Raw = *mut c_void;
unsafe fn slot(obj: &IUnknown, index: usize) -> Raw {
    unsafe { *(*(obj.as_raw() as *const *const Raw)).add(index) }
}
fn from_out(p: Raw) -> Result<IUnknown> {
    if p.is_null() {
        Err("Explorer returned a null interface".into())
    } else {
        Ok(unsafe { IUnknown::from_raw(p) })
    }
}
fn query(obj: &IUnknown, iid: &GUID) -> Result<IUnknown> {
    let mut out = null_mut();
    hr(unsafe { obj.query(iid, &mut out) })?;
    from_out(out)
}
fn service(p: &IUnknown, service: &GUID, iid: &GUID) -> Result<IUnknown> {
    let f: unsafe extern "system" fn(Raw, *const GUID, *const GUID, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(p, 3)) };
    let mut out = null_mut();
    hr(unsafe { f(p.as_raw(), service, iid, &mut out) })?;
    from_out(out)
}
struct Shell {
    public: IUnknown,
    internal: IUnknown,
    views: IUnknown,
    _com: Apartment,
}
impl Shell {
    fn open() -> Result<Self> {
        let _com = Apartment::new()?;
        let build = crate::virtual_desktops::windows_build()?;
        if !(26100..=26300).contains(&build) {
            return Err("Explorer placement requires Windows 11 build 26100–26300".into());
        }
        let base: IUnknown =
            unsafe { CoCreateInstance(&VDM, None, CLSCTX_ALL) }.map_err(|e| e.to_string())?;
        let public = query(&base, &PUBLIC)?;
        let shell: IUnknown =
            unsafe { CoCreateInstance(&IMMERSIVE, None, CLSCTX_ALL) }.map_err(|e| e.to_string())?;
        let provider = query(&shell, &PROVIDER)?;
        let internal = service(&provider, &INTERNAL_SVC, &INTERNAL)?;
        let views = service(&provider, &COLLECTION, &COLLECTION)?;
        Ok(Self {
            public,
            internal,
            views,
            _com,
        })
    }
    fn window_id(&self, h: HWND) -> Result<GUID> {
        let f: unsafe extern "system" fn(Raw, HWND, *mut GUID) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.public, 4)) };
        let mut id = GUID::zeroed();
        hr(unsafe { f(self.public.as_raw(), h, &mut id) })?;
        Ok(id)
    }
    fn current_id(&self) -> Result<GUID> {
        let f: unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.internal, 6)) };
        let mut out = null_mut();
        hr(unsafe { f(self.internal.as_raw(), &mut out) })?;
        let desktop = from_out(out)?;
        let get: unsafe extern "system" fn(Raw, *mut GUID) -> HRESULT =
            unsafe { std::mem::transmute(slot(&desktop, 4)) };
        let mut got = GUID::zeroed();
        hr(unsafe { get(desktop.as_raw(), &mut got) })?;
        Ok(got)
    }
    fn desktop(&self, id: &GUID) -> Result<IUnknown> {
        let f: unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.internal, 14)) };
        let mut out = null_mut();
        hr(unsafe { f(self.internal.as_raw(), id, &mut out) })?;
        let desktop = from_out(out)?;
        let get: unsafe extern "system" fn(Raw, *mut GUID) -> HRESULT =
            unsafe { std::mem::transmute(slot(&desktop, 4)) };
        let mut got = GUID::zeroed();
        hr(unsafe { get(desktop.as_raw(), &mut got) })?;
        if &got != id {
            return Err("Explorer returned wrong desktop GUID".into());
        }
        Ok(desktop)
    }
    fn move_owned(&self, h: HWND, id: &GUID) -> Result<()> {
        if self.window_id(h).is_ok_and(|v| v == *id) {
            return Ok(());
        }
        let desktop = self.desktop(id)?;
        let get: unsafe extern "system" fn(Raw, HWND, *mut Raw) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.views, 6)) };
        let mut out = null_mut();
        hr(unsafe { get(self.views.as_raw(), h, &mut out) })?;
        let view = from_out(out)?;
        let can: unsafe extern "system" fn(Raw, Raw, *mut i32) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.internal, 5)) };
        let mut allowed = 0;
        hr(unsafe { can(self.internal.as_raw(), view.as_raw(), &mut allowed) })?;
        if allowed == 0 {
            return Err("Explorer cannot move this window".into());
        }
        let mv: unsafe extern "system" fn(Raw, Raw, Raw) -> HRESULT =
            unsafe { std::mem::transmute(slot(&self.internal, 4)) };
        hr(unsafe { mv(self.internal.as_raw(), view.as_raw(), desktop.as_raw()) })?;
        Ok(())
    }
}
fn guid(id: &str) -> Result<GUID> {
    uuid::Uuid::parse_str(id)
        .map(|v| GUID::from_u128(v.as_u128()))
        .map_err(|_| "Invalid desktop GUID".into())
}
pub(crate) fn supported(id: &str) -> Result<()> {
    let target = guid(id)?;
    let shell = Shell::open()?;
    shell.desktop(&target)?;
    if shell.current_id()? != guid(&crate::virtual_desktops::current_id()?)? {
        return Err("Explorer current desktop registry does not match COM".into());
    }
    Ok(())
}
struct JobWindow {
    hwnd: HWND,
    pid: u32,
}
pub(crate) fn owned(job: HANDLE, h: HWND, pid: u32) -> bool {
    unsafe {
        let mut current = 0;
        GetWindowThreadProcessId(h, &mut current);
        if current != pid || pid == 0 {
            return false;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return false;
        }
        let mut inside = 0;
        let ok = IsProcessInJob(proc, job, &mut inside) != 0 && inside != 0;
        CloseHandle(proc);
        ok
    }
}
fn windows(job: HANDLE) -> Result<Vec<JobWindow>> {
    struct C {
        job: HANDLE,
        items: Vec<JobWindow>,
        overflow: bool,
    }
    unsafe extern "system" fn visit(h: HWND, p: isize) -> i32 {
        unsafe {
            let c = &mut *(p as *mut C);
            if IsWindowVisible(h) == 0 {
                return 1;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            if owned(c.job, h, pid) {
                if c.items.len() == 64 {
                    c.overflow = true;
                    return 0;
                }
                c.items.push(JobWindow { hwnd: h, pid });
            }
            1
        }
    }
    let mut c = C {
        job,
        items: Vec::new(),
        overflow: false,
    };
    let ok = unsafe { EnumWindows(Some(visit), (&mut c as *mut C) as isize) };
    if ok == 0 || c.overflow {
        return Err("Owned window enumeration failed or exceeded limit".into());
    }
    Ok(c.items)
}
pub(crate) fn visible_job_windows(job: HANDLE) -> Result<Vec<(HWND, u32)>> {
    Ok(windows(job)?.into_iter().map(|w| (w.hwnd, w.pid)).collect())
}
pub(crate) fn place(
    job: HANDLE,
    id: &str,
    wait: Duration,
    active: &impl Fn() -> bool,
) -> Result<usize> {
    let target = guid(id)?;
    let shell = Shell::open()?;
    shell.desktop(&target)?;
    let until = Instant::now() + wait;
    loop {
        if !active() {
            return Err("Explorer desktop lease revoked".into());
        }
        let items = windows(job)?;
        let mut confirmed = 0;
        for w in &items {
            if !active() || !owned(job, w.hwnd, w.pid) {
                return Err("Owned window identity or lease changed".into());
            }
            if shell.window_id(w.hwnd).is_ok_and(|v| v == target) {
                confirmed += 1;
                continue;
            }
            let _ = shell.move_owned(w.hwnd, &target);
            if owned(job, w.hwnd, w.pid) && shell.window_id(w.hwnd).is_ok_and(|v| v == target) {
                confirmed += 1;
            }
        }
        if confirmed > 0 && confirmed == items.len() && active() {
            return Ok(confirmed);
        }
        if Instant::now() >= until {
            return Err(
                "Explorer placement not confirmed for an owned window; process tree stopped".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
pub(crate) fn owned_windows(
    job: HANDLE,
    id: &str,
) -> Result<Vec<crate::private_desktop::OwnedWindow>> {
    let target = guid(id)?;
    let shell = Shell::open()?;
    windows(job)?
        .into_iter()
        .map(|w| {
            if !owned(job, w.hwnd, w.pid) || shell.window_id(w.hwnd)? != target {
                return Err("Owned window left the bound desktop".into());
            }
            let mut title = [0u16; 512];
            let n = unsafe { GetWindowTextW(w.hwnd, title.as_mut_ptr(), 512) };
            Ok(crate::private_desktop::OwnedWindow {
                hwnd: w.hwnd,
                pid: w.pid,
                title: String::from_utf16_lossy(&title[..n.max(0) as usize]),
            })
        })
        .collect()
}
pub(crate) fn inspect(job: HANDLE, id: &str) -> Result<Vec<serde_json::Value>> {
    Ok(owned_windows(job, id)?
        .into_iter()
        .map(|w| serde_json::json!({"title":w.title}))
        .collect())
}
pub(crate) struct Reservation(usize);
impl Reservation {
    pub(crate) fn pool_state(id: &str) -> &'static str {
        let name: Vec<u16> = format!("Local\\locMCP.ExplorerLease.{id}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let h = OpenMutexW(0x00100000, 0, name.as_ptr());
            if !h.is_null() {
                CloseHandle(h);
                "occupied"
            } else if GetLastError() == ERROR_FILE_NOT_FOUND {
                "free"
            } else {
                "unavailable"
            }
        }
    }
    pub(crate) fn create(id: &str) -> Result<Self> {
        let name: Vec<u16> = format!("Local\\locMCP.ExplorerLease.{id}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            SetLastError(0);
            let h = CreateMutexW(null(), 0, name.as_ptr());
            if h.is_null() {
                return Err("Desktop reservation unavailable".into());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                return Err("Bound desktop already occupied".into());
            }
            Ok(Self(h as usize))
        }
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as HANDLE);
        }
    }
}
pub(crate) struct Hud(String);
impl Hud {
    pub(crate) fn start(id: String) -> Result<Self> {
        guid(&id)?;
        Ok(Self(id))
    }
    pub(crate) fn active(&self) -> bool {
        crate::virtual_desktops::current_id().is_ok()
    }
    pub(crate) fn visible(&self) -> bool {
        crate::activity_hud::visible()
            && crate::virtual_desktops::current_id().as_deref() == Ok(self.0.as_str())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    #[ignore = "Interactive Windows display required; briefly switches desktops and restores the original"]
    fn real_hud_pixels() {
        fn switch(shell: &Shell, id: &GUID) -> Result<()> {
            let desktop = shell.desktop(id)?;
            let f: unsafe extern "system" fn(Raw, Raw) -> HRESULT =
                unsafe { std::mem::transmute(slot(&shell.internal, 9)) };
            hr(unsafe { f(shell.internal.as_raw(), desktop.as_raw()) })
        }
        struct Restore<'a> {
            shell: &'a Shell,
            id: GUID,
            target: GUID,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                if self.shell.current_id().is_ok_and(|v| v == self.target) {
                    let _ = switch(self.shell, &self.id);
                }
            }
        }
        fn until(mut check: impl FnMut() -> bool) -> bool {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                if check() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        }
        let ds = crate::virtual_desktops::discover().unwrap();
        let target = ds
            .iter()
            .find(|d| d.number == 2)
            .expect("Desktop 2 required");
        let shell = Shell::open().unwrap();
        let original = shell.current_id().unwrap();
        assert_eq!(guid(&ds[0].id).unwrap(), original, "Begin on desktop 1");
        let target_id = guid(&target.id).unwrap();
        let root = std::env::temp_dir().join(format!("locmcp-hud-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let workspace = crate::policy::Workspace::open(&root).unwrap();
        let manager = crate::desktop_manager::Manager::default();
        let mode = Arc::new(std::sync::Mutex::new(crate::policy::Mode::Full));
        manager.set_bound(vec![target.id.clone()]).unwrap();
        let lease = manager
            .call(
                workspace.root(),
                mode.clone(),
                &serde_json::json!({"operation":"start","desktop_number":2}),
            )
            .unwrap();
        let lease_id = &lease["lease_id"];
        let call = |op: &str| {
            manager
                .call(
                    workspace.root(),
                    mode.clone(),
                    &serde_json::json!({"operation":op,"lease_id":lease_id}),
                )
                .unwrap()
        };
        let restore = Restore {
            shell: &shell,
            id: original,
            target: target_id,
        };
        assert_eq!(lease["hud_visible"], false);
        switch(&shell, &target_id).unwrap();
        assert!(until(|| shell.current_id().is_ok_and(|v| v == target_id)));
        assert_eq!(call("status")["hud_visible"], false);
        crate::activity_hud::test_panel();
        assert!(until(|| call("status")["hud_visible"] == true));
        crate::activity_hud::reset();
        assert!(until(|| call("status")["hud_visible"] == false));
        call("stop");
        assert_eq!(Reservation::pool_state(&target.id), "free");
        std::fs::remove_dir_all(root).unwrap();
        switch(&shell, &original).unwrap();
        assert!(until(|| shell.current_id().is_ok_and(|v| v == original)));
        drop(restore);
    }
}
