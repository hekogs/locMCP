use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};
type R<T> = Result<T, String>;
mod audio;
mod bulk;
mod desktop;
mod files;
mod frames;
mod timed;
mod vision;
type Checkpoints = BTreeMap<String, (Mode, BTreeMap<String, String>)>;
#[derive(Default)]
pub(in crate::server) struct StateData {
    pub(super) guard: Arc<crate::input_pause::Guard>,
    checkpoints: Mutex<Checkpoints>,
    macros: Mutex<HashMap<String, (u64, Value)>>,
    frames: Mutex<HashMap<String, Vec<u8>>>,
    active_input: Mutex<Option<(String, Arc<AtomicBool>)>>,
    busy: tokio::sync::Mutex<()>,
}
pub(in crate::server) fn tools() -> &'static [Value] {
    static EXTRA: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    EXTRA
        .get_or_init(|| serde_json::from_str(include_str!("tools.json")).expect("tool definitions"))
}
pub(in crate::server) fn registered(name: &str) -> bool {
    tools().iter().any(|v| v["name"] == name)
}
pub(in crate::server) fn permitted(
    n: &str,
    m: Mode,
    desktop: bool,
    window: bool,
    shots: bool,
    input: bool,
) -> bool {
    match n {
        n if timed::handles(n) => m == Mode::Unlock && desktop,
        "tool_catalog"
        | "tool_inspect"
        | "tool_search"
        | "connector_diagnostics"
        | "workspace_compare"
        | "workspace_metadata"
        | "workspace_find_duplicates"
        | "workspace_tree"
        | "workspace_diff"
        | "workspace_hash"
        | "project_diagnostics" => true,
        n if n.starts_with("workspace_") => m.can_write(),
        "audio_capture" | "audio_route" => m == Mode::Unlock && desktop,
        "agent_file_dialog" => m == Mode::Unlock && window && (input || desktop),
        "agent_open_folder" => m.can_control() && desktop,
        "agent_note"
        | "agent_overlay_clear"
        | "agent_watch"
        | "agent_interrupt"
        | "agent_macro"
        | "process_monitor" => m.can_control(),
        "agent_window_layout" | "agent_focus_guard" | "agent_step" | "agent_smart_click" => {
            window && (input || desktop)
        }
        n if n.starts_with("audio_") => m.can_control(),
        _ => window && (shots || desktop),
    }
}
fn string<'a>(a: &'a Value, k: &str) -> R<&'a str> {
    a[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
        .ok_or_else(|| format!("Missing or invalid {k}"))
}
fn num(a: &Value, k: &str, default: u64, max: u64) -> R<u64> {
    match a.get(k) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= max)
            .ok_or_else(|| format!("Invalid {k}")),
    }
}
fn array<'a>(a: &'a Value, k: &str, max: usize) -> R<&'a [Value]> {
    a[k].as_array()
        .filter(|v| !v.is_empty() && v.len() <= max)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Invalid {k}, expected 1..{max} entries"))
}
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
#[derive(Clone)]
struct Access {
    server: Arc<Shared>,
    mode: Mode,
    epoch: u64,
}
impl Access {
    fn check(&self) -> R<()> {
        let s = &self.server;
        if s.active.load(Ordering::Acquire)
            && self.epoch == s.desktop_epoch.load(Ordering::Acquire)
            && s.mode.lock().is_ok_and(|m| *m == self.mode)
        {
            Ok(())
        } else {
            Err("Access changed; inspect again".into())
        }
    }
    fn target(&self, path: &str) -> R<(Workspace, String)> {
        self.check()?;
        self.server.workspace.target_for_mode(self.mode, path)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> R<Value> {
        let (w, p) = self.target(path)?;
        w.create_output(self.mode, &p, bytes, 64 << 20)?;
        Ok(json!({"path":path,"bytes":bytes.len(),"sha256":hash(bytes)}))
    }
    fn client(&self, id: &str) -> R<crate::agent_bridge::Client> {
        self.check()?;
        let s = &self.server;
        let mut c = s
            .agent
            .lock()
            .map_err(|_| "Session busy")?
            .get(id)
            .filter(|g| g.active())
            .ok_or("Open an approved window session first")?
            .client();
        if s.mode_desktop.load(Ordering::Acquire) {
            c.shortcuts = Some(s.extras.ticket(crate::DesktopPermission::Shortcuts))
        }
        c.pause = Some(s.extensions.guard.clone());
        Ok(c)
    }
}
async fn execute(s: Arc<Shared>, n: &str, a: Value) -> R<Value> {
    let mode = *s.mode.lock().map_err(|_| "Mode unavailable")?;
    let desktop = s.mode_desktop.load(Ordering::Acquire);
    let requires_input = timed::handles(n)
        || matches!(
            n,
            "agent_window_layout"
                | "agent_step"
                | "agent_focus_guard"
                | "agent_smart_click"
                | "agent_file_dialog"
        )
        || (n == "agent_macro" && a["operation"] == "run");
    let needs_session = n.starts_with("agent_")
        && !matches!(
            n,
            "agent_open_folder"
                | "agent_interrupt"
                | "agent_watch"
                | "agent_note"
                | "agent_overlay_clear"
        )
        && (n != "agent_macro" || requires_input);
    if needs_session {
        let grants = s.agent.lock().map_err(|_| "Session busy")?;
        let validate = |id: &str| -> R<()> {
            let g = grants
                .get(id)
                .filter(|g| g.active())
                .ok_or("Open an approved window session first")?;
            if requires_input && !g.foreground_input() {
                return Err("Window input not approved".into());
            }
            if !requires_input && !g.screenshots() {
                return Err("Window screenshots not approved".into());
            }
            Ok(())
        };
        if n == "agent_window_layout" {
            for id in array(&a, "session_ids", 8)? {
                validate(id.as_str().ok_or("Expected session ID")?)?;
            }
        } else {
            validate(string(&a, "session_id")?)?;
        }
    }
    if !permitted(
        n,
        mode,
        desktop,
        mode.can_control() && needs_session,
        needs_session,
        requires_input,
    ) {
        return Err("Not available in current access mode".into());
    }
    let access = Access {
        server: s.clone(),
        mode,
        epoch: s.desktop_epoch.load(Ordering::Acquire),
    };
    if matches!(n, "agent_note" | "agent_overlay_clear") {
        let _profile = s
            .desktop_profile
            .lock()
            .map_err(|_| "Desktop profile unavailable")?;
        access.check()?;
        if n == "agent_overlay_clear" {
            crate::activity_hud::clear();
            return Ok(json!({"cleared":true}));
        }
        let seconds = num(&a, "ttl_seconds", 10, 60)?;
        crate::activity_hud::note(string(&a, "text")?, seconds)?;
        return Ok(json!({"displayed":true,"ttl_seconds":seconds,"auto_clear":true}));
    }
    let _busy = if matches!(
        n,
        "agent_input_state"
            | "agent_input_cancel"
            | "agent_interrupt"
            | "agent_watch"
            | "agent_visual_wait"
            | "process_monitor"
    ) {
        None
    } else {
        Some(
            s.extensions
                .busy
                .try_lock()
                .map_err(|_| "Another extended operation is running")?,
        )
    };
    access.check()?;
    let r = if n == "agent_frame_sequence" {
        frames::series(&access, &a).await?
    } else if timed::handles(n) {
        timed::run(&access, n, &a).await?
    } else if n.starts_with("agent_") && !matches!(n, "agent_open_folder" | "agent_interrupt") {
        desktop::run(&access, n, &a).await?
    } else {
        let x = access.clone();
        let name = n.to_owned();
        tokio::task::spawn_blocking(move || {
            x.check()?;
            match name.as_str() {
                "agent_interrupt" => x.server.extensions.guard.manage(&a),
                "agent_open_folder" => desktop::folder(&x, &a),
                "process_monitor" => desktop::monitor(&a),
                name if name.starts_with("audio_") => audio::run(&x, name, &a),
                "workspace_copy"
                | "workspace_delete"
                | "workspace_compare"
                | "workspace_replace_all"
                | "workspace_sync"
                | "workspace_metadata"
                | "workspace_find_duplicates" => bulk::run(&x, &name, &a),
                name => files::run(&x, name, &a),
            }
        })
        .await
        .map_err(|_| "Worker failed")??
    };
    access.check()?;
    Ok(r)
}
pub(super) async fn handle(s: Arc<Shared>, n: &str, a: Value, id: Value) -> Response {
    match execute(s, n, a).await {
        Ok(mut v) => {
            let mut content = Vec::new();
            if let Some(obj) = v.as_object_mut() {
                if let Some(Value::Array(images)) = obj.remove("frame_images") {
                    content.extend(images);
                }
                for key in ["image", "after_image"] {
                    if let Some(image) = obj.remove(key).filter(|i| i["type"] == "image") {
                        content.push(image)
                    }
                }
            }
            let failed = v["complete"] == false
                || v["verified"] == false
                || v.get("snapshot_error").is_some()
                || v.get("screenshot_error").is_some();
            content.insert(0, json!({"type":"text","text":v.to_string()}));
            rpc_reply(id, json!({"content":content,"isError":failed}))
        }
        Err(e) => value_reply(id, Err(e)),
    }
}
