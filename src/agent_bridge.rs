#![cfg(windows)]
use crate::{
    agent::{Action, Session},
    policy::Mode,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0},
    System::{
        Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE},
        Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
};

struct SharedCoordinator {
    mutex: usize,
    _mapping: usize,
    epoch: usize,
}
static SHARED: std::sync::OnceLock<Option<SharedCoordinator>> = std::sync::OnceLock::new();
fn shared() -> Option<&'static SharedCoordinator> {
    SHARED
        .get_or_init(|| unsafe {
            let mutex_name: Vec<u16> = "Local\\locMCP.GUI.Coordinator.v1"
                .encode_utf16()
                .chain([0])
                .collect();
            let epoch_name: Vec<u16> = "Local\\locMCP.GUI.Epoch.v1"
                .encode_utf16()
                .chain([0])
                .collect();
            let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
            if mutex.is_null() {
                return None;
            }
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                8,
                epoch_name.as_ptr(),
            );
            if mapping.is_null() {
                CloseHandle(mutex);
                return None;
            }
            let view = MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, 8);
            if view.Value.is_null() {
                CloseHandle(mapping);
                CloseHandle(mutex);
                return None;
            }
            Some(SharedCoordinator {
                mutex: mutex as usize,
                _mapping: mapping as usize,
                epoch: view.Value as usize,
            })
        })
        .as_ref()
}
impl SharedCoordinator {
    fn epoch(&self) -> &AtomicU64 {
        unsafe { &*(self.epoch as *const AtomicU64) }
    }
}
pub(crate) struct DesktopCoordinator;
pub(crate) static DESKTOP_ACTION: DesktopCoordinator = DesktopCoordinator;
static LOCAL_ACTION: Mutex<()> = Mutex::new(());
pub(crate) struct DesktopGuard {
    shared: &'static SharedCoordinator,
    _local: std::sync::MutexGuard<'static, ()>,
}
impl DesktopCoordinator {
    pub(crate) fn try_lock(&self) -> Result<DesktopGuard, ()> {
        let local = LOCAL_ACTION.try_lock().map_err(|_| ())?;
        let s = shared().ok_or(())?;
        let result = unsafe { WaitForSingleObject(s.mutex as _, 0) };
        if result == WAIT_ABANDONED {
            s.epoch().fetch_add(1, Ordering::AcqRel);
        } else if result != WAIT_OBJECT_0 {
            return Err(());
        }
        Ok(DesktopGuard {
            shared: s,
            _local: local,
        })
    }
}
impl Drop for DesktopGuard {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.shared.mutex as _);
        }
    }
}
pub(crate) fn observation_epoch() -> u64 {
    shared().map_or(u64::MAX, |s| s.epoch().load(Ordering::Acquire))
}
pub(crate) struct InvalidateOnDrop(pub bool);
impl Drop for InvalidateOnDrop {
    fn drop(&mut self) {
        if self.0
            && let Some(s) = shared()
        {
            s.epoch().fetch_add(1, Ordering::AcqRel);
        }
    }
}

