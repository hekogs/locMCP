#![cfg(windows)]
use std::{
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};
const W: i32 = 72;
const H: i32 = 80;
const TIP: i32 = 28;
pub(crate) const WINDOW_TITLE: &str = "locMCP agent cursor";
static ENABLED: AtomicBool = AtomicBool::new(false);
static START: Once = Once::new();
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Motion {
    Hover,
    Click,
    Drag,
}
#[derive(Clone)]
struct Event {
    owner: Control,
    x: i32,
    y: i32,
    kind: Motion,
    at: Instant,
}
static LATEST: Mutex<Option<Event>> = Mutex::new(None);
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
pub fn set_enabled(value: bool) {
    ENABLED.store(value, Ordering::Release);
    if !value {
        hide();
        return;
    }
    start_overlay();
}
fn start_overlay() {
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("locmcp-agent-cursor".into())
            .spawn(run);
    });
}
pub fn hide() {
    if let Ok(mut e) = LATEST.lock() {
        *e = None;
    }
}
#[derive(Clone, Default)]
pub(crate) struct Control(Arc<AtomicU8>, Arc<AtomicBool>);
impl Control {
    const LOCAL: u8 = 0;
    const ON: u8 = 1;
    const OFF: u8 = 2;
    fn local_enabled(&self) -> bool {
        self.1.load(Ordering::Acquire) || enabled()
    }
    pub(crate) fn set_profile(&self, active: bool) {
        self.1.store(active, Ordering::Release);
        self.reset();
        if active {
            start_overlay();
        }
    }
    pub fn enabled(&self) -> bool {
        match self.0.load(Ordering::Acquire) {
            Self::ON => true,
            Self::OFF => false,
            _ => self.local_enabled(),
        }
    }
    pub fn reset(&self) {
        self.0.store(Self::LOCAL, Ordering::Release);
        self.hide();
    }
    pub fn request(&self, operation: &str) -> Result<serde_json::Value, String> {
        match operation {
            "enable" => {
                start_overlay();
                self.0.store(Self::ON, Ordering::Release);
            }
            "disable" => {
                self.0.store(Self::OFF, Ordering::Release);
                self.hide();
            }
            "status" => {}
            _ => return Err("Expected enable, disable or status".into()),
        }
        Ok(
            serde_json::json!({"enabled":self.enabled(),"scope":"connection",
            "local_enabled":self.local_enabled(),"overridden":self.0.load(Ordering::Acquire)!=Self::LOCAL}),
        )
    }
    pub fn hide(&self) {
        if let Ok(mut slot) = LATEST.lock()
            && slot
                .as_ref()
                .is_some_and(|event| Arc::ptr_eq(&event.owner.0, &self.0))
        {
            *slot = None;
        }
    }
    pub fn show(&self, x: i32, y: i32, kind: Motion) {
        if !self.enabled() {
            return;
        }
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
            if monitor.is_null() {
                self.hide();
                return;
            }
        }
        if let Ok(mut e) = LATEST.lock()
            && self.enabled()
        {
            *e = Some(Event {
                owner: self.clone(),
                x,
                y,
                kind,
                at: Instant::now(),
            });
        }
    }
}
fn blend(buf: &mut [u32], x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if !(0..W).contains(&x) || !(0..H).contains(&y) || a == 0 {
        return;
    }
    let p = &mut buf[(y * W + x) as usize];
    let alpha = a as u32;
    let inv = 255 - alpha;
    let channel = |c: u8, shift: u32| {
        ((c as u32 * alpha + 127) / 255 + (((*p >> shift) & 255) * inv + 127) / 255).min(255)
    };
    let aa = (alpha + ((*p >> 24) * inv + 127) / 255).min(255);
    *p = (aa << 24) | (channel(r, 16) << 16) | (channel(g, 8) << 8) | channel(b, 0);
}
fn inside(x: f32, y: f32, poly: &[(f32, f32)]) -> bool {
    let mut hit = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = poly[i];
        let (c, d) = poly[j];
        if (b > y) != (d > y) && x < (c - a) * (y - b) / (d - b) + a {
            hit = !hit;
        }
        j = i;
    }
    hit
}
const CLICK_DURATION: f32 = 0.48;
const PIXELS: usize = (W * H) as usize;
fn frame(kind: Motion, age: f32) -> Vec<u32> {
    let mut pixels = vec![0; PIXELS];
    draw(&mut pixels, kind, age);
    pixels
}

