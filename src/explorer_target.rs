#![cfg(windows)]
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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
    Graphics::Gdi::*,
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
pub(crate) struct Hud {
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    heartbeat: Arc<std::sync::Mutex<Instant>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Hud {
    pub(crate) fn start(id: String) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(false));
        let visible = Arc::new(AtomicBool::new(false));
        let heartbeat = Arc::new(std::sync::Mutex::new(Instant::now()));
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let (flag, life, show, beat) = (
            stop.clone(),
            alive.clone(),
            visible.clone(),
            heartbeat.clone(),
        );
        let target = id.clone();
        let worker = std::thread::Builder::new()
            .name("locmcp-explorer-hud".into())
            .spawn(move || run_hud(&target, flag, life, show, beat, tx))
            .map_err(|e| e.to_string())?;
        let hud = Self {
            stop,
            alive,
            visible,
            heartbeat,
            worker: Some(worker),
        };
        rx.recv_timeout(Duration::from_secs(3))
            .map_err(|_| "HUD startup timed out")??;
        let until = Instant::now() + Duration::from_secs(2);
        while crate::virtual_desktops::current_id().as_deref() == Ok(id.as_str()) && !hud.visible()
        {
            if !hud.active() || Instant::now() >= until {
                return Err("HUD not visible on active desktop".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(hud)
    }
    pub(crate) fn active(&self) -> bool {
        self.alive.load(Ordering::Acquire)
            && !self.stop.load(Ordering::Acquire)
            && self
                .heartbeat
                .lock()
                .is_ok_and(|t| t.elapsed() < Duration::from_secs(1))
    }
    pub(crate) fn visible(&self) -> bool {
        self.active() && self.visible.load(Ordering::Acquire)
    }
}
impl Drop for Hud {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
fn edges(r: RECT) -> [RECT; 4] {
    let t = 4;
    [
        RECT {
            bottom: r.top + t,
            ..r
        },
        RECT {
            top: r.bottom - t,
            ..r
        },
        RECT {
            right: r.left + t,
            ..r
        },
        RECT {
            left: r.right - t,
            ..r
        },
    ]
}
fn monitors() -> Vec<RECT> {
    unsafe extern "system" fn visit(_: HMONITOR, _: HDC, r: *mut RECT, p: isize) -> i32 {
        unsafe {
            if !r.is_null() {
                (&mut *(p as *mut Vec<RECT>)).push(*r);
            }
            1
        }
    }
    let mut v = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(visit),
            (&mut v as *mut Vec<RECT>) as isize,
        );
    }
    v
}
struct BorderWindows(Vec<HWND>);
impl Drop for BorderWindows {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            unsafe {
                DestroyWindow(h);
            }
        }
    }
}
impl BorderWindows {
    fn create(rects: &[RECT]) -> Result<Self> {
        if rects.is_empty() || rects.len() > 64 {
            return Err("HUD display layout unavailable".into());
        }
        let class = "STATIC\0".encode_utf16().collect::<Vec<_>>();
        let title = "locMCP Agent Desktop border\0"
            .encode_utf16()
            .collect::<Vec<_>>();
        let mut result = Self(Vec::new());
        for r in rects {
            let width = r.right - r.left;
            let height = r.bottom - r.top;
            if width <= 0 || height <= 0 || width as i64 * height as i64 > 1_000_000 {
                return Err("Invalid HUD geometry".into());
            }
            unsafe {
                let h = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_TOPMOST,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    r.left,
                    r.top,
                    width,
                    height,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                if h.is_null() {
                    return Err("HUD window unavailable".into());
                }
                result.0.push(h);
                if !paint_edge(h, *r) {
                    return Err("HUD layer rendering failed".into());
                }
            }
        }
        Ok(result)
    }
    fn show(&self, id: &str) -> Result<()> {
        for h in &self.0 {
            if crate::virtual_desktops::current_id().as_deref() != Ok(id) {
                return Err("Desktop changed while showing HUD".into());
            }
            if unsafe {
                SetWindowPos(
                    *h,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            } == 0
            {
                return Err("HUD could not be shown".into());
            }
        }
        Ok(())
    }
}
unsafe fn paint_edge(hwnd: HWND, r: RECT) -> bool {
    unsafe {
        let width = r.right - r.left;
        let height = r.bottom - r.top;
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return false;
        }
        let dc = CreateCompatibleDC(screen);
        if dc.is_null() {
            ReleaseDC(null_mut(), screen);
            return false;
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut ok = false;
        if !bitmap.is_null() && !bits.is_null() {
            std::slice::from_raw_parts_mut(bits.cast::<u32>(), (width * height) as usize)
                .fill(0xff46adff);
            let old = SelectObject(dc, bitmap);
            let pos = POINT {
                x: r.left,
                y: r.top,
            };
            let src = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            ok =
                UpdateLayeredWindow(hwnd, screen, &pos, &size, dc, &src, 0, &blend, ULW_ALPHA) != 0;
            SelectObject(dc, old);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        ok
    }
}
fn run_hud(
    id: &str,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    heartbeat: Arc<std::sync::Mutex<Instant>>,
    ready: std::sync::mpsc::SyncSender<Result<()>>,
) {
    let initial: Vec<_> = monitors().into_iter().flat_map(edges).collect();
    let initial_windows = match BorderWindows::create(&initial) {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    drop(initial_windows);
    alive.store(true, Ordering::Release);
    if let Ok(mut t) = heartbeat.lock() {
        *t = Instant::now();
    }
    let _ = ready.send(Ok(()));
    let mut active_windows: Option<BorderWindows> = None;
    let mut previous: Vec<RECT> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let current = match crate::virtual_desktops::current_id() {
            Ok(v) => v,
            Err(_) => break,
        };
        if current == id {
            let rects: Vec<_> = monitors().into_iter().flat_map(edges).collect();
            let same = rects.len() == previous.len()
                && rects.iter().zip(&previous).all(|(a, b)| {
                    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
                });
            if active_windows.is_none() || !same {
                active_windows.take();
                visible.store(false, Ordering::Release);
                if !Shell::open()
                    .and_then(|s| s.current_id())
                    .is_ok_and(|v| guid(id).is_ok_and(|g| g == v))
                {
                    break;
                }
                let windows = match BorderWindows::create(&rects) {
                    Ok(v) => v,
                    Err(_) => break,
                };
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if windows.show(id).is_err() {
                    if crate::virtual_desktops::current_id().as_deref() != Ok(id) {
                        continue;
                    }
                    break;
                }
                previous = rects;
                active_windows = Some(windows);
                visible.store(true, Ordering::Release);
            }
            if active_windows
                .as_ref()
                .is_some_and(|v| v.0.iter().any(|h| unsafe { IsWindow(*h) == 0 }))
            {
                break;
            }
        } else {
            active_windows.take();
            visible.store(false, Ordering::Release);
        }
        if let Ok(mut t) = heartbeat.lock() {
            *t = Instant::now();
        } else {
            break;
        }
        std::thread::sleep(Duration::from_millis(75));
    }
    visible.store(false, Ordering::Release);
    alive.store(false, Ordering::Release);
    drop(active_windows);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn border_geometry() {
        let r = RECT {
            left: -100,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let e = edges(r);
        assert_eq!(e[0].bottom, 4);
        assert_eq!(e[1].top, 96);
        assert_eq!(e[2].right, -96);
        assert_eq!(e[3].left, 96);
    }
    #[test]
    fn hud_layers_release_without_switching() {
        let layout = edges(RECT {
            left: -2000,
            top: -2000,
            right: -1680,
            bottom: -1760,
        });
        let layers = BorderWindows::create(&layout).unwrap();
        let handles = layers.0.clone();
        assert_eq!(handles.len(), 4);
        for &hwnd in &handles {
            unsafe {
                assert_eq!(IsWindowVisible(hwnd), 0);
                let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                let expected = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED;
                assert_eq!(style & expected, expected);
            }
        }
        drop(layers);
        assert!(handles.into_iter().all(|h| unsafe { IsWindow(h) == 0 }));
    }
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
        fn blue_edges() -> (usize, usize) {
            let rects: Vec<_> = monitors().into_iter().flat_map(edges).collect();
            let mut count = 0;
            unsafe {
                let dc = GetDC(null_mut());
                if !dc.is_null() {
                    for r in &rects {
                        let (x, y) = (
                            r.left + (r.right - r.left) / 2,
                            r.top + (r.bottom - r.top) / 2,
                        );
                        let c = GetPixel(dc, x, y);
                        if c == 0x00ffad46 {
                            count += 1;
                        }
                    }
                    ReleaseDC(null_mut(), dc);
                }
            }
            (count, rects.len())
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
        let hud_visible = || call("status")["hud_visible"] == true;
        assert!(lease["hud_ready"] == true && lease["hud_visible"] == false);
        let restore = Restore {
            shell: &shell,
            id: original,
            target: target_id,
        };
        switch(&shell, &target_id).unwrap();
        assert!(
            until(|| shell.current_id().is_ok_and(|v| v == target_id) && hud_visible()),
            "HUD did not become visible"
        );
        assert!(
            until(|| {
                let (n, total) = blue_edges();
                total > 0 && n == total
            }),
            "Actual screen-edge pixels not blue: {:?}",
            blue_edges()
        );
        println!(
            "Active desktop: {:?} blue screen edges verified",
            blue_edges()
        );
        switch(&shell, &original).unwrap();
        assert!(
            until(|| shell.current_id().is_ok_and(|v| v == original) && !hud_visible()),
            "HUD did not hide on original desktop"
        );
        assert_eq!(call("status")["hud_ready"], true);
        println!("Returned to original desktop; HUD hidden, lease ready.");
        switch(&shell, &target_id).unwrap();
        assert!(until(|| hud_visible() && {
            let (n, t) = blue_edges();
            t > 0 && n == t
        }));
        assert_eq!(call("stop")["state"], "released");
        assert!(
            until(|| !hud_visible() && {
                let (n, t) = blue_edges();
                t > 0 && n == 0
            }),
            "HUD remained after stop"
        );
        println!("Stopped: all blue edge samples removed {:?}", blue_edges());
        assert_eq!(Reservation::pool_state(&target.id), "free");
        let next = manager
            .call(
                workspace.root(),
                mode.clone(),
                &serde_json::json!({"operation":"start","desktop_number":2}),
            )
            .unwrap();
        assert_ne!(next["lease_id"], *lease_id);
        assert_eq!(next["hud_visible"], true);
        assert!(
            until(|| {
                let (n, t) = blue_edges();
                t > 0 && n == t
            }),
            "HUD not restored"
        );
        println!(
            "New lease: actual blue edge samples restored {:?}",
            blue_edges()
        );
        assert_eq!(
            manager
                .call(
                    workspace.root(),
                    mode.clone(),
                    &serde_json::json!({"operation":"stop","lease_id":next["lease_id"]})
                )
                .unwrap()["state"],
            "released"
        );
        assert!(
            until(|| {
                let (n, t) = blue_edges();
                t > 0 && n == 0
            }),
            "HUD remained on screen after stop"
        );
        assert_eq!(Reservation::pool_state(&target.id), "free");
        println!(
            "HUD removed after stop; remaining blue sample count {:?}",
            blue_edges()
        );
        std::fs::remove_dir_all(root).unwrap();
        switch(&shell, &original).unwrap();
        assert!(until(|| shell.current_id().is_ok_and(|v| v == original)));
        drop(restore);
    }
}
