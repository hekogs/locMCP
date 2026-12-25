use std::{
    collections::BTreeMap,
    ptr::{null, null_mut},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

static ENABLED: AtomicBool = AtomicBool::new(true);
static RU: AtomicBool = AtomicBool::new(true);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);
static TX: OnceLock<Option<mpsc::Sender<Event>>> = OnceLock::new();
type Label = (&'static str, &'static str);
enum Event {
    Start(u64, String),
    End(u64),
    Note(String, u64, mpsc::SyncSender<bool>),
    Clear,
    Reset,
}
pub fn configure(enabled: bool, russian: bool) {
    RU.store(russian, Relaxed);
    ENABLED.store(enabled, Relaxed);
}
pub(crate) fn visible() -> bool {
    VISIBLE.load(Relaxed)
}
fn post(e: Event) -> bool {
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("locmcp-status".into())
            .spawn(move || render(rx))
            .ok()?;
        Some(tx)
    })
    .as_ref()
    .is_some_and(|tx| tx.send(e).is_ok())
}
pub(crate) fn reset() {
    if let Some(Some(tx)) = TX.get() {
        let _ = tx.send(Event::Reset);
    }
}
pub(crate) struct Activity(u64);
impl Drop for Activity {
    fn drop(&mut self) {
        post(Event::End(self.0));
    }
}
pub(crate) fn begin(tool: &str, args: &serde_json::Value) -> Option<Activity> {
    if cfg!(test)
        || !ENABLED.load(Relaxed)
        || matches!(tool, "unknown_tool" | "agent_note" | "agent_overlay_clear")
    {
        return None;
    }
    let id = NEXT.fetch_add(1, Relaxed);
    post(Event::Start(id, caption(tool, args, RU.load(Relaxed)))).then(|| Activity(id))
}
pub(crate) fn note(text: &str, seconds: u64) -> Result<(), String> {
    let text = text.trim();
    if !(2..=60).contains(&seconds)
        || text.is_empty()
        || text.chars().count() > 120
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err("Use 1–120 printable characters and ttl_seconds 2–60".into());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    if post(Event::Note(text.into(), seconds, tx))
        && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    {
        Ok(())
    } else {
        Err("Note could not be displayed".into())
    }
}
pub(crate) fn clear() {
    if let Some(Some(tx)) = TX.get() {
        let _ = tx.send(Event::Clear);
    }
}
fn public_text(value: &serde_json::Value, limit: usize) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s|!s.is_empty() && s.chars().count()<=limit &&
    !s.chars().any(|c|c.is_control()||matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'..='\u{200f}'|'\u{061c}')))
}
fn caption(tool: &str, a: &serde_json::Value, ru: bool) -> String {
    let auto = label(tool, a);
    let mut title = public_text(&a["activity_label"], 96)
        .unwrap_or(if ru { auto.0 } else { auto.1 })
        .to_owned();
    let p = &a["activity_progress"];
    if let (Some(current), Some(total)) = (p["current"].as_u64(), p["total"].as_u64())
        && current > 0
        && current <= total
        && total <= 1000000
    {
        title.push('\n');
        title.push_str(&if ru {
            format!("Этап {current} из {total}")
        } else {
            format!("Step {current} of {total}")
        });
        if let Some(phase) = public_text(&p["label"], 48) {
            title.push_str(" · ");
            title.push_str(phase);
        }
    }
    title
}
fn label(tool: &str, a: &serde_json::Value) -> Label {
    match tool {
        "workspace_copy" => ("Копирует файлы", "Copying files"),
        "workspace_delete" => ("Запрашивает удаление файла", "Requesting file deletion"),
        "workspace_compare" => ("Сравнивает папки", "Comparing folders"),
        "workspace_sync" => ("Сверяет выбранные файлы", "Checking selected files"),
        "workspace_replace_all" => ("Проверяет замены", "Checking replacements"),
        "workspace_metadata" => ("Проверяет свойства файла", "Reading file properties"),
        "workspace_find_duplicates" => ("Ищет дубликаты", "Finding duplicates"),
        "tool_catalog" | "tool_search" | "tool_inspect" | "connector_diagnostics" => {
            ("Проверяет инструменты", "Checking tools")
        }
        "policy_status" => ("Проверяет настройки", "Checking settings"),
        "workspace_write" | "workspace_create"
            if a["path"].as_str().is_some_and(|p| {
                p.rsplit('.')
                    .next()
                    .is_some_and(|ext| matches!(ext, "ps1" | "cmd" | "py" | "js" | "sh" | "bat"))
            }) =>
        {
            ("Записывает скрипт", "Writing a script")
        }
        "workspace_write" | "workspace_edit" | "workspace_create" | "workspace_patch"
        | "workspace_restore" => ("Работает с изменениями файлов", "Processing file changes"),
        "workspace_read" | "workspace_observe" => ("Читает файл", "Reading a file"),
        "workspace_search" => ("Ищет в файлах", "Searching files"),
        "workspace_hash" => ("Проверяет контрольную сумму", "Checking a file hash"),
        "workspace_archive" => ("Работает с архивом", "Processing an archive"),
        "terminal_start" => ("Запускает команду", "Starting a command"),
        "terminal_read" => ("Читает вывод команды", "Reading command output"),
        "agent_watch" | "agent_wait" | "agent_visual_wait" => {
            ("Ожидает изменения", "Waiting for a change")
        }
        "agent_observe" | "agent_get" | "agent_window_info" => {
            ("Изучает окно", "Inspecting a window")
        }
        "agent_smart_click" => ("Выбирает элемент", "Selecting a control"),
        "agent_screenshot" | "agent_screenshot_save" | "agent_screen_diff" => {
            ("Проверяет снимок экрана", "Checking the screen")
        }
        "agent_open_folder" => ("Открывает Проводник", "Opening File Explorer"),
        "agent_window_layout" => ("Располагает окна", "Arranging windows"),
        "agent_frame_sequence" => ("Получает серию кадров", "Capturing window frames"),
        "agent_mouse_hold" => ("Удерживает кнопку мыши", "Holding a mouse button"),
        "agent_mouse_drag_relative" => ("Перетаскивает мышью", "Dragging with the mouse"),
        "agent_mouse_path" => (
            "Перемещает мышь по заданному пути",
            "Following a mouse path",
        ),
        "agent_input_state" => ("Проверяет состояние ввода", "Checking input state"),
        "agent_input_cancel" => ("Останавливает ввод", "Cancelling input"),
        "agent_input_test" => (
            "Проверяет совместимость ввода",
            "Testing input compatibility",
        ),
        "agent_key_hold" => ("Удерживает клавишу", "Holding a key"),
        "agent_mouse_relative" => ("Перемещает мышь", "Moving the mouse"),
        "agent_input_sequence" => (
            "Выполняет последовательность ввода",
            "Running an input sequence",
        ),
        "agent_action" | "agent_step" => match a["action"].as_str() {
            Some("type_text" | "type" | "set_value") => ("Вводит текст", "Entering text"),
            Some("click" | "point_click" | "click_at") => {
                ("Нажимает на элемент", "Clicking a control")
            }
            _ => ("Работает в окне", "Working in a window"),
        },
        "audio_capture" => ("Запрашивает запись звука", "Handling audio capture"),
        t if t.starts_with("audio_") => ("Работает со звуком", "Managing audio"),
        t if t.starts_with("workspace_") => ("Проверяет файлы", "Checking files"),
        t if t.starts_with("browser_") => ("Работает в браузере", "Using the browser"),
        t if t.starts_with("terminal_") => ("Работает с терминалом", "Using the terminal"),
        t if t.starts_with("agent_") => ("Работает с интерфейсом", "Using the desktop"),
        _ => ("Выполняет запрос MCP", "Processing MCP request"),
    }
}