type TimedFrame = Result<Vec<u8>, String>;
struct Request {
    frame: Option<mpsc::Sender<TimedFrame>>,
    pause: Option<Arc<crate::input_pause::Guard>>,
    shortcuts: Option<crate::desktop_extras::Ticket>,
    clipboard_grant: u64,
    name: String,
    args: Value,
    reply: mpsc::Sender<Result<Value, String>>,
}
#[derive(Clone)]
pub(crate) struct Client {
    pub(crate) pause: Option<Arc<crate::input_pause::Guard>>,
    pub(crate) shortcuts: Option<crate::desktop_extras::Ticket>,
    tx: mpsc::SyncSender<Request>,
    revoked: Arc<AtomicBool>,
    screenshots: bool,
    foreground_input: bool,
    clipboard: Arc<AtomicU64>,
}
pub struct Grant {
    client: Client,
    title: String,
    window: (usize, u32),
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.client.revoked.store(true, Ordering::Release);
    }
}
impl Grant {
    pub fn open_local(
        title: String,
        mode: Arc<Mutex<Mode>>,
        screenshots: bool,
        foreground_input: bool,
        clipboard: bool,
    ) -> Result<Self, String> {
        Self::open_local_with_cursor(
            title,
            mode,
            screenshots,
            foreground_input,
            clipboard,
            Default::default(),
        )
    }
    pub(crate) fn open_local_with_cursor(
        title: String,
        mode: Arc<Mutex<Mode>>,
        screenshots: bool,
        foreground_input: bool,
        clipboard: bool,
        cursor: crate::agent_cursor::Control,
    ) -> Result<Self, String> {
        Self::open_target(
            title,
            None,
            mode,
            screenshots,
            foreground_input,
            Arc::new(AtomicU64::new(u64::from(clipboard))),
            cursor,
        )
    }
    pub(crate) fn open_discovered(
        target: crate::desktop::Target,
        mode: Arc<Mutex<Mode>>,
        screenshots: bool,
        foreground_input: bool,
        clipboard: Arc<AtomicU64>,
        cursor: crate::agent_cursor::Control,
    ) -> Result<Self, String> {
        Self::open_target(
            target.info.title.clone(),
            Some(target),
            mode,
            screenshots,
            foreground_input,
            clipboard,
            cursor,
        )
    }
    fn open_target(
        title: String,
        discovered: Option<crate::desktop::Target>,
        mode: Arc<Mutex<Mode>>,
        screenshots: bool,
        foreground_input: bool,
        clipboard: Arc<AtomicU64>,
        cursor: crate::agent_cursor::Control,
    ) -> Result<Self, String> {
        if !mode.lock().map_err(|_| "MODE_UNAVAILABLE")?.can_control() {
            return Err("Full mode required".into());
        }
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let revoked = Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let access = clipboard.clone();
        let target = title.clone();
        let worker = std::thread::Builder::new()
            .name("locmcp-uia".into())
            .spawn(move || {
                let opened = match discovered.as_ref() {
                    Some(window) => Session::open_discovered(window, foreground_input),
                    None => Session::open_with_input(&target, foreground_input),
                };
                let mut session = match opened {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                session.cursor = cursor;
                if ready_tx.send(Ok(session.bound_window())).is_err() {
                    return;
                }
                let mut trace = crate::agent_trace::Trace::default();
                while !flag.load(Ordering::Acquire)
                    && mode.lock().is_ok_and(|m| m.can_control())
                    && session.window_alive()
                {
                    let req = match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(r) => r,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    let allowed =
                        !flag.load(Ordering::Acquire) && mode.lock().is_ok_and(|m| m.can_control());
                    if let Some(frame) = req.frame {
                        let result = if allowed && screenshots && foreground_input {
                            session.screenshot_bmp()
                        } else {
                            Err("Window capture not permitted".into())
                        };
                        let _ = frame.send(result);
                        continue;
                    }
                    let result = if allowed {
                        let start = Instant::now();
                        session.shortcuts = req.shortcuts;
                        let result = if req.name == "agent_trace" {
                            trace.page(&req.args)
                        } else if req.name == "agent_ocr" {
                            read_window_text(&session, &req.args, screenshots, || {
                                !flag.load(Ordering::Acquire)
                                    && mode.lock().is_ok_and(|m| m.can_control())
                            })
                        } else {
                            let _guard = match DESKTOP_ACTION.try_lock() {
                                Ok(g) => g,
                                Err(_) => {
                                    let _ = req.reply.send(Err(
                                        "GUI coordinator busy; retry with a fresh observation"
                                            .into(),
                                    ));
                                    continue;
                                }
                            };
                            let _invalidate = InvalidateOnDrop(matches!(
                                req.name.as_str(),
                                "agent_action"
                                    | "agent_action_batch"
                                    | "agent_window_action"
                                    | "agent_clipboard_write"
                                    | "agent_clipboard_clear"
                            ));
                            if flag.load(Ordering::Acquire)
                                || !mode.lock().is_ok_and(|m| m.can_control())
                            {
                                Err("AGENT_REVOKED".into())
                            } else if req.name == "agent_action"
                                && req.args["require_foreground"] == true
                                && !session.window_info().is_ok_and(|v| v["foreground"] == true)
                            {
                                Err("TARGET_NOT_FOREGROUND".into())
                            } else if req.name == "agent_action_batch" {
                                session.mixed_batch(&req.args["steps"], true, || {
                                    req.pause.as_ref().is_none_or(|g| g.check().is_ok())
                                        && !flag.load(Ordering::Acquire)
                                        && mode.lock().is_ok_and(|m| m.can_control())
                                })
                            } else if req.name == "agent_action"
                                && req.args["action"] == "drag_to_point"
                            {
                                if req
                                    .args
                                    .get("coordinate_space")
                                    .is_some_and(|space| space != "screen")
                                {
                                    Err("Desktop icon drag_to_point requires screen coordinates"
                                        .into())
                                } else {
                                    session.drag_to_point(&req.args, || {
                                        !flag.load(Ordering::Acquire)
                                            && mode.lock().is_ok_and(|m| m.can_control())
                                    })
                                }
                            } else if req.name == "agent_window_action" {
                                req.args["operation"]
                                    .as_str()
                                    .ok_or("Missing operation".into())
                                    .and_then(|operation| {
                                        session.window_action_report(operation, &req.args, || {
                                            !flag.load(Ordering::Acquire)
                                                && mode.lock().is_ok_and(|m| m.can_control())
                                        })
                                    })
                            } else if req.name == "__agent_wait_probe" {
                                crate::agent_wait::Wait::parse(&req.args)
                                    .and_then(|wait| session.wait_probe(&wait))
                            } else if matches!(
                                req.name.as_str(),
                                "agent_clipboard_read"
                                    | "agent_clipboard_write"
                                    | "agent_clipboard_clear"
                            ) {
                                crate::clipboard::execute(&req.name, &req.args, || {
                                    if req.clipboard_grant & 1 == 0
                                        || access.load(Ordering::Acquire) != req.clipboard_grant
                                        || flag.load(Ordering::Acquire)
                                        || !mode.lock().is_ok_and(|m| m.can_control())
                                    {
                                        return Err(
                                            "System clipboard access not approved locally".into()
                                        );
                                    }
                                    if session.window_info()?["foreground"] != true {
                                        return Err("TARGET_NOT_FOREGROUND".into());
                                    }
                                    Ok(())
                                })
                            } else {
                                execute(&mut session, &req.name, &req.args, screenshots)
                            }
                        };
                        if req.name != "agent_trace" && req.name != "__agent_wait_probe" {
                            trace.record(
                                &req.name,
                                result.as_ref().is_ok_and(|v| {
                                    v["complete"] != false && v["verified"] != false
                                }),
                                start.elapsed().as_millis() as u64,
                            );
                        }
                        result
                    } else {
                        Err("AGENT_REVOKED".into())
                    };
                    let _ = req.reply.send(result);
                    if !allowed {
                        break;
                    }
                }
                flag.store(true, Ordering::Release);
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(window)) => Ok(Self {
                client: Client {
                    shortcuts: None,
                    pause: None,
                    tx,
                    revoked,
                    screenshots,
                    foreground_input,
                    clipboard,
                },
                title,
                window,
                worker: Some(worker),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                revoked.store(true, Ordering::Release);
                Err("Agent startup timed out".into())
            }
        }
    }
    pub(crate) fn revoke(&self) {
        self.client.revoked.store(true, Ordering::Release);
    }
    pub(crate) fn retire(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.revoke();
        self.worker.take()
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub(crate) fn window(&self) -> (usize, u32) {
        self.window
    }
    pub fn active(&self) -> bool {
        self.client.active()
    }
    pub fn screenshots(&self) -> bool {
        self.client.screenshots
    }
    pub fn foreground_input(&self) -> bool {
        self.client.foreground_input
    }
    pub fn clipboard(&self) -> bool {
        self.client.clipboard.load(Ordering::Acquire) & 1 == 1
    }
    pub(crate) fn client(&self) -> Client {
        self.client.clone()
    }
}
impl Client {
    pub(crate) fn timed_frame(
        &self,
        _guard: &DesktopGuard,
    ) -> Result<mpsc::Receiver<TimedFrame>, String> {
        if !self.screenshots || !self.foreground_input || !self.active() {
            return Err("Window capture not approved".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Request {
                frame: Some(tx),
                pause: None,
                shortcuts: None,
                clipboard_grant: 0,
                name: "agent_screenshot".into(),
                args: Value::Null,
                reply: mpsc::channel().0,
            })
            .map_err(|_| "AGENT_BUSY_OR_CLOSED")?;
        Ok(rx)
    }
    pub(crate) fn screenshots(&self) -> bool {
        self.screenshots
    }
    pub fn active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
    }
    pub fn call(&self, name: String, args: Value) -> Result<Value, String> {
        if !self.active() {
            return Err("AGENT_REVOKED".into());
        }
        let (tx, rx) = mpsc::channel();
        if matches!(
            name.as_str(),
            "agent_action" | "agent_window_action" | "agent_action_batch"
        ) && let Some(g) = &self.pause
        {
            g.check()?;
        }
        let confirms_close = name == "agent_window_action" && args["operation"] == "close";
        let reads_clipboard = name == "agent_clipboard_read";
        let clipboard_grant = self.clipboard.load(Ordering::Acquire);
        self.tx
            .try_send(Request {
                pause: self.pause.clone(),
                shortcuts: self.shortcuts.clone(),
                clipboard_grant,
                name,
                args,
                frame: None,
                reply: tx,
            })
            .map_err(|_| "AGENT_BUSY_OR_CLOSED")?;
        match rx.recv_timeout(Duration::from_secs(8)) {
            Ok(_)
                if reads_clipboard && self.clipboard.load(Ordering::Acquire) != clipboard_grant =>
            {
                Err("Clipboard permission changed".into())
            }
            Ok(r)
                if self.active()
                    || (confirms_close
                        && r.as_ref()
                            .is_ok_and(|v| v["closed"] == true && v["verified"] == true)) =>
            {
                r
            }
            Ok(_) => Err("AGENT_REVOKED".into()),
            Err(_) => {
                self.revoked.store(true, Ordering::Release);
                Err("AGENT_TIMEOUT; grant revoked, action outcome unknown".into())
            }
        }
    }
}
static OCR_SLOT: Mutex<()> = Mutex::new(());

fn ocr_options(args: &Value) -> Result<(Option<crate::ocr::Region>, Option<&str>), String> {
    let obj = args.as_object().ok_or("OCR_INVALID_ARGUMENTS")?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "session_id" | "region" | "language"))
    {
        return Err("OCR_INVALID_ARGUMENTS".into());
    }
    if obj
        .get("session_id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("OCR_EXPLICIT_SESSION_REQUIRED".into());
    }
    let region = obj
        .get("region")
        .map(|value| serde_json::from_value::<crate::ocr::Region>(value.clone()))
        .transpose()
        .map_err(|_| "OCR_INVALID_REGION")?;
    if let Some(r) = &region
        && (r.width == 0
            || r.height == 0
            || r.x.checked_add(r.width).is_none_or(|v| v > 4096)
            || r.y.checked_add(r.height).is_none_or(|v| v > 4096)
            || u64::from(r.width) * u64::from(r.height) > 8_000_000)
    {
        return Err("OCR_INVALID_REGION".into());
    }
    let language = match obj.get("language") {
        None => None,
        Some(v) => {
            let tag = v.as_str().ok_or("OCR_INVALID_LANGUAGE")?;
            if tag.is_empty()
                || tag.len() > 64
                || !tag
                    .split('-')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
            {
                return Err("OCR_INVALID_LANGUAGE".into());
            }
            Some(tag)
        }
    };
    Ok((region, language))
}

fn read_window_text(
    session: &Session,
    args: &Value,
    screenshots: bool,
    authorized: impl Fn() -> bool,
) -> Result<Value, String> {
    if !screenshots {
        return Err("Screenshot sharing was not approved locally".into());
    }
    let (region, language) = ocr_options(args)?;
    let _slot = OCR_SLOT.try_lock().map_err(|_| "OCR_BUSY")?;
    let bmp = {
        let _desktop = DESKTOP_ACTION
            .try_lock()
            .map_err(|_| "GUI coordinator busy")?;
        if !authorized() {
            return Err("AGENT_REVOKED".into());
        }
        session.screenshot_bmp()?
    };
    if !authorized() {
        return Err("AGENT_REVOKED".into());
    }
    let result = crate::ocr::recognize_bmp(&bmp, region, language);
    if !authorized() || !session.window_alive() {
        return Err("AGENT_REVOKED".into());
    }
    result
}

fn execute(
    session: &mut Session,
    name: &str,
    args: &Value,
    screenshots: bool,
) -> Result<Value, String> {
    if name == "agent_surfaces" {
        return session.surfaces();
    }
    if name == "agent_window_info" {
        return session.window_info();
    }
    if name == "agent_monitors" {
        return serde_json::to_value(crate::monitors::list()?).map_err(|e| e.to_string());
    }
    if name == "agent_find" {
        let obj = args.as_object().ok_or("Search arguments required")?;
        let filter = |key: &str| -> Result<Option<&str>, String> {
            obj.get(key)
                .map(|v| {
                    v.as_str()
                        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 256)
                        .ok_or_else(|| format!("Invalid {key} filter"))
                })
                .transpose()
        };
        let query = filter("query")?.map(str::to_lowercase);
        let label = filter("name")?.map(str::to_lowercase);
        let id = filter("automation_id")?;
        let role = filter("role")?
            .map(|r| crate::agent::resolve_role(r).ok_or("Unknown role"))
            .transpose()?;
        if query.is_none() && label.is_none() && id.is_none() && role.is_none() {
            return Err("Supply query, name, role or automation_id".into());
        }
        let exact = obj
            .get("exact")
            .map(|v| v.as_bool().ok_or("Invalid exact flag"))
            .transpose()?
            .unwrap_or(false);
        let limit = obj
            .get("limit")
            .map(|v| {
                v.as_u64()
                    .filter(|n| (1..=200).contains(n))
                    .ok_or("Invalid limit")
            })
            .transpose()?
            .unwrap_or(200) as usize;
        let mut tree = session.snapshot(200)?;
        tree.nodes.retain(|n| {
            let name = n.name.to_lowercase();
            query.as_ref().is_none_or(|q| name.contains(q))
                && label
                    .as_ref()
                    .is_none_or(|q| if exact { name == *q } else { name.contains(q) })
                && id.is_none_or(|id| n.automation_id.as_deref() == Some(id))
                && role.is_none_or(|r| n.role == r)
        });
        if tree.nodes.len() > limit {
            tree.nodes.truncate(limit);
            tree.complete = false;
        }
        session.keep_observed_nodes(&tree);
        return serde_json::to_value(tree).map_err(|e| e.to_string());
    }
    if matches!(name, "agent_get" | "agent_is") {
        let reference = args["reference"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 80)
            .ok_or("Missing or invalid reference")?;
        let property = match args.get("property") {
            Some(v) => v.as_str().ok_or("Invalid property")?,
            None if name == "agent_get" => "text",
            None => "visible",
        };
        return if name == "agent_get" {
            session.get_property(reference, property)
        } else {
            session.is_state(reference, property)
        };
    }
    if name == "agent_inspect_batch" {
        let operations = args["operations"].as_array().ok_or("Missing operations")?;
        if operations.is_empty() || operations.len() > 3 {
            return Err("Expected 1–3 inspection operations".into());
        }
        if operations
            .iter()
            .any(|o| !matches!(o.as_str(), Some("window" | "monitors" | "snapshot")))
        {
            return Err("Unsupported batch operation".into());
        }
        let mut results = Vec::new();
        for op in operations {
            let value = match op.as_str().unwrap() {
                "window" => session.window_info()?,
                "monitors" => {
                    serde_json::to_value(crate::monitors::list()?).map_err(|e| e.to_string())?
                }
                _ => serde_json::to_value(session.snapshot(100)?).map_err(|e| e.to_string())?,
            };
            results.push(json!({"operation":op,"result":value}));
        }
        return Ok(
            json!({"results":results,"note":"Only the latest snapshot references remain valid."}),
        );
    }
    if name == "agent_screenshot" {
        if !screenshots {
            return Err("Screenshot sharing was not approved locally".into());
        }
        let bmp = session.screenshot_bmp()?;
        let png = crate::capture::bmp_to_png(&bmp)?;
        use base64::{Engine, engine::general_purpose::STANDARD};
        return Ok(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png)}));
    }
    if name == "agent_snapshot" {
        let limit = args["limit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
        let depth = args
            .get("max_depth")
            .map(|v| v.as_u64().filter(|n| *n <= 12).ok_or("Invalid max_depth"))
            .transpose()?
            .unwrap_or(12) as usize;
        let interactive = args
            .get("interactive_only")
            .map(|v| v.as_bool().ok_or("Invalid interactive_only"))
            .transpose()?
            .unwrap_or(false);
        let mut tree = session.snapshot_to_depth(limit, depth)?;
        if interactive {
            tree.nodes.retain(|node| !node.actions.is_empty());
            session.keep_observed_nodes(&tree);
        }
        return serde_json::to_value(tree).map_err(|e| e.to_string());
    }
    if name != "agent_action" {
        return Err("Unknown agent tool".into());
    }
    if args["action"] == "click_at" {
        return session.click_at(args);
    }
    if matches!(
        args["action"].as_str(),
        Some(
            "point_click"
                | "point_double_click"
                | "point_right_click"
                | "point_hover"
                | "point_wheel"
        )
    ) {
        return session.point_action(args);
    }
    let reference = args["reference"].as_str().ok_or("Missing reference")?;
    let action = match args["action"].as_str().unwrap_or("") {
        "invoke" | "virtual_click" => Action::Invoke,
        "clear" => Action::SetValue(""),
        "toggle" => Action::Toggle,
        "set_value" => Action::SetValue(args["value"].as_str().ok_or("Missing value")?),
        "check" => Action::Check(args["state"].as_bool().ok_or("Missing state")?),
        "expand" => Action::Expand(args["state"].as_bool().ok_or("Missing state")?),
        "select" => Action::Select,
        "focus" => Action::Focus,
        "scroll_into_view" => Action::ScrollIntoView,
        "click" => Action::Click,
        "double_click" => Action::DoubleClick,
        "triple_click" => Action::TripleClick,
        "right_click" => Action::RightClick,
        "hover" => Action::Hover,
        "drag_to" if args.get("destination").is_none() => Action::DragToPoint(args),
        "drag_to"
            if ["x", "y", "coordinate_space"]
                .iter()
                .any(|k| args.get(k).is_some()) =>
        {
            return Err("Choose destination or coordinates".into());
        }
        "drag_to" => Action::DragTo(
            args["destination"]
                .as_str()
                .ok_or("Missing destination reference")?,
        ),
        "scroll" => Action::Scroll(crate::agent::scroll_delta(args)?),
        "scroll_horizontal" => Action::ScrollHorizontal(crate::agent::scroll_delta(args)?),
        "wheel" => Action::Wheel(
            i32::try_from(args["delta"].as_i64().ok_or("Missing delta")?)
                .map_err(|_| "Invalid delta")?,
        ),
        "hotkey" => Action::Hotkey(args["value"].as_str().ok_or("Missing shortcut")?),
        "type_text" => Action::TypeText(args["value"].as_str().ok_or("Missing value")?),
        "press_key" => Action::PressKey(args["value"].as_str().ok_or("Missing key")?),
        _ => return Err("Unsupported action".into()),
    };
    let transport = session.act_with_route(reference, action)?;
    Ok(
        json!({"ok":true,"transport":transport,"next":"Take a fresh snapshot before another action."}),
    )
}

