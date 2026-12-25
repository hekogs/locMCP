use super::*;
use crate::{
    DesktopPermission,
    agent_bridge::{DESKTOP_ACTION, InvalidateOnDrop},
    physical_input as physical,
};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "agent_key_hold"
            | "agent_mouse_relative"
            | "agent_input_sequence"
            | "agent_mouse_hold"
            | "agent_mouse_drag_relative"
            | "agent_mouse_path"
            | "agent_input_state"
            | "agent_input_cancel"
            | "agent_input_test"
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    scan: u16,
    extended: bool,
}

fn parse_key(v: &Value) -> R<Key> {
    let name = v.as_str().ok_or("Expected a key")?;
    let scan = match name {
        "Space" => 0x39,
        "Shift" => 0x2a,
        "Up" => 0x48,
        "Left" => 0x4b,
        "Down" => 0x50,
        "Right" => 0x4d,
        s if s.len() == 1 => {
            let c = s.as_bytes()[0].to_ascii_uppercase();
            [
                (b"1234567890".as_slice(), 2),
                (b"QWERTYUIOP", 16),
                (b"ASDFGHJKL", 30),
                (b"ZXCVBNM", 44),
            ]
            .into_iter()
            .find_map(|(row, base)| row.iter().position(|&x| x == c).map(|i| base + i as u16))
            .ok_or("Unsupported key")?
        }
        _ => return Err("Use a letter, digit, Space, Shift or arrow".into()),
    };
    Ok(Key {
        scan,
        extended: scan >= 0x48,
    })
}
fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn button(v: &Value) -> R<Key> {
    let vk = match v.as_str() {
        Some("left") => VK_LBUTTON,
        Some("right") => VK_RBUTTON,
        Some("middle") => VK_MBUTTON,
        _ => return Err("Invalid mouse button".into()),
    };
    Ok(Key {
        scan: 0x100 + vk,
        extended: false,
    })
}
impl Key {
    fn is_button(self) -> bool {
        self.scan >= 0x100
    }
    fn event(self, up: bool) -> INPUT {
        if self.is_button() {
            let pair = match self.scan - 0x100 {
                VK_LBUTTON => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                VK_RBUTTON => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                _ => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            };
            return mouse(if up { pair.1 } else { pair.0 }, 0);
        }
        let flags = KEYEVENTF_SCANCODE
            | if self.extended {
                KEYEVENTF_EXTENDEDKEY
            } else {
                0
            }
            | if up { KEYEVENTF_KEYUP } else { 0 };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: self.scan,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }
    fn virtual_key(self) -> i32 {
        if self.is_button() {
            return (self.scan - 0x100) as i32;
        }
        let code = self.scan as u32 | if self.extended { 0xe000 } else { 0 };
        unsafe { MapVirtualKeyW(code, MAPVK_VSC_TO_VK_EX) as i32 }
    }
}

