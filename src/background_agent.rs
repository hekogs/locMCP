#![cfg(windows)]
use crate::policy::Mode;
use crate::{
    agent::{Action, Session},
    private_desktop::Desktop,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{StationsAndDesktops::*, Threading::*},
};
type Result<T> = std::result::Result<T, String>;
struct Job(usize);
impl Job {
    fn handle(&self) -> HANDLE {
        self.0 as HANDLE
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle());
        }
    }
}
struct Restore(HDESK);
impl Drop for Restore {
    fn drop(&mut self) {
        unsafe {
            SetThreadDesktop(self.0);
        }
    }
}
struct Request {
    args: Value,
    reply: mpsc::Sender<Result<Value>>,
}
pub struct Observation {
    tx: mpsc::SyncSender<Request>,
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().ok_or_else(|| format!("Missing {key}"))
}
impl Observation {
    pub fn open(
        desktop: Option<&Desktop>,
        job: HANDLE,
        args: &Value,
        revoked: Arc<AtomicBool>,
        mode: Arc<Mutex<Mode>>,
        lease: Option<Arc<crate::desktop_manager::Lease>>,
    ) -> Result<(Self, Value)> {
        let title = required(args, "window_title")?.to_owned();
        if title.is_empty() || title.len() > 1024 {
            return Err("Invalid window title".into());
        }
        let limit = args["limit"].as_u64().unwrap_or(200).clamp(1, 200) as usize;
        let mut dup = std::ptr::null_mut();
        unsafe {
            let current = GetCurrentProcess();
            if DuplicateHandle(current, job, current, &mut dup, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
                return Err("Duplicate owned job failed".into());
            }
        }
        let job = Job(dup as usize);
        let name = desktop.map(|d| d.name());
        let shared = desktop.is_some_and(|d| d.shared());
        let explorer = lease
            .as_ref()
            .and_then(|l| l.explorer_id())
            .map(str::to_owned);
        if name.is_none() && explorer.is_none() {
            return Err("Not an owned desktop".into());
        }
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let (ready, opened) = mpsc::sync_channel::<Result<Value>>(1);
        std::thread::Builder::new()
            .name("locmcp-background-uia".into())
            .spawn(move || {
                let setup = (|| -> Result<Option<(Desktop, Restore)>> {
                    let Some(name)=name else{return Ok(None);};
                    let desktop = if shared{Desktop::open_shared(name)?}else{Desktop::open(name)?};
                    let original = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
                    if original.is_null() {
                        return Err("Worker desktop unavailable".into());
                    }
                    desktop.bind()?;
                    Ok(Some((desktop, Restore(original))))
                })();
                let desktop = match setup {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                let owned_windows=||match &desktop{
                    Some((d,_))=>d.owned_windows(job.handle()),
                    None=>crate::explorer_target::owned_windows(job.handle(),explorer.as_deref().ok_or("Missing Explorer target")?)
                };
                let opened = (|| -> Result<(Session, Value, usize, u32, u64)> {
                    let mut windows = owned_windows()?
                        .into_iter()
                        .filter(|w| w.title == title);
                    let w = windows.next().ok_or("Owned window not found")?;
                    if windows.next().is_some() {
                        return Err("Ambiguous owned window title".into());
                    }
                    let _guard = crate::agent_bridge::DESKTOP_ACTION.try_lock().map_err(|_| "GUI coordinator busy")?;
                    let _activity=match &lease{Some(l)=>Some(l.activity(false)?.ok_or("Desktop resource unavailable")?),None=>None};
                    if lease.as_ref().is_some_and(|l|!l.active()){return Err("Desktop lease revoked".into());}
                    let mut session = Session::open_handle(w.hwnd, w.pid, false)?;
                    if explorer.is_some(){session.enable_raw_background();}
                    let snapshot = serde_json::to_value(session.snapshot(limit)?)
                        .map_err(|e| e.to_string())?;
                    Ok((session, snapshot, w.hwnd as usize, w.pid,lease.as_ref().map_or(0,|l|l.handoff_generation())))
                })();
                let (mut session, snapshot, hwnd, pid, generation) = match opened {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if ready.send(Ok(snapshot)).is_err() {
                    return;
                }
                let Ok(req) = rx.recv_timeout(Duration::from_secs(30)) else {
                    return;
                };
                let active=||!revoked.load(Ordering::Acquire)&&mode.lock().is_ok_and(|m|m.can_control())&&lease.as_ref().is_none_or(|l|l.active());
                let result = (|| -> Result<Value> {
                    let _guard = crate::agent_bridge::DESKTOP_ACTION.try_lock().map_err(|_| "GUI coordinator busy")?;
                    let _activity=match &lease{Some(l)=>Some(l.activity(false)?.ok_or("Desktop resource unavailable")?),None=>None};
                    if lease.as_ref().is_some_and(|l|l.handoff_generation()!=generation){return Err("STALE_REF: desktop control was released; take a fresh snapshot".into());}
                    let _invalidate = crate::agent_bridge::InvalidateOnDrop(matches!(req.args["operation"].as_str(), Some("action" | "batch")));
                    if !active(){return Err("APP_REVOKED".into());}
                    if !owned_windows()?
                        .iter()
                        .any(|w| w.hwnd as usize == hwnd && w.pid == pid)
                    {
                        return Err("Owned window changed".into());
                    }
                    if req.args["operation"]=="screenshot"{
                        use base64::{Engine,engine::general_purpose::STANDARD};
                        let png=crate::capture::bmp_to_png(&session.screenshot_bmp()?)?;
                        if !owned_windows()?.iter().any(|w|w.hwnd as usize==hwnd&&w.pid==pid){return Err("Owned window changed".into());}
                        return Ok(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png)}));
                    }
                    if req.args["operation"]=="batch"{
                        return session.semantic_batch(&req.args["steps"],||active()&&owned_windows().is_ok_and(|windows|windows.iter().any(|w|w.hwnd as usize==hwnd&&w.pid==pid)));
                    }
                    if req.args["action"] == "click_at" { return session.click_at(&req.args); }
                    let r = required(&req.args, "reference")?;
                    let action = match required(&req.args, "action")? {
                        "invoke" | "virtual_click" => Action::Invoke,
                        "click" => Action::Click,
                        "type_text" => Action::TypeText(required(&req.args,"value")?),
                        "scroll" => Action::Scroll(crate::agent::scroll_delta(&req.args)?),
                        "scroll_horizontal" => Action::ScrollHorizontal(crate::agent::scroll_delta(&req.args)?),
                        "wheel" => Action::Wheel(crate::agent::scroll_delta(&req.args)?),
                        "clear" => Action::SetValue(""),
                        "toggle" => Action::Toggle,
                        "set_value" => Action::SetValue(required(&req.args, "value")?),
                        "check" => {
                            Action::Check(req.args["checked"].as_bool().ok_or("Missing checked")?)
                        }
                        "expand" => Action::Expand(
                            req.args["expanded"].as_bool().ok_or("Missing expanded")?,
                        ),
                        "select" => Action::Select,
                        "scroll_into_view" => Action::ScrollIntoView,
                        _ => {
                            return Err(
                                "Only semantic actions allowed on background desktops".into()
                            );
                        }
                    };
                    let transport=session.act_with_route(r, action)?;
                    Ok(json!({"ok":true,"transport":transport,"next":"Take a fresh background snapshot."}))
                })();
                let _ = req.reply.send(result);
            })
            .map_err(|e| e.to_string())?;
        let snapshot = opened
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "Background UIA snapshot timed out")??;
        Ok((Self { tx }, snapshot))
    }
    pub fn act(self, args: Value) -> Result<Value> {
        let timeout = if args["operation"] == "batch" {
            Duration::from_secs(8)
        } else {
            Duration::from_secs(3)
        };
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Request { args, reply: tx })
            .map_err(|_| "Background observation expired")?;
        rx.recv_timeout(timeout)
            .map_err(|_| "Background UIA action timed out; outcome uncertain")?
    }
}
