#![cfg(windows)]
mod actions;
mod frames;
mod observe;
mod visual;
mod waits;
mod workflows;
use crate::cdp::Cdp;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
struct Observation {
    page: String,
    url: String,
    frame: String,
    loader: String,
    when: Instant,
    refs: HashMap<String, (i64, String, String)>,
}
pub struct Browser {
    cdp: Cdp,
    pages: HashMap<String, String>,
    observation: Option<Observation>,
    handoff_generation: u64,
    human_paused: bool,
    frame_sessions: HashMap<String, String>,
    action_scope: Option<Value>,
    input_attempted: bool,
    view_baseline: Option<observe::Baseline>,
    visual_baseline: Option<visual::VisualBaseline>,
    wf: workflows::WorkflowState,
    viewport: (u32, u32),
    workspace: crate::policy::Workspace,
    uploads: Option<crate::browser_profiles::UploadStaging>,
    download: Option<(
        crate::browser_profiles::DownloadStaging,
        String,
        Vec<String>,
        Instant,
    )>,
    lease: Option<crate::desktop_manager::LeaseUse>,
}
fn web_url(url: &str) -> bool {
    if url == "about:blank" {
        return true;
    }
    if url.len() > 8192
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let Ok(uri) = url.parse::<axum::http::Uri>() else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.authority().is_some_and(|a| !a.as_str().contains('@'))
        && uri.host().is_some_and(|h| !h.is_empty())
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().ok_or_else(|| format!("Missing {key}"))
}
fn ax_text(v: &Value, key: &str) -> String {
    v[key]["value"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(512)
        .collect()
}
impl Browser {
    pub(crate) fn launch(
        options: crate::cdp::LaunchOptions<'_>,
        workspace: &Path,
        mut lease: Option<crate::desktop_manager::LeaseUse>,
    ) -> Result<Self> {
        let explorer = lease
            .as_ref()
            .and_then(|l| l.explorer_id())
            .map(str::to_owned);
        let desktop = if explorer.is_none() {
            lease.as_mut().map(|l| l.take_desktop()).transpose()?
        } else {
            None
        };
        let cdp = Cdp::launch(options, desktop, explorer)?;
        let mut b = Self {
            cdp,
            pages: HashMap::new(),
            observation: None,
            handoff_generation: lease.as_ref().map_or(0, |l| l.lease().handoff_generation()),
            human_paused: false,
            frame_sessions: HashMap::new(),
            action_scope: None,
            input_attempted: false,
            view_baseline: None,
            visual_baseline: None,
            wf: Default::default(),
            viewport: (1280, 800),
            lease,
            workspace: crate::policy::Workspace::open(workspace)?,
            uploads: None,
            download: None,
        };
        let targets = b.cdp.call("Target.getTargets", json!({}), None)?;
        for t in targets["targetInfos"].as_array().into_iter().flatten() {
            if t["type"] == "page" && t["url"] == "about:blank" {
                let id = field(t, "targetId")?.to_owned();
                b.attach(&id)?;
                break;
            }
        }
        if b.pages.is_empty() {
            b.new_page()?;
        }
        b.cdp.place_explorer(&|| b.lease_active())?;
        b.cdp.verify_placement()?;
        Ok(b)
    }
    fn invalidate_handoff(&mut self) {
        self.observation = None;
        self.view_baseline = None;
        self.visual_baseline = None;
        self.uploads = None;
    }
    pub(crate) fn lease_active(&self) -> bool {
        self.lease.as_ref().is_none_or(|l| l.active())
    }
    pub(crate) fn lease_authorized(&self, args: &Value) -> bool {
        self.lease.as_ref().is_none_or(|l| l.authorized(args))
    }
    pub(crate) fn lease_id(&self) -> Option<&str> {
        self.lease.as_ref().map(|l| l.id())
    }
    pub(crate) fn lease_handle(&self) -> Option<std::sync::Arc<crate::desktop_manager::Lease>> {
        self.lease.as_ref().map(|l| l.lease())
    }
    pub fn headless(&self) -> bool {
        self.cdp.headless()
    }
    pub fn profile_id(&self) -> Option<&str> {
        self.cdp.profile_id()
    }
    pub fn close(&mut self) -> Result<()> {
        self.cdp.close()
    }
    fn attach(&mut self, id: &str) -> Result<String> {
        let r = self.cdp.call(
            "Target.attachToTarget",
            json!({"targetId":id,"flatten":true}),
            None,
        )?;
        let session = field(&r, "sessionId")?.to_owned();
        self.cdp.call(
            "Page.enable",
            json!({"enableFileChooserOpenedEvent":true}),
            Some(&session),
        )?;
        let _ = self
            .cdp
            .call("DeviceAccess.enable", json!({}), Some(&session));
        self.cdp.call("DOM.enable", json!({}), Some(&session))?;
        self.cdp.call("Runtime.enable", json!({}), Some(&session))?;
        self.cdp.call("Network.enable", json!({}), Some(&session))?;
        self.cdp.call("Emulation.setDeviceMetricsOverride",json!({"width":self.viewport.0,"height":self.viewport.1,"deviceScaleFactor":1,"mobile":false}),Some(&session))?;
        self.pages.insert(id.to_owned(), session);
        Ok(id.to_owned())
    }
    fn new_page(&mut self) -> Result<String> {
        if self.pages.len() >= 8 {
            return Err("Page limit reached".into());
        }
        let r = self
            .cdp
            .call("Target.createTarget", json!({"url":"about:blank"}), None)?;
        self.attach(field(&r, "targetId")?)
    }
    fn page(&self, args: &Value) -> Result<(String, String)> {
        let id = if let Some(id) = args["page_id"].as_str() {
            id.to_owned()
        } else if self.pages.len() == 1 {
            self.pages.keys().next().unwrap().clone()
        } else {
            return Err("Specify page_id".into());
        };
        Ok((
            id.clone(),
            self.pages.get(&id).ok_or("Unknown page")?.clone(),
        ))
    }
    fn frame(&mut self, session: &str) -> Result<(String, String, String)> {
        let r = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(session))?;
        let f = &r["frameTree"]["frame"];
        let url = field(f, "url")?.to_owned();
        if !web_url(&url) {
            return Err("Only HTTP(S) and about:blank pages are supported".into());
        }
        Ok((
            url,
            field(f, "id")?.to_owned(),
            field(f, "loaderId")?.to_owned(),
        ))
    }
    fn focused(&mut self, session: &str, id: i64) -> Result<()> {
        self.mutation_call("DOM.focus", json!({"backendNodeId":id}), Some(session))?;
        let r = self.cdp.call(
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId":id,"fetchRelatives":false}),
            Some(session),
        )?;
        if !r["nodes"].as_array().is_some_and(|ns| {
            ns.iter().any(|n| {
                n["backendDOMNodeId"].as_i64() == Some(id)
                    && n["properties"].as_array().is_some_and(|p| {
                        p.iter()
                            .any(|p| p["name"] == "focused" && p["value"]["value"] == true)
                    })
            })
        }) {
            return Err("Focus changed".into());
        }
        Ok(())
    }
    fn checked(&mut self, session: &str, id: i64) -> Result<bool> {
        let r = self.cdp.call(
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId":id,"fetchRelatives":false}),
            Some(session),
        )?;
        r["nodes"]
            .as_array()
            .and_then(|ns| {
                ns.iter()
                    .find(|n| n["backendDOMNodeId"].as_i64() == Some(id))
            })
            .and_then(|n| n["properties"].as_array())
            .and_then(|ps| ps.iter().find(|p| p["name"] == "checked"))
            .and_then(|p| match p["value"]["value"].as_str() {
                Some("true") => Some(true),
                Some("false") => Some(false),
                _ => p["value"]["value"].as_bool(),
            })
            .ok_or("Checkbox state unavailable or mixed".into())
    }
    fn validate_reference(
        &mut self,
        obs: &Observation,
        session: &str,
        reference: &str,
        allow_file: bool,
    ) -> Result<(i64, String, Value)> {
        let (id, role, label) = obs
            .refs
            .get(reference)
            .filter(|r| r.0 > 0)
            .ok_or("STALE_REFERENCE")?
            .clone();
        let current = self.cdp.call(
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId":id,"fetchRelatives":false}),
            Some(session),
        )?;
        if !current["nodes"].as_array().is_some_and(|ns| {
            ns.iter().any(|n| {
                n["backendDOMNodeId"].as_i64() == Some(id)
                    && ax_text(n, "role") == role
                    && ax_text(n, "name") == label
                    && n["ignored"] != true
            })
        }) {
            return Err("Element changed".into());
        }
        let desc = self.cdp.call(
            "DOM.describeNode",
            json!({"backendNodeId":id}),
            Some(session),
        )?;
        let attrs = desc["node"]["attributes"].as_array();
        if attrs.is_some_and(|a| {
            a.as_chunks::<2>().0.iter().any(|p| {
                p[0] == "type"
                    && p[1].as_str().is_some_and(|t| {
                        t.eq_ignore_ascii_case("password")
                            || (!allow_file && t.eq_ignore_ascii_case("file"))
                    })
            })
        }) {
            return Err("Password and file fields are excluded".into());
        }

        self.guard_public_target(session, id)?;
        Ok((id, role, desc))
    }
    fn point(&mut self, session: &str, id: i64, scroll: bool) -> Result<(f64, f64)> {
        self.action_point(session, id, scroll)
    }
    fn apply(&mut self, obs: &Observation, session: &str, args: &Value) -> Result<()> {
        let (id, role, desc) = self.validate_reference(
            obs,
            session,
            field(args, "reference")?,
            args["action"] == "set_files",
        )?;
        let attrs = desc["node"]["attributes"].as_array();
        let operation = field(args, "action")?;
        let dispatch_session = self.guard_action_scope()?.root_session;
        match operation {
            "set_files" => {
                if desc["node"]["nodeName"] != "INPUT"
                    || !attrs.is_some_and(|a| {
                        a.as_chunks::<2>().0.iter().any(|p| {
                            p[0] == "type"
                                && p[1]
                                    .as_str()
                                    .is_some_and(|v| v.eq_ignore_ascii_case("file"))
                        })
                    })
                {
                    return Err("Expected a native file input".into());
                }
                let files = self.wf_consume_upload(obs, args)?;
                if !attrs.is_some_and(|a| a.as_chunks::<2>().0.iter().any(|p| p[0] == "multiple"))
                    && files.len() > 1
                {
                    return Err("File input is single-file".into());
                }
                self.guard_action_scope()?;
                self.validate_reference(obs, session, field(args, "reference")?, true)?;
                self.mutation_call(
                    "DOM.setFileInputFiles",
                    json!({"backendNodeId":id,"files":files}),
                    Some(session),
                )?;
            }
            "set_checked" => {
                if role != "checkbox"
                    || desc["node"]["nodeName"] != "INPUT"
                    || !attrs.is_some_and(|a| {
                        a.as_chunks::<2>().0.iter().any(|p| {
                            p[0] == "type"
                                && p[1]
                                    .as_str()
                                    .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
                        })
                    })
                {
                    return Err("Expected a native checkbox".into());
                }
                let desired = args["checked"].as_bool().ok_or("Missing checked state")?;
                if self.checked(session, id)? != desired {
                    self.focused(session, id)?;
                    self.mutation_call("Input.dispatchKeyEvent",json!({"type":"keyDown","key":" ","code":"Space","windowsVirtualKeyCode":32,"text":" "}),Some(session))?;
                    self.mutation_call(
                        "Input.dispatchKeyEvent",
                        json!({"type":"keyUp","key":" ","code":"Space","windowsVirtualKeyCode":32}),
                        Some(session),
                    )?;
                    if self.checked(session, id)? != desired {
                        return Err("Checkbox state change not confirmed".into());
                    }
                }
            }
            "select" => {
                if role != "combobox" || desc["node"]["nodeName"] != "SELECT" {
                    return Err("Expected a native single-select dropdown".into());
                }
                let value = field(args, "value")?;
                if value.len() > 512 {
                    return Err("Option value too long".into());
                }
                let r = self.cdp.call(
                    "DOM.resolveNode",
                    json!({"backendNodeId":id,"objectGroup":"locmcp-select"}),
                    Some(session),
                )?;
                let object = field(&r["object"], "objectId")?;
                let result=self.mutation_call("Runtime.callFunctionOn",json!({"objectId":object,"functionDeclaration":"function(value){if(!(this instanceof HTMLSelectElement)||!this.isConnected||this.disabled||this.multiple)return false;const matches=Array.from(this.options).filter(o=>o.value===value&&!o.disabled&&!(o.parentElement instanceof HTMLOptGroupElement&&o.parentElement.disabled));if(matches.length!==1)return false;this.value=value;this.dispatchEvent(new Event('input',{bubbles:true}));this.dispatchEvent(new Event('change',{bubbles:true}));return this.isConnected&&this.value===value;}","arguments":[{"value":value}],"returnByValue":true,"silent":true}),Some(session));
                let _ = self.cdp.call(
                    "Runtime.releaseObjectGroup",
                    json!({"objectGroup":"locmcp-select"}),
                    Some(session),
                );
                if result?["result"]["value"] != true {
                    return Err("Option selection not confirmed".into());
                }
            }
            "drag" => {
                let target = field(args, "target_reference")?;
                let (dest, _, _) = self.validate_reference(obs, session, target, false)?;
                if id == dest {
                    return Err("Drag requires distinct elements".into());
                }
                let (x, y) = self.point(session, id, false)?;
                let (dx, dy) = self.point(session, dest, false)?;
                self.mutation_call(
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseMoved","x":x,"y":y}),
                    Some(&dispatch_session),
                )?;
                self.mutation_call("Input.dispatchMouseEvent",json!({"type":"mousePressed","x":x,"y":y,"button":"left","buttons":1,"clickCount":1}),Some(&dispatch_session))?;
                let result = (|| -> Result<()> {
                    for step in 1..=8 {
                        let f = step as f64 / 8.;
                        self.mutation_call("Input.dispatchMouseEvent",json!({"type":"mouseMoved","x":x+(dx-x)*f,"y":y+(dy-y)*f,"button":"left","buttons":1}),Some(&dispatch_session))?;
                    }
                    Ok(())
                })();
                let released=self.mutation_call("Input.dispatchMouseEvent",json!({"type":"mouseReleased","x":dx,"y":dy,"button":"left","buttons":0,"clickCount":1}),Some(&dispatch_session));
                result?;
                released?;
            }
            "click" | "double_click" | "hover" | "scroll" => {
                let (x, y) = self.point(session, id, true)?;
                match operation {
                    "hover" => {
                        self.mutation_call(
                            "Input.dispatchMouseEvent",
                            json!({"type":"mouseMoved","x":x,"y":y}),
                            Some(&dispatch_session),
                        )?;
                    }
                    "scroll" => {
                        let delta = args["delta_y"]
                            .as_i64()
                            .filter(|d| (-2000..=2000).contains(d) && *d != 0)
                            .ok_or("Invalid scroll delta")?;
                        self.mutation_call(
                            "Input.dispatchMouseEvent",
                            json!({"type":"mouseWheel","x":x,"y":y,"deltaX":0,"deltaY":delta}),
                            Some(&dispatch_session),
                        )?;
                    }
                    _ => {
                        let count = if operation == "double_click" { 2 } else { 1 };
                        for i in 1..=count {
                            if i == 2 {
                                if self.wf_live_dialog(&dispatch_session)["open"] == true
                                    || self.wf_live_dialog(session)["open"] == true
                                {
                                    return Err("DIALOG_OPEN".into());
                                }
                                self.guard_action_scope()?;
                                self.validate_reference(
                                    obs,
                                    session,
                                    field(args, "reference")?,
                                    false,
                                )?;
                                let (nx, ny) = self.point(session, id, false)?;
                                if (nx - x).abs() > 1. || (ny - y).abs() > 1. {
                                    return Err("Target moved after first click".into());
                                }
                            }
                            self.mutation_call("Input.dispatchMouseEvent",json!({"type":"mousePressed","x":x,"y":y,"button":"left","buttons":1,"clickCount":i}),Some(&dispatch_session))?;
                            self.mutation_call("Input.dispatchMouseEvent",json!({"type":"mouseReleased","x":x,"y":y,"button":"left","buttons":0,"clickCount":i}),Some(&dispatch_session))?;
                        }
                    }
                }
            }
            "type_text" | "fill" | "press" => {
                if !matches!(role.as_str(), "textbox" | "searchbox") {
                    return Err("Expected a text field".into());
                }
                let node = &desc["node"];
                if !matches!(node["nodeName"].as_str(), Some("INPUT" | "TEXTAREA")) {
                    return Err("Expected a native text input".into());
                }
                self.mutation_call("DOM.focus", json!({"backendNodeId":id}), Some(session))?;
                let focused = self.cdp.call(
                    "Accessibility.getPartialAXTree",
                    json!({"backendNodeId":id,"fetchRelatives":false}),
                    Some(session),
                )?;
                if !focused["nodes"].as_array().is_some_and(|ns| {
                    ns.iter().any(|n| {
                        n["backendDOMNodeId"].as_i64() == Some(id)
                            && n["properties"].as_array().is_some_and(|p| {
                                p.iter()
                                    .any(|p| p["name"] == "focused" && p["value"]["value"] == true)
                            })
                    })
                }) {
                    return Err("Focus changed".into());
                }
                if operation == "press" {
                    let key = field(args, "key")?;
                    let vk = match key {
                        "Enter" => 13,
                        "Backspace" => 8,
                        "Delete" => 46,
                        "ArrowLeft" => 37,
                        "ArrowRight" => 39,
                        "ArrowUp" => 38,
                        "ArrowDown" => 40,
                        "Home" => 36,
                        "End" => 35,
                        _ => return Err("Unsupported editing key".into()),
                    };
                    self.mutation_call("Input.dispatchKeyEvent",json!({"type":"rawKeyDown","key":key,"code":key,"windowsVirtualKeyCode":vk}),Some(session))?;
                    self.mutation_call(
                        "Input.dispatchKeyEvent",
                        json!({"type":"keyUp","key":key,"code":key,"windowsVirtualKeyCode":vk}),
                        Some(session),
                    )?;
                } else {
                    let text = field(args, "text")?;
                    if text.len() > 4096 || text.contains('\0') {
                        return Err("Text too long or invalid".into());
                    }
                    if operation == "fill" {
                        self.mutation_call("Input.dispatchKeyEvent",json!({"type":"rawKeyDown","key":"a","code":"KeyA","windowsVirtualKeyCode":65,"modifiers":2,"commands":["selectAll"]}),Some(session))?;
                        self.mutation_call("Input.dispatchKeyEvent",json!({"type":"keyUp","key":"a","code":"KeyA","windowsVirtualKeyCode":65,"modifiers":2}),Some(session))?;
                        if text.is_empty() {
                            self.mutation_call("Input.dispatchKeyEvent",json!({"type":"rawKeyDown","key":"Backspace","code":"Backspace","windowsVirtualKeyCode":8}),Some(session))?;
                            self.mutation_call("Input.dispatchKeyEvent",json!({"type":"keyUp","key":"Backspace","code":"Backspace","windowsVirtualKeyCode":8}),Some(session))?;
                        }
                    }
                    if !text.is_empty() {
                        self.mutation_call(
                            "Input.insertText",
                            json!({"text":text}),
                            Some(session),
                        )?;
                    }
                }
            }
            _ => return Err("Unsupported action".into()),
        }

        Ok(())
    }
    pub fn maintenance(&mut self) -> Result<()> {
        if self.cdp.explorer_id().is_some() && !self.lease.as_ref().is_some_and(|l| l.detached()) {
            self.cdp.verify_placement()?;
        }
        let Some((_, frame, old, when)) = &self.download else {
            return Ok(());
        };
        let events = self.cdp.download_events();
        let starts = events
            .iter()
            .filter(|e| {
                e["method"] == "Browser.downloadWillBegin"
                    && e["data"]["guid"]
                        .as_str()
                        .is_some_and(|g| !old.iter().any(|id| id == g))
            })
            .collect::<Vec<_>>();
        let invalid = when.elapsed() > Duration::from_secs(30)
            || starts.len() > 1
            || starts.iter().any(|e| e["data"]["frame_id"] != *frame)
            || events.iter().any(|e| {
                e["method"] == "Browser.downloadProgress"
                    && e["data"]["guid"]
                        .as_str()
                        .is_some_and(|g| !old.iter().any(|id| id == g))
                    && (e["data"]["received_bytes"].as_f64().unwrap_or(0.) > 1048576.
                        || e["data"]["total_bytes"].as_f64().unwrap_or(0.) > 1048576.)
            });
        if invalid {
            for e in starts {
                let _ = self.cdp.call(
                    "Browser.cancelDownload",
                    json!({"guid":e["data"]["guid"]}),
                    None,
                );
            }
            self.cdp.call(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny","eventsEnabled":true}),
                None,
            )?;
            self.download.take();
        }
        Ok(())
    }
    pub fn execute(
        &mut self,
        name: &str,
        args: &Value,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        if !active() {
            return Err("BROWSER_REVOKED".into());
        }
        let generation = self
            .lease
            .as_ref()
            .map_or(0, |l| l.lease().handoff_generation());
        if generation != self.handoff_generation {
            if self.download.is_some() {
                self.wf_disarm()?;
            }
            self.invalidate_handoff();
            self.handoff_generation = generation;
        }
        if self.human_paused
            && !(name == "browser_session"
                && matches!(
                    args["operation"].as_str(),
                    Some("status" | "resume" | "window_link")
                ))
        {
            return Ok(
                json!({"code":"HUMAN_HANDOFF_ACTIVE","next":"Wait for the person to finish in the managed window, then explicitly resume."}),
            );
        }
        if !self.lease.as_ref().is_some_and(|l| l.detached()) {
            self.cdp.verify_placement()?;
        }
        if self
            .download
            .as_ref()
            .is_some_and(|d| d.3.elapsed() > Duration::from_secs(30))
        {
            self.cdp.call(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny","eventsEnabled":true}),
                None,
            )?;
            self.download.take();
        }
        if !matches!(name, "browser_session" | "browser_pages") {
            self.wf_prepare_page(args)?;
        }
        match name {
            "browser_session" => match args["operation"].as_str().unwrap_or("") {
                "pause_for_human" => {
                    if self.cdp.explorer_id().is_none() {
                        return Err(
                            "Human handoff needs a headed browser on an Explorer desktop lease"
                                .into(),
                        );
                    }
                    if self.download.is_some() {
                        return Err("Finish or cancel the armed download before handoff".into());
                    }
                    self.invalidate_handoff();
                    self.human_paused = true;
                    Ok(
                        json!({"paused":true,"desktop_id":self.cdp.explorer_id(),"next":"Switch to the managed desktop and finish the step; then explicitly resume."}),
                    )
                }
                "resume" => {
                    if !self.human_paused {
                        return Err("Browser is not in human handoff".into());
                    }
                    self.invalidate_handoff();
                    self.human_paused = false;
                    Ok(
                        json!({"paused":false,"next":"Take a fresh snapshot; no previous action was replayed."}),
                    )
                }
                "window_link" => self.owned_window_link(args),
                "status" => Ok(
                    json!({"headless":self.cdp.headless(),"active_processes":self.cdp.processes()?,"visible_windows":if self.cdp.explorer_id().is_some(){self.cdp.visible_windows()}else{0},"desktop_id":self.cdp.explorer_id(),"private_windows":self.cdp.private_windows()?,"pages":self.pages.len(),"paused_for_human":self.human_paused}),
                ),
                "new_page" => {
                    self.observation = None;
                    Ok(json!({"page_id":self.new_page()?}))
                }
                "close_page" => {
                    self.observation = None;
                    let (id, _) = self.page(args)?;
                    if self.pages.len() == 1 {
                        return Err("Stop the session to close the last page".into());
                    }
                    self.cdp
                        .call("Target.closeTarget", json!({"targetId":id}), None)?;
                    self.pages.remove(&id);
                    Ok(json!({"closed":true}))
                }
                _ => Err("Unsupported operation".into()),
            },
            "browser_pages" => self.wf_pages(args),
            "browser_upload_preview" => self.wf_upload_preview(args),
            "browser_download"
                if matches!(args["operation"].as_str(), Some("save" | "wait" | "status")) =>
            {
                self.wf_download(args, active)
            }
            "browser_download" => {
                let (page, session) = self.page(args)?;
                match field(args, "operation")? {
                    "arm" => {
                        if self.download.is_some() {
                            return Err("Cancel or finish current download first".into());
                        }
                        let (_, frame, _) = self.frame(&session)?;
                        let stage = crate::browser_profiles::DownloadStaging::new()?;
                        let old = self
                            .cdp
                            .download_events()
                            .iter()
                            .filter_map(|e| e["data"]["guid"].as_str().map(str::to_owned))
                            .collect();
                        let dir = stage.dir.to_str().ok_or("Invalid staging path")?.to_owned();
                        self.cdp.call("Browser.setDownloadBehavior",json!({"behavior":"allowAndName","downloadPath":dir,"eventsEnabled":true}),None)?;
                        self.download = Some((stage, frame, old, Instant::now()));
                        Ok(
                            json!({"armed":true,"page_id":page,"note":"Trigger one download using a fresh action, then call finish. Maximum export size 1 MiB."}),
                        )
                    }
                    "cancel" => {
                        self.cdp.call(
                            "Browser.setDownloadBehavior",
                            json!({"behavior":"deny","eventsEnabled":true}),
                            None,
                        )?;
                        self.download.take();
                        Ok(json!({"canceled":true}))
                    }
                    "finish" => {
                        let (mut stage, frame, old, when) =
                            self.download.take().ok_or("Arm download first")?;
                        let output = args["path"].as_str();
                        let result = (|| -> Result<Value> {
                            let output = output.ok_or("Missing path")?;
                            if self.frame(&session)?.1 != frame {
                                return Err("Download page changed".into());
                            }
                            let until = Instant::now() + Duration::from_secs(8);
                            let mut chosen = None;
                            loop {
                                if !active() || when.elapsed() > Duration::from_secs(30) {
                                    return Err("Download permission expired".into());
                                }
                                let events = self.cdp.download_events();
                                for e in events
                                    .iter()
                                    .filter(|e| e["method"] == "Browser.downloadWillBegin")
                                {
                                    let guid = e["data"]["guid"]
                                        .as_str()
                                        .ok_or("Invalid download event")?;
                                    if old.iter().any(|id| id == guid) {
                                        continue;
                                    }
                                    if e["data"]["frame_id"] != frame
                                        || chosen.as_ref().is_some_and(|g: &String| g != guid)
                                    {
                                        let _ = self.cdp.call(
                                            "Browser.cancelDownload",
                                            json!({"guid":guid}),
                                            None,
                                        );
                                        return Err("Unexpected or multiple downloads".into());
                                    }
                                    chosen = Some(guid.to_owned());
                                }
                                if let Some(guid) = &chosen
                                    && let Some(e) = events.iter().rev().find(|e| {
                                        e["method"] == "Browser.downloadProgress"
                                            && e["data"]["guid"] == *guid
                                    })
                                {
                                    let d = &e["data"];
                                    if d["received_bytes"].as_f64().unwrap_or(0.) > 1048576.
                                        || d["total_bytes"].as_f64().unwrap_or(0.) > 1048576.
                                    {
                                        let _ = self.cdp.call(
                                            "Browser.cancelDownload",
                                            json!({"guid":guid}),
                                            None,
                                        );
                                        return Err("Download exceeds 1 MiB".into());
                                    }
                                    if d["state"] == "canceled" {
                                        return Err("Download canceled".into());
                                    }
                                    if d["state"] == "completed" {
                                        let n = stage.export(guid, &self.workspace, output)?;
                                        return Ok(json!({"saved":true,"path":output,"bytes":n}));
                                    }
                                }
                                if Instant::now() >= until {
                                    return Err("Download did not complete; arm again".into());
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                        })();
                        let denied = self.cdp.call(
                            "Browser.setDownloadBehavior",
                            json!({"behavior":"deny","eventsEnabled":true}),
                            None,
                        );
                        if let Err(e) = denied {
                            return Err(format!("Download policy reset failed: {e}"));
                        }
                        result
                    }
                    _ => Err("Unsupported download operation".into()),
                }
            }
            "browser_diagnostics" if !args["action_id"].is_null() => self.wf_trace(args),
            "browser_diagnostics" => {
                let (_, session) = self.page(args)?;
                let events = self
                    .cdp
                    .events(&session)
                    .into_iter()
                    .filter(|e| {
                        e["method"]
                            .as_str()
                            .is_some_and(|m| m.starts_with("Runtime.") || m.starts_with("Network."))
                    })
                    .map(|e| json!({"method":e["method"],"data":e["data"]}))
                    .collect::<Vec<_>>();
                let mut summary = std::collections::BTreeMap::<String, usize>::new();
                for event in &events {
                    if let Some(name) = event["method"].as_str() {
                        *summary.entry(name.to_owned()).or_default() += 1;
                    }
                }
                Ok(
                    json!({"events":events,"counts":summary,"detailed":self.cdp.detailed_diagnostics(),"note":"Last 256 events; detailed sessions include console counts, request IDs, method, origin, timestamps, transfer sizes and cache metadata. Console values, full URLs, headers and bodies are excluded."}),
                )
            }
            "browser_dialog" => {
                let (_, session) = self.page(args)?;
                let event = self.cdp.events(&session).into_iter().rev().find(|e| {
                    e["method"]
                        .as_str()
                        .is_some_and(|m| m.starts_with("Page.javascriptDialog"))
                });
                let open = event.as_ref().is_some_and(|e| e["data"]["open"] == true);
                if args["operation"] == "status" {
                    return Ok(json!({"open":open,"type":event.map(|e|e["data"]["type"].clone())}));
                }
                if args["operation"] != "handle" || !open {
                    return Err("No observed open dialog".into());
                }
                let accept = args["accept"].as_bool().ok_or("Missing accept")?;
                let mut params = json!({"accept":accept});
                if let Some(value) = args["text"].as_str() {
                    if value.len() > 4096 {
                        return Err("Prompt text too long".into());
                    }
                    params["promptText"] = json!(value);
                }
                self.observation = None;
                self.cdp
                    .call("Page.handleJavaScriptDialog", params, Some(&session))?;
                Ok(json!({"handled":true}))
            }
            "browser_viewport" => {
                let w = args["width"]
                    .as_u64()
                    .filter(|v| (320..=1920).contains(v))
                    .ok_or("Width must be 320–1920")? as u32;
                let h = args["height"]
                    .as_u64()
                    .filter(|v| (240..=1080).contains(v))
                    .ok_or("Height must be 240–1080")? as u32;
                self.observation = None;
                for session in self.pages.values() {
                    self.cdp.call(
                        "Emulation.setDeviceMetricsOverride",
                        json!({"width":w,"height":h,"deviceScaleFactor":1,"mobile":false}),
                        Some(session),
                    )?;
                }
                self.viewport = (w, h);
                Ok(json!({"width":w,"height":h}))
            }
            "browser_wait" => self.wait_states(args, active),
            "browser_history" => {
                self.observation = None;
                let (_, session) = self.page(args)?;
                let (_, _, loader) = self.frame(&session)?;
                match field(args, "direction")? {
                    "reload" => {
                        self.cdp
                            .call("Page.reload", json!({"loaderId":loader}), Some(&session))?;
                    }
                    direction @ ("back" | "forward") => {
                        let h = self.cdp.call(
                            "Page.getNavigationHistory",
                            json!({}),
                            Some(&session),
                        )?;
                        let index = h["currentIndex"].as_i64().ok_or("History unavailable")?
                            + if direction == "back" { -1 } else { 1 };
                        let entry = h["entries"]
                            .as_array()
                            .and_then(|a| usize::try_from(index).ok().and_then(|i| a.get(i)))
                            .ok_or("No history entry")?;
                        if !web_url(field(entry, "url")?) {
                            return Err("Unsupported history URL".into());
                        }
                        self.cdp.call(
                            "Page.navigateToHistoryEntry",
                            json!({"entryId":entry["id"]}),
                            Some(&session),
                        )?;
                    }
                    _ => return Err("Unsupported direction".into()),
                }
                Ok(json!({"requested":true,"next":"Take a fresh snapshot."}))
            }
            "browser_navigate" => {
                self.observation = None;
                let (_, session) = self.page(args)?;
                let url = field(args, "url")?;
                if !web_url(url) {
                    return Err("Expected HTTP(S) URL or about:blank".into());
                }
                let r = self
                    .cdp
                    .call("Page.navigate", json!({"url":url}), Some(&session))?;
                if r.get("errorText").is_some() {
                    return Err("Navigation failed".into());
                }
                Ok(json!({"requested":true,"next":"Take a fresh snapshot after navigation."}))
            }
            "browser_frames" => self.browser_frames(args),
            "browser_snapshot" | "browser_find" | "browser_get" | "browser_is"
            | "browser_read_text" => self.observe_v2(name, args),
            "browser_action" | "browser_action_batch" => self.action_request(name, args, active),
            "browser_screenshot"
                if !args["region"].is_null()
                    || !args["reference"].is_null()
                    || !args["annotate"].is_null()
                    || !args["compare_to"].is_null()
                    || args["save_baseline"] == true =>
            {
                self.visual_capture(args)
            }
            "browser_screenshot" => {
                let (_, session) = self.page(args)?;
                self.frame(&session)?;
                let mut params =
                    json!({"format":"png","fromSurface":true,"captureBeyondViewport":false});
                if args["full_page"] == true {
                    let metrics =
                        self.cdp
                            .call("Page.getLayoutMetrics", json!({}), Some(&session))?;
                    let size = &metrics["cssContentSize"];
                    let w = size["width"]
                        .as_f64()
                        .filter(|v| v.is_finite() && *v > 0. && *v <= 4096.)
                        .ok_or("Page too wide")?
                        .ceil();
                    let h = size["height"]
                        .as_f64()
                        .filter(|v| v.is_finite() && *v > 0. && *v <= 8192.)
                        .ok_or("Page too tall")?
                        .ceil();
                    if w * h > 8_000_000. {
                        return Err("Full-page screenshot exceeds pixel budget".into());
                    }
                    params["captureBeyondViewport"] = json!(true);
                    params["clip"] = json!({"x":0,"y":0,"width":w,"height":h,"scale":1});
                }
                let r = self
                    .cdp
                    .call("Page.captureScreenshot", params, Some(&session))?;
                let data = field(&r, "data")?;
                if data.len() > 5 * 1024 * 1024 {
                    return Err("Screenshot exceeds limit".into());
                }
                Ok(json!({"type":"image","mimeType":"image/png","data":data}))
            }
            _ => Err("Unknown browser tool".into()),
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn url_scope() {
        for u in [
            "https://example.com",
            "http://127.0.0.1:1234/x",
            "about:blank",
        ] {
            assert!(super::web_url(u), "{u}");
        }
        for u in [
            "file:///C:/test",
            "javascript:alert(1)",
            "chrome://settings",
            "https://user:pass@example.com",
            "http://a\\b",
        ] {
            assert!(!super::web_url(u), "{u}");
        }
    }
}