struct Step {
    wheel: i32,
    screenshot: bool,
    keys: Vec<Key>,
    dx: i32,
    dy: i32,
    ms: u64,
}
fn parse(name: &str, a: &Value) -> R<Vec<Step>> {
    if name == "agent_mouse_path" {
        let points = array(a, "points", 64)?;
        for pt in points {
            if pt.get("dx").is_none()
                || pt.get("dy").is_none()
                || pt.as_object().is_none_or(|m| m.len() != 3)
            {
                return Err("Use dx, dy and duration_ms per point".into());
            }
        }
        return parse("agent_input_sequence", &json!({"steps":points}));
    }
    if matches!(name, "agent_mouse_hold" | "agent_mouse_drag_relative") {
        let mut step = json!({"duration_ms":a["duration_ms"],"buttons":[a["button"].clone()]});
        if name == "agent_mouse_drag_relative" {
            step["dx"] = a["dx"].clone();
            step["dy"] = a["dy"].clone();
            if a["dx"] == 0 && a["dy"] == 0 {
                return Err("Drag requires displacement".into());
            }
        }
        return parse("agent_input_sequence", &json!({"steps":[step]}));
    }
    let sequence = name == "agent_input_sequence";
    let mouse = name == "agent_mouse_relative";
    let items = if sequence {
        array(a, "steps", 64)?
    } else {
        std::slice::from_ref(a)
    };
    let mut steps = Vec::new();
    let mut total = 0;
    for item in items {
        let fields = item.as_object().ok_or("Invalid input step")?;
        for k in fields.keys().map(String::as_str) {
            let ok = match k {
                "duration_ms" => true,
                "session_id" => !sequence,
                "keys" | "buttons" | "wheel" | "screenshot" => sequence,
                "key" => !mouse && !sequence,
                "dx" | "dy" => mouse || sequence,
                _ => false,
            };
            if !ok {
                return Err(format!("Unexpected input field: {k}"));
            }
        }
        let ms = num(item, "duration_ms", if mouse { 16 } else { 0 }, 5000)?;
        total += ms;
        if ms == 0 || total > 10000 {
            return Err("Use 1..5000 ms per step, up to 10000 ms per call".into());
        }
        let mut keys = Vec::new();
        if sequence {
            if let Some(v) = item.get("keys") {
                for value in v
                    .as_array()
                    .filter(|v| v.len() <= 4)
                    .ok_or("Expected at most four keys")?
                {
                    let key = parse_key(value)?;
                    if keys.contains(&key) {
                        return Err("Duplicate key".into());
                    }
                    keys.push(key);
                }
            }
        } else if !mouse {
            keys.push(parse_key(&item["key"])?);
        }
        let axis = |k: &str| -> R<i32> {
            match item.get(k) {
                None => Ok(0),
                Some(v) => v
                    .as_i64()
                    .filter(|n| (-4096..=4096).contains(n))
                    .map(|n| n as i32)
                    .ok_or_else(|| "Expected relative counts in -4096..4096".into()),
            }
        };
        let (dx, dy) = (axis("dx")?, axis("dy")?);
        if mouse && dx == 0 && dy == 0 {
            return Err("Specify nonzero dx or dy".into());
        }
        if let Some(bs) = item.get("buttons") {
            for b in bs
                .as_array()
                .filter(|v| v.len() <= 3)
                .ok_or("Invalid buttons")?
            {
                let key = button(b)?;
                if keys.contains(&key) {
                    return Err("Duplicate button".into());
                }
                keys.push(key);
            }
        }
        let wheel = axis("wheel")?;
        if wheel.abs() > 1200 {
            return Err("Wheel delta too large".into());
        }
        let screenshot = item
            .get("screenshot")
            .map(|v| v.as_bool().ok_or("Expected screenshot boolean"))
            .transpose()?
            .unwrap_or(false);
        steps.push(Step {
            keys,
            dx,
            dy,
            ms,
            wheel,
            screenshot,
        });
    }
    Ok(steps)
}

fn transition(old: &[Key], new: &[Key]) -> Vec<INPUT> {
    old.iter()
        .rev()
        .filter(|k| !new.contains(k))
        .map(|k| k.event(true))
        .chain(
            new.iter()
                .filter(|k| !old.contains(k))
                .map(|k| k.event(false)),
        )
        .collect()
}

fn schedule(steps: &[Step], mut tick: impl FnMut(u64, &[Key], &[INPUT]) -> R<()>) -> R<usize> {
    let mut held: &[Key] = &[];
    let mut at = 0;
    let mut sent = 0;
    for step in steps {
        let mut changes = transition(held, &step.keys);
        if step.wheel != 0 {
            changes.push(mouse(MOUSEEVENTF_WHEEL, step.wheel));
        }
        let parts = step.ms.div_ceil(10);
        for i in 0..parts {
            let part = |n: i32| {
                let n = n as i64;
                (n * (i + 1) as i64 / parts as i64 - n * i as i64 / parts as i64) as i32
            };
            let (dx, dy) = (part(step.dx), part(step.dy));
            if dx != 0 || dy != 0 {
                changes.push(INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            dwFlags: MOUSEEVENTF_MOVE,
                            ..Default::default()
                        },
                    },
                });
            }
            tick(at + step.ms * i / parts, held, &changes)?;
            sent += changes.len();
            held = &step.keys;
            changes.clear();
        }
        at += step.ms;
    }
    let ups = transition(held, &[]);
    tick(at, held, &ups)?;
    Ok(sent + ups.len())
}

struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
struct Cleanup<F: FnMut()>(F);
impl<F: FnMut()> Drop for Cleanup<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn foreground(window: (usize, u32)) -> R<()> {
    unsafe {
        let h = GetForegroundWindow();
        let mut pid = 0;
        if h.is_null()
            || h as usize != window.0
            || GetWindowThreadProcessId(h, &mut pid) == 0
            || pid != window.1
            || IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || IsWindowEnabled(h) == 0
        {
            return Err("TARGET_NOT_FOREGROUND".into());
        }
    }
    Ok(())
}

fn idle(owned: &[Key]) -> R<()> {
    for vk in 1..=254 {
        if unsafe { GetAsyncKeyState(vk) } >= 0 {
            continue;
        }
        if !owned
            .iter()
            .any(|key| key.virtual_key() == vk || (key.scan == 0x2a && vk == VK_SHIFT as i32))
        {
            return Err("USER_INPUT_ACTIVE".into());
        }
    }
    Ok(())
}

fn guarded_schedule(
    steps: &[Step],
    tick: impl FnMut(u64, &[Key], &[INPUT]) -> R<()>,
    release: impl FnMut(),
) -> R<usize> {
    let _release = Cleanup(release);
    schedule(steps, tick)
}

struct Worker {
    access: Access,
    window: (usize, u32),
    client: crate::agent_bridge::Client,
    generation: u64,
    stop: Arc<AtomicBool>,
    pointer: Option<crate::desktop_extras::Ticket>,
    shortcuts: Option<crate::desktop_extras::Ticket>,
    drag: Option<crate::desktop_extras::Ticket>,
    session: String,
}
impl Worker {
    fn check(&self) -> R<()> {
        if self.stop.load(Ordering::Acquire) || self.generation != physical::generation() {
            return Err("INPUT_CANCELLED".into());
        }
        self.access.check()?;
        if !self.client.active()
            || self.access.mode != Mode::Unlock
            || !self.access.server.mode_desktop.load(Ordering::Acquire)
            || self.drag.as_ref().is_some_and(|p| !p.active())
            || self.pointer.as_ref().is_some_and(|p| !p.active())
            || self.shortcuts.as_ref().is_some_and(|p| !p.active())
        {
            return Err("Input permission revoked".into());
        }
        foreground(self.window)
    }
    fn pointer_target(&self) -> R<()> {
        unsafe {
            let mut p = windows_sys::Win32::Foundation::POINT::default();
            if GetCursorPos(&mut p) == 0
                || GetAncestor(WindowFromPoint(p), GA_ROOT) as usize != self.window.0
            {
                return Err("Pointer must remain over the approved window".into());
            }
        }
        Ok(())
    }
    fn send(&self, events: &[INPUT]) -> R<()> {
        if events.is_empty() {
            return Ok(());
        }
        self.check()?;
        if events.iter().any(|e| {
            e.r#type == INPUT_MOUSE
                && unsafe { e.Anonymous.mi.dwFlags }
                    & (MOUSEEVENTF_LEFTDOWN
                        | MOUSEEVENTF_RIGHTDOWN
                        | MOUSEEVENTF_MIDDLEDOWN
                        | MOUSEEVENTF_WHEEL)
                    != 0
        }) {
            self.pointer_target()?;
        }
        if physical::send_current(events, self.generation) != events.len() {
            return Err("Input cancelled or incomplete".into());
        }
        Ok(())
    }
    fn wait(&self, due: Instant, held: &[Key]) -> R<()> {
        loop {
            self.check()?;
            if physical::moving() {
                return Err("USER_MOUSE_ACTIVE".into());
            }
            idle(held)?;
            if held.iter().any(|k| k.is_button()) {
                self.pointer_target()?;
            }
            let delay = due.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                return Ok(());
            }
            std::thread::sleep(delay.min(Duration::from_millis(10)));
        }
    }
    fn capture(&self, lock: &crate::agent_bridge::DesktopGuard, held: &[Key]) -> R<Vec<u8>> {
        self.check()?;
        let rx = self.client.timed_frame(lock)?;
        let start = Instant::now();
        loop {
            self.wait(Instant::now(), held)?;
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(frame) => {
                    self.check()?;
                    return frame;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if start.elapsed()
                        < Duration::from_millis(if held.is_empty() { 1500 } else { 250 }) => {}
                _ => return Err("Window capture interrupted".into()),
            }
        }
    }
    fn execute(self, steps: &[Step], options: Options) -> R<Value> {
        self.check()?;
        let info = self.client.call("agent_window_info".into(), json!({}))?;
        if info["foreground"] != true {
            return Err("TARGET_NOT_FOREGROUND".into());
        }
        let lock = DESKTOP_ACTION
            .try_lock()
            .map_err(|_| "GUI coordinator busy")?;
        self.access.server.extensions.guard.check()?;
        physical::check()?;
        self.check()?;
        idle(&[])?;
        let active = &self.access.server.extensions.active_input;
        *active.lock().map_err(|_| "Input registry busy")? =
            Some((self.session.clone(), self.stop.clone()));
        let _remove = Cleanup(|| {
            active.lock().unwrap_or_else(|e| e.into_inner()).take();
        });
        let _invalidate = InvalidateOnDrop(true);
        let baseline = if options.stop.is_some() || options.verify.is_some() {
            Some(frames::Sample::read(&self.capture(&lock, &[])?)?)
        } else {
            None
        };
        let start = Instant::now();
        let mut completed = 0;
        let mut end = steps[0].ms;
        let mut saved = Vec::new();
        let mut bytes = 0;
        let mut next_check = 100;
        let mut stopped = None;
        let mut count = 0;
        let mut overhead = Duration::ZERO;
        let result = guarded_schedule(
            steps,
            |at, held, events| {
                let due = start + Duration::from_millis(at) + overhead;
                self.wait(due, held)?;
                if due.elapsed() > Duration::from_millis(100) {
                    return Err("Input timing interrupted".into());
                }
                let boundary = at == end;
                let mut continuing = held.to_vec();
                let mut events = events;
                if boundary {
                    let next = steps
                        .get(completed + 1)
                        .map_or(&[][..], |s| s.keys.as_slice());
                    continuing.retain(|k| next.contains(k));
                    let released = held.len() - continuing.len();
                    self.send(&events[..released])?;
                    count += released;
                    events = &events[released..];
                    completed += 1;
                    if let Some(s) = steps.get(completed) {
                        end += s.ms;
                    }
                }
                let grab = boundary && steps[completed - 1].screenshot;
                let check = options.stop.is_some() && (at >= next_check || boundary);
                if check || grab {
                    let stamp = start.elapsed().as_millis();
                    let before = Instant::now();
                    let bmp = self.capture(&lock, &continuing)?;
                    let duration = before.elapsed();
                    if continuing.is_empty() {
                        overhead += duration;
                    }
                    if check {
                        let ratio = baseline.as_ref().ok_or("No baseline")?.diff(&bmp)?;
                        if options.stop.is_some_and(|c| c.matches(ratio)) {
                            stopped = Some((at, ratio))
                        }
                        next_check = at + 100;
                    }
                    if grab {
                        bytes += bmp.len();
                        if bytes > 96 << 20 {
                            return Err("Step frames exceed the capture budget".into());
                        }
                        saved.push((completed, stamp, bmp));
                    }
                    if stopped.is_some() {
                        return Err("Visual stop".into());
                    }
                    if !continuing.is_empty() && due.elapsed() > Duration::from_millis(100) {
                        return Err("Capture too slow for held input".into());
                    }
                }
                self.send(events)?;
                count += events.len();
                Ok(())
            },
            physical::release_owned,
        );
        if stopped.is_none() {
            result.map_err(|e| format!("{e}. Input may be partial. Observe before retrying."))?;
        }
        self.check()?;
        if !physical::owned_released() {
            return Err("Could not confirm input release".into());
        }
        let mut report = json!({"steps":completed,"planned_steps":steps.len(),"events_sent":count,
            "duration_ms":steps.iter().map(|s|s.ms).sum::<u64>(),"elapsed_ms":start.elapsed().as_millis(),
            "released":true,"stopped_early":stopped.is_some()});
        if let Some((at, ratio)) = stopped {
            report["stop"] = json!({"at_ms":at,"changed_percent":ratio});
        }
        if let Some(condition) = options.verify {
            self.wait(Instant::now() + Duration::from_millis(options.settle), &[])?;
            let ratio = baseline
                .as_ref()
                .ok_or("No baseline")?
                .diff(&self.capture(&lock, &[])?)?;
            report["changed_percent"] = json!(ratio);
            report["verified"] = json!(condition.matches(ratio));
            if options.probe {
                report["observation"] = json!(if condition.matches(ratio) {
                    "visual_change"
                } else {
                    "inconclusive"
                });
                report["probe_sent"] = json!(true);
                report.as_object_mut().unwrap().remove("verified");
            }
        }
        if !saved.is_empty() {
            let mut images = frames::Images::default();
            for (index, stamp, bmp) in saved {
                self.check()?;
                images.push(
                    &crate::capture::bmp_to_png(&bmp)?,
                    json!({"after_step":index,"start_ms":stamp}),
                )?;
            }
            images.attach(&mut report);
        }
        self.check()?;
        Ok(report)
    }
}
struct Options {
    stop: Option<frames::Condition>,
    verify: Option<frames::Condition>,
    settle: u64,
    probe: bool,
}
fn down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}
fn state(x: &Access, session: &str, window: (usize, u32), cancel: bool) -> R<Value> {
    x.check()?;
    let slot = x
        .server
        .extensions
        .active_input
        .lock()
        .map_err(|_| "Input registry busy")?;
    let token = slot
        .as_ref()
        .filter(|(id, _)| id == session)
        .map(|(_, t)| t);
    if cancel {
        if let Some(stop) = token {
            stop.store(true, Ordering::Release);
            physical::cancel();
        }
        return Ok(json!({"cancelled":token.is_some(),"released":physical::owned_released()}));
    }
    foreground(window)?;
    let keys: Vec<_> = [
        "W", "A", "S", "D", "Up", "Down", "Left", "Right", "Shift", "Space",
    ]
    .into_iter()
    .filter(|n| parse_key(&json!(n)).is_ok_and(|k| down(k.virtual_key() as u16)))
    .collect();
    let buttons: Vec<_> = [
        ("left", VK_LBUTTON),
        ("right", VK_RBUTTON),
        ("middle", VK_MBUTTON),
    ]
    .into_iter()
    .filter_map(|(n, k)| down(k).then_some(n))
    .collect();
    foreground(window)?;
    Ok(
        json!({"keys_down":keys,"buttons_down":buttons,"sequence_active":token.is_some_and(|t|!t.load(Ordering::Acquire)),"mouse_active":physical::moving()}),
    )
}
pub(super) async fn run(x: &Access, name: &str, a: &Value) -> R<Value> {
    let mut args = a.clone();
    let session = string(a, "session_id")?;
    let window = x
        .server
        .agent
        .lock()
        .map_err(|_| "Session busy")?
        .get(session)
        .filter(|g| g.foreground_input() && g.active())
        .ok_or("Window input not approved")?
        .window();
    if matches!(name, "agent_input_state" | "agent_input_cancel") {
        return state(x, session, window, name == "agent_input_cancel");
    }
    let client = x.client(session)?;
    let probe = name == "agent_input_test";
    if probe {
        let enabled = a
            .get("probe")
            .map(|b| b.as_bool().ok_or("Expected probe boolean"))
            .transpose()?
            .unwrap_or(false);
        if !enabled {
            let focused = foreground(window).is_ok();
            let pointer = x.server.extras.ticket(DesktopPermission::Pointer).active();
            let keys = x
                .server
                .extras
                .ticket(DesktopPermission::Shortcuts)
                .active();
            let available = focused
                && idle(&[]).is_ok()
                && physical::check().is_ok()
                && x.server.extensions.guard.check().is_ok();
            return Ok(
                json!({"foreground":focused,"keyboard_ready":available&&keys,"pointer_ready":available&&pointer,"screenshots":client.screenshots(),"probe_sent":false,"compatibility":"unverified"}),
            );
        }
        args = json!({"steps":[{"dx":12,"duration_ms":120}],"verify":{"condition":"changed","percent":1},"settle_ms":200});
    }
    let steps = parse(if probe { "agent_input_sequence" } else { name }, &args)?;
    let options = Options {
        stop: frames::Condition::read(&args, "stop_when")?,
        verify: frames::Condition::read(&args, "verify")?,
        settle: num(&args, "settle_ms", 150, 2000)?,
        probe,
    };
    let shots = steps.iter().filter(|s| s.screenshot).count();
    if shots > 8 {
        return Err("At most eight step screenshots".into());
    }
    if (shots > 0 || options.stop.is_some() || options.verify.is_some()) && !client.screenshots() {
        return Err("Window screenshot permission required".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(stop.clone());
    let worker = Worker {
        access: x.clone(),
        window,
        client,
        session: session.to_owned(),
        drag: steps
            .iter()
            .any(|s| s.keys.iter().any(|k| k.is_button()) && (s.dx != 0 || s.dy != 0))
            .then(|| x.server.extras.ticket(DesktopPermission::Drag)),
        stop,
        generation: physical::generation(),
        pointer: steps
            .iter()
            .any(|s| s.dx != 0 || s.dy != 0 || s.wheel != 0 || s.keys.iter().any(|k| k.is_button()))
            .then(|| x.server.extras.ticket(DesktopPermission::Pointer)),
        shortcuts: steps
            .iter()
            .any(|s| s.keys.iter().any(|k| !k.is_button()))
            .then(|| x.server.extras.ticket(DesktopPermission::Shortcuts)),
    };
    tokio::task::spawn_blocking(move || worker.execute(&steps, options))
        .await
        .map_err(|_| "Input worker failed")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_sequences_and_paths() {
        for button in ["left", "middle", "right"] {
            let hold = parse(
                "agent_mouse_hold",
                &json!({"button":button,"duration_ms":40}),
            )
            .unwrap();
            assert!(hold[0].keys[0].is_button());
            let drag = parse(
                "agent_mouse_drag_relative",
                &json!({"button":button,"dx":-12,"dy":8,"duration_ms":45}),
            )
            .unwrap();
            assert_eq!(drag[0].keys, hold[0].keys);
        }
        assert!(
            parse(
                "agent_mouse_hold",
                &json!({"button":"extra","duration_ms":1})
            )
            .is_err()
        );
        let path=parse("agent_mouse_path",&json!({"points":[{"dx":7,"dy":-1,"duration_ms":18},{"dx":-6,"dy":8,"duration_ms":42}]})).unwrap();
        let mut sum = (0, 0);
        schedule(&path, |_, _, ev| {
            for e in ev {
                assert_eq!(e.r#type, INPUT_MOUSE);
                let m = unsafe { e.Anonymous.mi };
                sum.0 += m.dx;
                sum.1 += m.dy;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(sum, (1, 7));
        let mixed=parse("agent_input_sequence",&json!({"steps":[{"keys":["W"],"buttons":["left"],"wheel":-120,"duration_ms":30,"screenshot":true},{"keys":["W"],"buttons":["left"],"duration_ms":40}]})).unwrap();
        assert!(mixed[0].screenshot);
        schedule(&mixed, |t, held, ev| {
            match t {
                0 => {
                    assert_eq!(ev.len(), 3);
                    assert_eq!(ev[2].r#type, INPUT_MOUSE);
                    assert_eq!(unsafe { ev[2].Anonymous.mi.mouseData } as i32, -120);
                }
                70 => assert_eq!(ev.len(), 2),
                _ => {
                    assert_eq!(held.len(), 2);
                    assert!(ev.is_empty());
                }
            }
            Ok(())
        })
        .unwrap();
    }
    #[test]
    fn holds_use_physical_positions_and_extended_arrows() {
        for (name, scan) in [
            ("W", 17),
            ("a", 30),
            ("s", 31),
            ("D", 32),
            ("Shift", 42),
            ("Space", 57),
            ("Up", 72),
            ("0", 11),
        ] {
            let steps = parse("agent_key_hold", &json!({"key":name,"duration_ms":800})).unwrap();
            let mut seen = Vec::new();
            let n = schedule(&steps, |at, _, ev| {
                for e in ev {
                    assert_eq!(e.r#type, INPUT_KEYBOARD);
                    let k = unsafe { e.Anonymous.ki };
                    assert_eq!(k.wVk, 0);
                    assert_eq!(k.wScan, scan);
                    assert_ne!(k.dwFlags & KEYEVENTF_SCANCODE, 0);
                    assert_eq!(k.dwFlags & KEYEVENTF_EXTENDEDKEY != 0, name == "Up");
                    seen.push((at, k.dwFlags & KEYEVENTF_KEYUP != 0));
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(n, 2);
            assert_eq!(seen, [(0, false), (800, true)]);
        }
    }
    #[test]
    fn simultaneous_camera_motion_never_represses_held_keys() {
        let a = json!({"steps":[{"keys":["W"],"duration_ms":500},{"keys":["W","D"],"dx":-91,"dy":7,"duration_ms":303},{"duration_ms":100}]});
        let steps = parse("agent_input_sequence", &a).unwrap();
        let mut keys = Vec::new();
        let mut pos = (0, 0);
        let mut last = 0;
        schedule(&steps, |at, _, ev| {
            assert!(at >= last && at - last <= 10);
            last = at;
            for e in ev {
                if e.r#type == INPUT_KEYBOARD {
                    let k = unsafe { e.Anonymous.ki };
                    keys.push((at, k.wScan, k.dwFlags & KEYEVENTF_KEYUP != 0));
                } else {
                    assert!((500..803).contains(&at));
                    let m = unsafe { e.Anonymous.mi };
                    assert_eq!(m.dwFlags, MOUSEEVENTF_MOVE);
                    pos.0 += m.dx;
                    pos.1 += m.dy;
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(pos, (-91, 7));
        assert_eq!(last, 903);
        assert_eq!(
            keys,
            [
                (0, 17, false),
                (500, 32, false),
                (803, 32, true),
                (803, 17, true)
            ]
        );
    }
    #[test]
    fn interrupts_stop_the_plan_and_release_once() {
        let steps = parse(
            "agent_input_sequence",
            &json!({"steps":[{"keys":["W"],"duration_ms":450},{"keys":["D"],"duration_ms":500}]}),
        )
        .unwrap();
        for reason in [
            "TARGET_NOT_FOREGROUND",
            "USER_INPUT_ACTIVE",
            "INPUT_CANCELLED",
            "USER_MOUSE_ACTIVE",
        ] {
            let mut released = 0;
            let mut sent = 0;
            let r = guarded_schedule(
                &steps,
                |at, held, events| {
                    if at >= 30 {
                        assert_eq!(held[0].scan, 17);
                        return Err(reason.to_owned());
                    }
                    sent += events.len();
                    Ok(())
                },
                || released += 1,
            );
            assert_eq!(r, Err(reason.to_owned()));
            assert_eq!((sent, released), (1, 1));
        }
        let stopped = Arc::new(AtomicBool::new(false));
        drop(Cancel(stopped.clone()));
        assert!(stopped.load(Ordering::Acquire));
    }
    #[test]
    fn malformed_and_unbounded_inputs_fail_before_delivery() {
        for a in [
            json!({"key":"W"}),
            json!({"key":"W","duration_ms":0}),
            json!({"key":"W","duration_ms":5001}),
            json!({"key":"Win","duration_ms":1}),
            json!({"key":"Ctrl+A","duration_ms":1}),
        ] {
            assert!(parse("agent_key_hold", &a).is_err());
        }
        for a in [
            json!({}),
            json!({"dx":0}),
            json!({"dx":-4097}),
            json!({"dy":0.2}),
            json!({"dy":1,"duration_ms":0}),
        ] {
            assert!(parse("agent_mouse_relative", &a).is_err());
        }
        assert_eq!(
            parse("agent_mouse_relative", &json!({"dy":-5})).unwrap()[0].ms,
            16
        );
        for steps in [
            json!([]),
            json!([{"duration_ms":10},{"duration_ms":500,"keys":["W","w"]}]),
            json!([{"duration_ms":1,"keys":["A","B","C","D","E"]}]),
            json!([{"duration_ms":1,"key":"W"}]),
            json!([{"duration_ms":5000},{"duration_ms":5000},{"duration_ms":1}]),
            json!(vec![json!({"duration_ms":1}); 65]),
        ] {
            assert!(parse("agent_input_sequence", &json!({"steps":steps})).is_err());
        }
    }
}