struct Panel(HWND);
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
impl Panel {
    fn create() -> Option<Self> {
        let h = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                wide("STATIC").as_ptr(),
                wide("locMCP Activity").as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        (!h.is_null()).then(|| Self(h))
    }
}
fn gradient(x: i32, y: i32, w: i32, h: i32) -> u32 {
    let r = h.min(56) / 4;
    let dx = (x - x.clamp(r, w - r - 1)).abs();
    let dy = (y - y.clamp(r, h - r - 1)).abs();
    if dx * dx + dy * dy > r * r {
        return 0;
    }
    let v = (49 - 17 * x / w - 5 * y / h) as u32;
    0xff000000 | (v << 16) | ((v + 1) << 8) | (v + 6)
}
fn icon_data() -> &'static [u8] {
    let b = include_bytes!("../Image/locMCP.ico");
    let e = b[6..]
        .as_chunks::<16>()
        .0
        .iter()
        .map(|a| a.as_slice())
        .take(b[4] as usize)
        .find(|e| e[0] == 64)
        .unwrap_or(&b[6..22]);
    let start = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
    &b[start..start + u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize]
}
struct Icon(HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
const PANEL_ALPHA: u32 = 217;
const MARK: u32 = 0xff6a1e;

fn composite(base: u32, rgb: u32, coverage: u32) -> u32 {
    if coverage == 0 {
        return base;
    }
    let channel = |shift: u32| {
        let fg = ((rgb | 0xff000000) >> shift) & 255;
        let bg = (base >> shift) & 255;
        ((fg * coverage + bg * (255 - coverage) + 127) / 255) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

fn mark_alpha(pixel: u32) -> u32 {
    let red = (pixel >> 16) & 255;
    let blue = pixel & 255;
    (red.saturating_sub(blue) * 255 / 225).min(255)
}

fn sample_mark(mask: &[u32], side: i32, u: f32, v: f32) -> u32 {
    if u < 0. || v < 0. || u >= (side - 1) as f32 || v >= (side - 1) as f32 {
        return 0;
    }
    let stride = side as usize;
    let i = v as usize * stride + u as usize;
    let row = |j: usize| mask[j] as f32 * (1. - u.fract()) + mask[j + 1] as f32 * u.fract();
    (row(i) * (1. - v.fract()) + row(i + stride) * v.fract()).round() as u32
}

fn panel_font(unit: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -unit - 1,
            0,
            0,
            0,
            550,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            wide("Segoe UI").as_ptr(),
        )
    }
}
fn measure(label: &str, h: i32) -> i32 {
    unsafe {
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return h * 6;
        }
        let font = panel_font(h / 4);
        let old = SelectObject(dc, font);
        let width = label
            .lines()
            .map(|line| {
                let mut size = SIZE::default();
                let s = wide(line);
                GetTextExtentPoint32W(dc, s.as_ptr(), (s.len() - 1) as i32, &mut size);
                size.cx
            })
            .max()
            .unwrap_or(0);
        SelectObject(dc, old);
        DeleteObject(font);
        ReleaseDC(null_mut(), dc);
        width + h + h / 3
    }
}
#[derive(Clone, Copy)]
struct Style {
    note: bool,
    opacity: u8,
    ink: u32,
}
const FULL: Style = Style {
    note: false,
    opacity: 255,
    ink: 255,
};
fn frame(dc: HDC, bits: *mut u32, size: SIZE, icon: HICON, angle: f32, label: &str, style: Style) {
    let note = style.note;
    let (w, h) = (size.cx, size.cy);
    let len = (w * h) as usize;
    unsafe {
        std::slice::from_raw_parts_mut(bits, len).fill(0);
        let mut mask = Vec::new();
        if !note {
            DrawIconEx(dc, 0, 0, icon, h, h, 0, null_mut(), DI_NORMAL);
            GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(bits, len);
            mask.reserve_exact((h * h) as usize);
            for row in pixels.chunks_exact_mut(w as usize) {
                mask.extend(row[..h as usize].iter().copied().map(mark_alpha));
                row[..h as usize].fill(0);
            }
        }
        let unit = if note { h / 7 } else { h / 4 };
        let font = panel_font(unit);
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00ffffff);
        let mut area = RECT {
            left: if note { unit } else { h },
            top: if note { unit / 2 } else { 0 },
            right: w - unit,
            bottom: h,
        };
        let flags = DT_NOPREFIX
            | DT_END_ELLIPSIS
            | if note {
                DT_WORDBREAK | DT_EDITCONTROL
            } else {
                DT_SINGLELINE | DT_VCENTER
            };
        let mut main = label;
        if !note && let Some((title, detail)) = label.split_once('\n') {
            main = title;
            area.top = h / 2 - unit / 3;
            SetTextColor(dc, 0x00c3beba);
            DrawTextW(dc, wide(detail).as_mut_ptr(), -1, &mut area, flags);
            SetTextColor(dc, 0xffffff);
            area.top = unit / 3;
            area.bottom = h / 2 + unit / 3;
        }
        let mut words = wide(main);
        DrawTextW(dc, words.as_mut_ptr(), -1, &mut area, flags);
        GdiFlush();
        let pixels = std::slice::from_raw_parts_mut(bits, len);
        let (s, c) = angle.sin_cos();
        let mid = (h - 1) as f32 / 2.;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let bg = gradient(x, y, w, h);
                let mut p = if note || bg == 0 {
                    bg
                } else {
                    composite(0, bg, PANEL_ALPHA)
                };
                if !note && x < h {
                    let a = (x as f32 - mid) / 0.6;
                    let b = (y as f32 - mid) / 0.6;
                    let coverage = sample_mark(&mask, h, a * c + b * s + mid, b * c - a * s + mid);
                    p = composite(p, MARK, coverage);
                }
                pixels[i] = composite(p, 0xf7f9fa, (pixels[i] & 255) * style.ink / 255);
            }
        }
        SelectObject(dc, old);
        DeleteObject(font);
    }
}
fn paint(hwnd: HWND, r: RECT, icon: HICON, angle: f32, label: &str, style: Style) -> bool {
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
            frame(dc, bits.cast(), size, icon, angle, label, style);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: style.opacity,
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
        ok && SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) != 0
    }
}