fn draw(buf: &mut [u32], kind: Motion, age: f32) {
    buf.fill(0);
    let arrow = [
        (0., 0.),
        (0., 20.),
        (5., 15.),
        (8.5, 22.),
        (12., 20.5),
        (8.5, 13.5),
        (15., 13.5),
    ];
    let inner = [
        (1., 2.3),
        (1., 17.6),
        (5.3, 13.3),
        (9., 20.6),
        (10.6, 19.9),
        (7., 12.5),
        (12.4, 12.5),
    ];
    for y in 0..H {
        for x in 0..W {
            let dx = (x - TIP) as f32 + 0.5;
            let dy = (y - TIP) as f32 + 0.5;
            let distance = dx.hypot(dy);
            if kind == Motion::Click && age < CLICK_DURATION {
                let progress = (age / CLICK_DURATION).clamp(0., 1.);
                let fade = (1. - progress).powi(2);
                let radius = 4. + 20. * progress;
                let ring = (1. - (distance - radius).abs() / 1.6).max(0.);
                let halo = (1. - (distance - radius).abs() / 6.).max(0.);
                let flash = (1. - distance / 12.).max(0.);
                blend(buf, x, y, 62, 169, 255, (100. * halo * halo * fade) as u8);
                blend(buf, x, y, 116, 213, 255, (225. * ring * fade) as u8);
                blend(buf, x, y, 122, 215, 255, (110. * flash * fade) as u8);
            }
            let mut edge = 0u32;
            let mut fill = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = dx - 0.5 + (sx as f32 + 0.5) / 4.;
                    let py = dy - 0.5 + (sy as f32 + 0.5) / 4.;
                    if inside(px, py, &arrow) {
                        if inside(px, py, &inner) {
                            fill += 1;
                        } else {
                            edge += 1;
                        }
                    }
                }
            }
            let n = edge + fill;
            if n > 0 {
                let mix = |a: u32, b: u32| ((a * edge + b * fill + n / 2) / n) as u8;
                blend(
                    buf,
                    x,
                    y,
                    mix(20, 100),
                    mix(46, 201),
                    mix(65, 255),
                    ((n * 255 + 8) / 16) as u8,
                );
            }
            if (TIP - 7..TIP + 21).contains(&x) && (TIP + 26..TIP + 40).contains(&y) {
                let cx = (x as f32 + 0.5).clamp((TIP - 3) as f32, (TIP + 17) as f32);
                let cy = (y as f32 + 0.5).clamp((TIP + 30) as f32, (TIP + 36) as f32);
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                let coverage = (4.5 - d).clamp(0., 1.);
                blend(buf, x, y, 24, 25, 27, (250. * coverage) as u8);
            }
        }
    }
    let glyphs = [
        [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
    ];
    for (i, glyph) in glyphs.iter().enumerate() {
        for (y, row) in glyph.iter().enumerate() {
            for x in 0..5 {
                if row & (1 << (4 - x)) != 0 {
                    blend(
                        buf,
                        TIP - 1 + i as i32 * 6 + x,
                        TIP + 29 + y as i32,
                        237,
                        240,
                        244,
                        255,
                    );
                }
            }
        }
    }
}

struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    idle: Vec<u32>,
    static_frame: bool,
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
impl Canvas {
    fn new() -> Option<Self> {
        unsafe {
            let screen = GetDC(null_mut());
            if screen.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(screen);
            if dc.is_null() {
                ReleaseDC(null_mut(), screen);
                return None;
            }
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = W;
            info.bmiHeader.biHeight = -H;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);

            ReleaseDC(null_mut(), screen);
            let previous = if bitmap.is_null() || bits.is_null() {
                null_mut()
            } else {
                SelectObject(dc, bitmap)
            };
            if previous.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                idle: frame(Motion::Hover, 0.),
                static_frame: false,
            })
        }
    }
    fn update(&mut self, kind: Motion, age: f32) -> bool {
        let animated = kind == Motion::Click && age < CLICK_DURATION;
        if self.static_frame && !animated {
            return false;
        }
        let pixels = unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, PIXELS)
        };
        if animated {
            draw(pixels, kind, age);
        } else {
            pixels.copy_from_slice(&self.idle);
        }
        self.static_frame = !animated;
        true
    }
    unsafe fn paint(&self, hwnd: HWND, x: i32, y: i32) -> bool {
        unsafe {
            let dst = POINT {
                x: x - TIP,
                y: y - TIP,
            };
            let src = POINT { x: 0, y: 0 };
            let size = SIZE { cx: W, cy: H };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let ok = UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &dst,
                &size,
                self.dc,
                &src,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0;
            if ok {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            ok
        }
    }
}