#[cfg(test)]
mod ocr_args_tests {
    use super::*;

    #[test]
    fn requires_target_and_precise_region_before_capture() {
        for v in [
            json!({}),
            json!({"session_id":null}),
            json!({"session_id":"s","publish":true}),
            json!({"session_id":"s","region":null}),
            json!({"session_id":"s","region":{"x":0,"y":0,"width":0,"height":5}}),
            json!({"session_id":"s","region":{"x":4294967295u32,"y":0,"width":2,"height":5}}),
            json!({"session_id":"s","region":{"x":0,"y":0,"width":4096,"height":4096}}),
            json!({"session_id":"s","language":""}),
            json!({"session_id":"s","language":3}),
        ] {
            assert!(ocr_options(&v).is_err());
        }
        let args = json!({"session_id":"s","region":{"x":5,"y":3,"width":90,"height":40},"language":"ru-RU"});
        let (region, language) = ocr_options(&args).unwrap();
        assert_eq!(region.unwrap().x, 5);
        assert_eq!(language, Some("ru-RU"));
        assert!(ocr_options(&json!({"session_id":"s"})).unwrap().0.is_none());
    }
}

#[cfg(test)]
mod coordinator_tests {
    use super::*;
    #[test]
    fn cross_process_gui_coordinator() {
        const CHILD: &str = "LOCMCP_COORDINATOR_TEST_CHILD";
        match std::env::var(CHILD).as_deref() {
            Ok("busy") => {
                assert!(DESKTOP_ACTION.try_lock().is_err());
                return;
            }
            Ok("mutate") => {
                let _guard = DESKTOP_ACTION.try_lock().expect("child lock");
                let _invalidate = InvalidateOnDrop(true);
                return;
            }
            Ok("abandon") => {
                let _guard = DESKTOP_ACTION.try_lock().expect("child lock");
                std::process::exit(0);
            }
            _ => {}
        }
        let child = |mode: &str| {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "agent_bridge::coordinator_tests::cross_process_gui_coordinator",
                    "--nocapture",
                ])
                .env(CHILD, mode)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "child {mode}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            if mode != "abandon" {
                assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            }
        };
        let guard = DESKTOP_ACTION.try_lock().expect("parent lock");
        assert!(DESKTOP_ACTION.try_lock().is_err());
        let before = observation_epoch();
        child("busy");
        assert_eq!(observation_epoch(), before);
        drop(guard);
        child("mutate");
        assert_eq!(observation_epoch(), before.wrapping_add(1));
        child("abandon");
        let _guard = DESKTOP_ACTION.try_lock().expect("recover abandoned mutex");
        assert_eq!(observation_epoch(), before.wrapping_add(2));
    }
}