#[derive(Default)]
struct State {
    running: BTreeMap<u64, String>,
    last: Option<(String, Instant)>,
    note: Option<(String, Instant)>,
}
impl State {
    fn finish(&mut self, id: u64, now: Instant) {
        if let Some(label) = self.running.remove(&id) {
            self.last = Some((label, now + HOLD));
        }
    }
    fn current(&mut self, now: Instant) -> Option<&str> {
        if self.note.as_ref().is_some_and(|n| now >= n.1) {
            self.note = None
        }
        self.running
            .last_key_value()
            .map(|(_, l)| l.as_str())
            .or_else(|| {
                self.last
                    .as_ref()
                    .filter(|x| now < x.1 + FADE)
                    .map(|x| x.0.as_str())
            })
    }
}
const HOLD: Duration = Duration::from_secs(3);
const FADE: Duration = Duration::from_millis(280);
#[derive(Default)]
struct Motion {
    title: String,
    measured: String,
    measured_height: i32,
    measured_width: i32,
    width: f32,
    opacity: f32,
    ink: f32,
    tick: Option<Instant>,
}
impl Motion {
    fn update(&mut self, now: Instant, next: &str, target: f32, max: i32, h: i32) -> Style {
        let dt = self
            .tick
            .replace(now)
            .map_or(0., |last| now.saturating_duration_since(last).as_secs_f32());
        if self.title.is_empty() {
            self.title = next.to_owned();
            self.ink = 1.;
        }
        if self.title != next {
            self.ink = (self.ink - dt / 0.10).max(0.);
            if self.ink == 0. {
                self.title = next.to_owned();
            }
        } else {
            self.ink = (self.ink + dt / 0.14).min(1.);
        }
        if self.measured != next || self.measured_height != h {
            self.measured_width = measure(next, h);
            self.measured_height = h;
            next.clone_into(&mut self.measured);
        }
        let desired = self.measured_width.clamp(2 * h, max.max(2 * h)) as f32;
        if self.width == 0. {
            self.width = desired;
        }
        self.width += (desired - self.width) * (1. - (-dt * 16.).exp());
        self.opacity = (self.opacity + dt / 0.18).min(target);
        let ease = |v: f32| 255. * v * v * (3. - 2. * v);
        Style {
            opacity: ease(self.opacity) as u8,
            ink: ease(self.ink) as u32,
            ..FULL
        }
    }
}
fn render(rx: mpsc::Receiver<Event>) {
    let data = icon_data();
    let icon = Icon(unsafe {
        CreateIconFromResourceEx(data.as_ptr(), data.len() as u32, 1, 0x30000, 64, 64, 0)
    });
    let born = Instant::now();
    let mut state = State::default();
    let mut motion = Motion::default();
    let (mut panel, mut tip) = (None, None);
    let mut desktop = None;
    let mut checked = None;
    loop {
        let mut ack = None;
        let delay = if panel.is_some() {
            40
        } else if tip.is_some() {
            150
        } else {
            500
        };
        match rx.recv_timeout(Duration::from_millis(delay)) {
            Ok(Event::Reset) => state = State::default(),
            Ok(Event::Start(i, l)) => {
                state.running.insert(i, l);
            }
            Ok(Event::End(i)) => state.finish(i, Instant::now()),
            Ok(Event::Clear) => state.note = None,
            Ok(Event::Note(t, ttl, reply)) => {
                state.note = Some((t, Instant::now() + Duration::from_secs(ttl)));
                ack = Some(reply);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        let now = Instant::now();
        let target = if state.running.is_empty() {
            state.last.as_ref().map_or(0., |(_, end)| {
                1. - (now.saturating_duration_since(*end).as_secs_f32() / FADE.as_secs_f32())
                    .min(1.)
            })
        } else {
            1.
        };
        let label = state
            .current(now)
            .filter(|_| ENABLED.load(Relaxed))
            .map(str::to_owned);
        if label.is_none() {
            motion = Motion::default();
        }
        if label.is_none() && state.note.is_none() {
            panel = None;
            tip = None;
            VISIBLE.store(false, Relaxed);
            checked = None;
            continue;
        }
        if checked.is_none_or(|t| now.duration_since(t) > Duration::from_millis(250)) {
            let next = crate::virtual_desktops::current_id().ok();
            if desktop != next {
                panel = None;
                tip = None;
                desktop = next;
            }
            checked = Some(now);
        }
        let mut work = RECT::default();
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
        }
        let scale = unsafe {
            let d = GetDC(null_mut());
            let dpi = GetDeviceCaps(d, LOGPIXELSX as i32);
            ReleaseDC(null_mut(), d);
            dpi.clamp(96, 288)
        };
        let px = |n: i32| n * scale / 96;
        let left = work.left + px(16);
        let top = work.top + px(16);
        let style = label.as_deref().map(|t| {
            motion.update(
                now,
                t,
                target,
                px(640).min(work.right - left - px(16)),
                px(52),
            )
        });
        let draw = |slot: &mut Option<Panel>, text: Option<&str>, style: Style| {
            let note = style.note;
            let Some(text) = text else {
                *slot = None;
                return false;
            };
            if slot.is_none() {
                *slot = Panel::create()
            }
            let y = top + if note { px(64) } else { 0 };
            let r = RECT {
                left,
                top: y,
                right: left
                    + if note {
                        px(410)
                    } else {
                        motion.width.round() as i32
                    },
                bottom: y + px(if note { 105 } else { 52 }),
            };
            slot.as_ref().is_some_and(|p| {
                paint(
                    p.0,
                    r,
                    icon.0,
                    born.elapsed().as_secs_f32() * 3.4,
                    text,
                    style,
                )
            })
        };
        let shown = draw(
            &mut panel,
            style.map(|_| motion.title.as_str()),
            style.unwrap_or(FULL),
        );
        VISIBLE.store(shown, Relaxed);
        let noted = draw(
            &mut tip,
            state.note.as_ref().map(|n| n.0.as_str()),
            Style { note: true, ..FULL },
        );
        if let Some(reply) = ack
            && (reply.send(noted).is_err() || !noted)
        {
            state.note = None;
            tip = None;
        }
    }
    VISIBLE.store(false, Relaxed);
}
#[cfg(test)]
pub(crate) fn test_panel() {
    post(Event::Start(0, "locMCP".into()));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_rotates_logo_and_passes_clicks_through() {
        unsafe {
            let data = icon_data();
            let icon = Icon(CreateIconFromResourceEx(
                data.as_ptr(),
                data.len() as u32,
                1,
                0x30000,
                64,
                64,
                0,
            ));
            assert!(!icon.0.is_null());
            let window = Panel::create().unwrap();
            let style = GetWindowLongW(window.0, GWL_EXSTYLE) as u32;
            let flags = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOPMOST;
            assert_eq!(style & flags, flags);
            let size = SIZE { cx: 344, cy: 52 };
            let dc = CreateCompatibleDC(null_mut());
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = size.cx;
            info.bmiHeader.biHeight = -size.cy;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bmp.is_null() && !bits.is_null());
            let old = SelectObject(dc, bmp);
            let draw = |angle| {
                frame(dc, bits.cast(), size, icon.0, angle, "Читает файл", FULL);
                std::slice::from_raw_parts(bits.cast::<u32>(), 344 * 52).to_vec()
            };
            let a = draw(0.);
            let b = draw(0.85);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            assert_ne!(a, b);
            assert_eq!(a[0], 0);
            assert_eq!(a[26 * 344 + 320] >> 24, PANEL_ALPHA);
            assert!(
                a.iter()
                    .enumerate()
                    .any(|(i, p)| i % 344 < 52 && *p == (0xff000000 | MARK))
            );
            assert!(
                a.iter()
                    .enumerate()
                    .any(|(i, p)| i % 344 >= 52 && *p == 0xfff7f9fa)
            );
            for y in 0..52 {
                for x in 0..52 {
                    let bg = gradient(x, y, 344, 52);
                    let p = a[(y * 344 + x) as usize];
                    if bg != 0 {
                        assert!(((p >> 16) & 255) >= ((composite(0, bg, PANEL_ALPHA) >> 16) & 255));
                    }
                }
            }
            assert!(
                a.iter()
                    .enumerate()
                    .any(|(i, p)| i % 344 > 52 && p & 255 > 160)
            );
            assert!(
                a.iter()
                    .zip(b)
                    .enumerate()
                    .all(|(i, (p, q))| i % 344 < 52 || *p == q)
            );
        }
    }
    #[test]
    fn custom_titles_and_steps() {
        let args = serde_json::json!({"activity_label":"Сборка","activity_progress":{"current":3,"total":5,"label":"Проект"}});
        assert_eq!(
            caption("terminal_start", &args, true),
            "Сборка\nЭтап 3 из 5 · Проект"
        );
        let invalid = serde_json::json!({"activity_label":"a\nb","activity_progress":{"current":6,"total":5}});
        assert_eq!(
            caption("terminal_start", &invalid, false),
            "Starting a command"
        );
        let mut m = Motion::default();
        let t = Instant::now();
        assert_eq!(m.update(t, "A", 1., 640, 52).opacity, 0);
        let short = m.width;
        assert_eq!(m.update(t + HOLD, "A", 1., 640, 52).opacity, 255);
        let mid = m.update(
            t + HOLD + Duration::from_millis(50),
            "Compiling locMCP",
            1.,
            640,
            52,
        );
        assert!(mid.ink < 255 && mid.opacity == 255 && m.width > short);
    }
    #[test]
    fn overlapping_calls_and_expiry() {
        let mut s = State::default();
        let now = Instant::now();
        s.running.insert(1, "a".into());
        s.running.insert(2, "c".into());
        s.note = Some(("test".into(), now + Duration::from_secs(2)));
        assert_eq!(s.current(now), Some("c"));
        s.finish(2, now);
        assert_eq!(s.current(now), Some("a"));
        s.finish(1, now);
        assert!(s.current(now).is_some());
        assert!(s.current(now + HOLD).is_some());
        assert!(s.current(now + HOLD + FADE).is_none() && s.note.is_none());
        assert!(note(" ", 10).is_err() && note("test", 61).is_err());
        assert!(icon_data().len() > 64);
        assert_eq!(gradient(0, 0, 344, 52), 0);
        assert_ne!(gradient(10, 26, 344, 52), gradient(324, 26, 344, 52));
    }
}