#[test]
fn canvas_reuses_static_pixels_after_click() {
    let mut canvas = Canvas::new().expect("cursor DIB");
    assert!(canvas.update(Motion::Hover, 0.));
    assert!(!canvas.update(Motion::Drag, 0.));
    assert!(canvas.update(Motion::Click, 0.1));
    assert!(canvas.update(Motion::Click, CLICK_DURATION));
    assert_eq!(
        unsafe { std::slice::from_raw_parts(canvas.bits, PIXELS) },
        canvas.idle
    );
    assert!(!canvas.update(Motion::Hover, 0.));
}

#[test]
fn cursor_releases_gdi_resources() {
    const CHILD: &str = "LOCMCP_TEST_GDI_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(["--exact", "agent_cursor::cursor_releases_gdi_resources"])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources};
    let count = || unsafe { GetGuiResources(GetCurrentProcess(), 0) };
    drop(Canvas::new().unwrap());
    let baseline = count();
    for _ in 0..8 {
        let canvas = Canvas::new().unwrap();
        assert!(count() >= baseline + 2);
        drop(canvas);
        unsafe {
            GdiFlush();
        }
        assert_eq!(count(), baseline);
    }
}

fn cursor_visible(age: Duration) -> bool {
    age < Duration::from_millis(1500)
}
#[test]
fn cursor_hides_after_inactivity() {
    assert!(cursor_visible(Duration::from_millis(1499)));
    assert!(!cursor_visible(Duration::from_millis(1500)));
}
fn run() {
    unsafe {
        let class = "STATIC\0".encode_utf16().collect::<Vec<_>>();
        let title = WINDOW_TITLE
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            W,
            H,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut position: Option<(f32, f32)> = None;
        let Some(mut canvas) = Canvas::new() else {
            DestroyWindow(hwnd);
            return;
        };
        let mut displayed = None;
        loop {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    DestroyWindow(hwnd);
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let current = LATEST
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                .filter(|e| e.owner.enabled());
            if let Some(e) = current.filter(|e| cursor_visible(e.at.elapsed())) {
                let (mut x, mut y) = position.unwrap_or((e.x as f32, e.y as f32));
                let factor = match e.kind {
                    Motion::Click => 1.0,
                    Motion::Drag => 0.82,
                    Motion::Hover => 0.34,
                };
                x += (e.x as f32 - x) * factor;
                y += (e.y as f32 - y) * factor;
                position = Some((x, y));
                let point = (x.round() as i32, y.round() as i32);
                if canvas.update(e.kind, e.at.elapsed().as_secs_f32()) || displayed != Some(point) {
                    if canvas.paint(hwnd, point.0, point.1) {
                        displayed = Some(point);
                    } else {
                        ShowWindow(hwnd, SW_HIDE);
                        displayed = None;
                    }
                }
            } else {
                if displayed.take().is_some() {
                    ShowWindow(hwnd, SW_HIDE);
                }
                position = None;
            }
            std::thread::sleep(Duration::from_millis(if displayed.is_some() {
                16
            } else {
                40
            }));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_blue_pointer_and_click_feedback() {
        let idle = frame(Motion::Hover, 0.);
        let pixel = |x: i32, y: i32| (y * W + x) as usize;
        assert_eq!(idle[pixel(TIP - 5, TIP)], 0);
        assert_eq!(idle[pixel(TIP + 3, TIP + 8)], 0xff64c9ff);
        assert_eq!(idle[pixel(TIP + 16, TIP + 10)], 0);
        assert_eq!(idle[pixel(TIP + 7, TIP + 24)], 0);
        assert!(idle[pixel(TIP + 7, TIP + 33)] >> 24 > 0);
        let click = frame(Motion::Click, 0.1);
        assert!(click[pixel(TIP - 8, TIP)] >> 24 > 0);
        assert_eq!(frame(Motion::Click, CLICK_DURATION), idle);
    }
    #[test]
    fn alpha_and_badge() {
        let f = frame(Motion::Click, 0.2);
        assert_eq!(f.len(), (W * H) as usize);
        assert_eq!(f[0], 0);
        assert!(f[((TIP + 32) * W + TIP + 7) as usize] >> 24 > 0);
        assert!(f.iter().all(|p| {
            [p & 255, (p >> 8) & 255, (p >> 16) & 255]
                .iter()
                .all(|c| *c <= p >> 24)
        }));
    }
}
