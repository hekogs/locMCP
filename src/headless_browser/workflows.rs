use super::*;
use std::collections::{HashSet, VecDeque};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct WorkflowState {
    labels: HashMap<String, String>,
    upload: Option<UploadPreview>,
    traces: VecDeque<Value>,
}
struct UploadPreview {
    id: String,
    page: String,
    frame: String,
    loader: String,
    origin: String,
    reference: String,
    observation: String,
    paths: Value,
    files: Vec<String>,
    when: Instant,
    generation: u64,
}
pub(super) struct ActionMark {
    pub(super) frame_id: String,
    pub(super) action_id: String,
    page: String,
    session: String,
    root: String,
    targets: HashSet<String>,
    cursor: u64,
    trace: bool,
    when: Instant,
}
fn origin(raw: &str) -> Result<String> {
    let u = raw
        .parse::<axum::http::Uri>()
        .map_err(|_| "Invalid destination origin")?;
    match (u.scheme_str(), u.authority()) {
        (Some(s @ ("http" | "https")), Some(a)) if !a.as_str().contains('@') => {
            Ok(format!("{s}://{a}"))
        }
        _ => Err("Expected HTTP(S) origin".into()),
    }
}
fn closed_dialog() -> Value {
    json!({"open":false,"kind":null,"blocked":false})
}
fn dialog_data(raw: &Value) -> Value {
    let kind = match raw["type"].as_str() {
        Some("beforeunload") => "beforeunload",
        Some("prompt") => "prompt",
        Some("alert") => "alert",
        Some("confirm") => "confirm",
        _ => "javascript",
    };
    json!({"open":true,"blocked":true,"kind":kind,"next":"Inspect dialog; explicitly choose whether to handle it."})
}
fn page_rows(
    infos: &Value,
    owned: &HashMap<String, String>,
    labels: &HashMap<String, String>,
) -> Vec<Value> {
    let Some(items) = infos["targetInfos"].as_array() else {
        return vec![];
    };
    let allowed: Vec<&Value> = items
        .iter()
        .filter(|t| {
            t["type"] == "page"
                && t["targetId"].as_str().is_some()
                && t["url"].as_str().is_some_and(web_url)
        })
        .collect();
    let mut ids: HashSet<&str> = allowed
        .iter()
        .filter_map(|t| t["targetId"].as_str().filter(|id| owned.contains_key(*id)))
        .collect();
    for _ in 0..8 {
        let before = ids.len();
        for t in &allowed {
            if let (Some(child), Some(parent)) = (t["targetId"].as_str(), t["openerId"].as_str())
                && ids.contains(parent)
                && allowed.iter().any(|o| {
                    o["targetId"] == parent && o["browserContextId"] == t["browserContextId"]
                })
            {
                ids.insert(child);
            }
        }
        if ids.len() == before {
            break;
        }
    }
    let mut rows:Vec<_>=allowed.iter().filter_map(|t|{
        let id=t["targetId"].as_str()?;
        ids.contains(id).then(||json!({"page_id":id,"title":t["title"].as_str().unwrap_or("").chars().take(256).collect::<String>(),
            "url":t["url"],"label":labels.get(id),"opener_page_id":t["openerId"].as_str().filter(|p|ids.contains(p))}))
    }).collect();
    rows.sort_by(|a, b| a["page_id"].as_str().cmp(&b["page_id"].as_str()));
    rows
}
fn wait_download_status(
    timeout: Duration,
    mut sample: impl FnMut() -> Result<Value>,
) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let state = sample()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero()
            || !matches!(
                state["status"].as_str(),
                Some("awaiting_start" | "in_progress")
            )
        {
            return Ok(state);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

impl Browser {
    fn wf_rows(&mut self) -> Result<Vec<Value>> {
        let r = self.cdp.call("Target.getTargets", json!({}), None)?;
        if let Some(ts) = r["targetInfos"].as_array() {
            self.pages
                .retain(|id, _| ts.iter().any(|t| t["targetId"] == id.as_str()));
            self.wf
                .labels
                .retain(|id, _| ts.iter().any(|t| t["targetId"] == id.as_str()));
        }
        Ok(page_rows(&r, &self.pages, &self.wf.labels))
    }
    pub(super) fn wf_prepare_page(&mut self, args: &Value) -> Result<()> {
        if let Some(id) = args["page_id"].as_str() {
            if self.pages.contains_key(id) {
                return Ok(());
            }
            if !self.wf_rows()?.iter().any(|r| r["page_id"] == id) {
                return Err(
                    "UNKNOWN_PAGE: inspect browser_pages and select an owned page_id".into(),
                );
            }
            if self.pages.len() >= 8 {
                return Err("Page limit reached".into());
            }
            self.attach(id)?;
        } else {
            let rows = self.wf_rows()?;
            if rows.len() != 1 || self.pages.len() != 1 {
                return Err("AMBIGUOUS_PAGE: use browser_pages and specify page_id".into());
            }
        }
        Ok(())
    }
    pub(super) fn wf_pages(&mut self, args: &Value) -> Result<Value> {
        let op = args["operation"].as_str().unwrap_or("list");
        let rows = self.wf_rows()?;
        if op == "list" {
            return Ok(json!({"pages":rows,"requires_page_id":rows.len()!=1}));
        }
        let id = field(args, "page_id")?;
        if !rows.iter().any(|r| r["page_id"] == id) {
            return Err("UNKNOWN_PAGE".into());
        }
        match op {
            "label" => {
                let label = field(args, "label")?.trim();
                if label.len() > 100 || label.chars().any(char::is_control) {
                    return Err("Invalid label".into());
                }
                if !label.is_empty() && self.wf.labels.iter().any(|(k, v)| k != id && v == label) {
                    return Err("Choose a unique page label".into());
                }
                if label.is_empty() {
                    self.wf.labels.remove(id);
                } else {
                    self.wf.labels.insert(id.into(), label.into());
                }
                Ok(json!({"page_id":id,"label":label}))
            }
            "activate" => {
                if !self.headless() && (args["headed"] != true || !self.lease_active()) {
                    return Err(
                        "Visible tab activation requires explicit headed:true and active grant"
                            .into(),
                    );
                }
                self.wf_prepare_page(args)?;
                self.cdp
                    .call("Target.activateTarget", json!({"targetId":id}), None)?;
                self.observation = None;
                Ok(json!({"page_id":id,"activated":true,"next":"Take a fresh snapshot."}))
            }
            _ => Err("Unknown pages operation".into()),
        }
    }
    pub(super) fn wf_live_dialog(&self, session: &str) -> Value {
        self.cdp
            .wf_open_dialog(session)
            .as_ref()
            .map(dialog_data)
            .unwrap_or_else(closed_dialog)
    }
    pub(super) fn wf_mark(&mut self, page: &str, session: &str, trace: bool) -> Result<ActionMark> {
        let root = self.pages.get(page).ok_or("Unknown page")?.clone();
        let targets = self
            .wf_rows()?
            .iter()
            .filter_map(|r| r["page_id"].as_str().map(str::to_owned))
            .collect();
        let (_, frame_id, _) = self.frame(session)?;
        Ok(ActionMark {
            page: page.into(),
            root,
            session: session.into(),
            frame_id,
            targets,
            cursor: self.cdp.event_cursor(),
            trace,
            when: Instant::now(),
            action_id: Uuid::new_v4().simple().to_string(),
        })
    }
    pub(super) fn wf_report(&mut self, m: &ActionMark) -> Result<Value> {
        let tab_rows = self.wf_rows()?;
        let tabs_after = tab_rows.len();
        let (gap, events) = self
            .cdp
            .wf_events_since(m.cursor, &[m.session.as_str(), m.root.as_str(), ""]);
        let mut dialog = self.wf_live_dialog(&m.session);
        if dialog["open"] != true {
            dialog = self.wf_live_dialog(&m.root);
        }
        if dialog["open"] != true
            && let Some(evt) = events.iter().rev().find(|e| {
                matches!(
                    e["method"].as_str(),
                    Some("Page.fileChooserOpened" | "DeviceAccess.deviceRequestPrompted")
                )
            })
        {
            dialog = json!({"open":true,"kind":evt["data"]["kind"],"blocked":true,"observed_opening":true,
                    "still_open_verified":false,"next":"Use an approved file preview and native set_files, or hand the permission decision to the user."});
        }
        let popups: Vec<Value> = tab_rows
            .into_iter()
            .filter(|t| {
                t["opener_page_id"] == m.page
                    && !m.targets.contains(t["page_id"].as_str().unwrap_or(""))
            })
            .map(|t| t["page_id"].clone())
            .collect();
        let download_started = events.iter().any(|e| {
            e["method"] == "Browser.downloadWillBegin" && e["data"]["frame_id"] == m.frame_id
        });
        let gestures = events
            .iter()
            .filter(|e| e["method"] == "Page.windowOpen" && e["data"]["user_gesture"] == true)
            .count();
        let attributable = !gap && popups.len() == 1 && gestures == 1;
        let mut out = json!({"action_id":m.action_id,"dialog":dialog,"popups":popups,"download_started":download_started,
            "event_history_complete":!gap,"new_tab_gesture_verified":attributable,"new_tab_attribution":"same opener, new target, and a unique user-gesture popup event during the observed action interval"});
        if m.trace {
            let mut failures = Vec::new();
            let mut errors = 0usize;
            for e in &events {
                match e["method"].as_str() {
                    Some("Runtime.exceptionThrown") => errors += 1,
                    Some("Network.loadingFailed") => {
                        if failures.len() < 12 {
                            failures
                                .push(json!({"kind":"transport","canceled":e["data"]["canceled"]}));
                        }
                    }
                    Some("Network.responseReceived")
                        if e["data"]["status"]
                            .as_f64()
                            .is_some_and(|s| (400.0..600.0).contains(&s))
                            && failures.len() < 12 =>
                    {
                        failures.push(json!({"kind":"http","status":e["data"]["status"]}));
                    }
                    _ => {}
                }
            }
            let trace = json!({"action_id":m.action_id,"page_id":m.page,"elapsed_ms":m.when.elapsed().as_millis() as u64,
              "event_history_complete":!gap,"before":{"owned_pages":m.targets.len(),"event_cursor":m.cursor},"after":{"owned_pages":tabs_after,"event_cursor":self.cdp.event_cursor(),"blocked":dialog["blocked"]},"page_errors":errors,"request_failures":failures,"popup_count":popups.len(),
              "dialog_kind":dialog["kind"],"download_started":download_started,"attribution":"same page/session during action, not proof of causality"});
            self.wf.traces.retain(|t| t["action_id"] != m.action_id);
            if self.wf.traces.len() >= 16 {
                self.wf.traces.pop_front();
            }
            self.wf.traces.push_back(trace.clone());
            out["trace"] = trace;
        }
        Ok(out)
    }
    pub(super) fn wf_trace(&self, args: &Value) -> Result<Value> {
        let action = field(args, "action_id")?;
        let found = self.wf.traces.iter().find(|t| {
            t["action_id"] == action && args["page_id"].as_str().is_none_or(|p| t["page_id"] == p)
        });
        found
            .cloned()
            .ok_or_else(|| "Trace not retained. Use trace:true on the action.".into())
    }
    pub(super) fn wf_wait_result(
        &mut self,
        m: &ActionMark,
        kind: &str,
        active: &impl Fn() -> bool,
        timeout_ms: u64,
    ) -> Result<Value> {
        if !matches!(kind, "new_tab" | "download_started") {
            return Err("Invalid action expectation".into());
        }
        let end = Instant::now() + Duration::from_millis(timeout_ms.clamp(0, 8000));
        loop {
            if !active() || !self.lease_active() {
                return Err("BROWSER_REVOKED".into());
            }
            let mut r = self.wf_report(m)?;
            let count = r["popups"].as_array().map_or(0, Vec::len);
            let matched = if kind == "new_tab" {
                count == 1 && r["new_tab_gesture_verified"] == true
            } else {
                r["download_started"] == true
            };
            r["matched"] = json!(matched);
            if matched
                || (kind == "new_tab" && count > 1)
                || Instant::now() >= end
                || r["dialog"]["blocked"] == true
            {
                if kind == "new_tab" && count > 1 {
                    r["reason"] = json!("AMBIGUOUS_POPUP");
                }
                return Ok(r);
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    pub(super) fn wf_upload_preview(&mut self, args: &Value) -> Result<Value> {
        let (page, _) = self.page(args)?;
        let observation = field(args, "observation_id")?;
        let reference = field(args, "reference")?;
        let obs = self.observation.as_ref().ok_or("Fresh snapshot required")?;
        if obs.page != page
            || obs.when.elapsed() >= Duration::from_secs(30)
            || !obs.refs.get(observation).is_some_and(|r| r.0 == -1)
            || !obs.refs.get(reference).is_some_and(|r| r.0 > 0)
        {
            return Err("STALE_BROWSER_OBSERVATION".into());
        }
        let dest = origin(&obs.url)?;
        let frame = obs.frame.clone();
        let loader = obs.loader.clone();
        let node_id = obs.refs.get(reference).ok_or("STALE_REFERENCE")?.0;
        let f = self.resolve_frame_context(&json!({"page_id":page,"frame_id":frame}))?;
        if f.frame != frame || f.loader != loader || origin(&f.url)? != dest {
            return Err("UPLOAD_PREVIEW_STALE".into());
        }
        let info = self.cdp.call(
            "DOM.describeNode",
            json!({"backendNodeId":node_id}),
            Some(&f.session),
        )?;
        let attrs = info["node"]["attributes"]
            .as_array()
            .ok_or("Expected native file input")?;
        if info["node"]["nodeName"] != "INPUT"
            || !attrs.as_chunks::<2>().0.iter().any(|pair| {
                pair[0] == "type"
                    && pair[1]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("file"))
            })
        {
            return Err("Expected native file input".into());
        }
        if args["paths"]
            .as_array()
            .is_some_and(|paths| paths.len() > 1)
            && !attrs.as_chunks::<2>().0.iter().any(|p| p[0] == "multiple")
        {
            return Err("File input is single-file".into());
        }
        self.check_frame_context(&f)?;
        if self.uploads.is_none() {
            self.uploads = Some(crate::browser_profiles::UploadStaging::new()?);
        }
        let files = self
            .uploads
            .as_mut()
            .ok_or("Upload staging unavailable")?
            .stage(&self.workspace, &args["paths"])?;
        let mut manifest = Vec::new();
        for (p, file) in args["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .zip(files.iter())
        {
            let size = std::fs::metadata(file)
                .map_err(|_| "Unable to verify staged size")?
                .len();
            manifest.push(json!({"workspace_path":p,"bytes":size}));
        }
        let id = Uuid::new_v4().simple().to_string();
        self.wf.upload = Some(UploadPreview {
            id: id.clone(),
            page: page.clone(),
            reference: reference.into(),
            observation: observation.into(),
            origin: dest.clone(),
            frame,
            loader,
            paths: args["paths"].clone(),
            files,
            when: Instant::now(),
            generation: self.handoff_generation,
        });
        Ok(
            json!({"upload_preview_id":id,"page_id":page,"receiving_page_origin":dest,"files":manifest,"uploaded":false,
            "note":"No data sent. This is the origin receiving the file input, not a guarantee of the eventual server destination. Confirm before assigning these files."}),
        )
    }
    pub(super) fn wf_consume_upload(
        &mut self,
        obs: &Observation,
        args: &Value,
    ) -> Result<Vec<String>> {
        let p = self
            .wf
            .upload
            .take()
            .ok_or("UPLOAD_PREVIEW_REQUIRED: preview exact files and receiving page first")?;
        if p.id != field(args, "upload_preview_id")?
            || p.page != obs.page
            || p.reference != field(args, "reference")?
            || p.observation != field(args, "observation_id")?
            || !obs.refs.contains_key(&p.observation)
            || p.frame != obs.frame
            || p.loader != obs.loader
            || p.origin != origin(&obs.url)?
            || args
                .get("paths")
                .is_some_and(|specified| specified != &p.paths)
            || p.generation != self.handoff_generation
            || p.when.elapsed() >= Duration::from_secs(30)
        {
            return Err(
                "UPLOAD_PREVIEW_STALE: take a fresh snapshot, preview and confirm again".into(),
            );
        }
        Ok(p.files)
    }
    fn wf_progress(&self, expected_frame: &str) -> Result<Value> {
        let (_, frame, old, when) = self.download.as_ref().ok_or("NO_ARMED_DOWNLOAD")?;
        if frame != expected_frame {
            return Err("DOWNLOAD_PAGE_CHANGED".into());
        }
        if when.elapsed() >= Duration::from_secs(30) {
            return Err("DOWNLOAD_PERMISSION_EXPIRED".into());
        }
        let events = self.cdp.download_events();
        let mut starts = events.iter().filter(|e| {
            e["method"] == "Browser.downloadWillBegin"
                && e["data"]["guid"]
                    .as_str()
                    .is_some_and(|id| !old.iter().any(|s| s == id))
        });
        let Some(start) = starts.next() else {
            return Ok(
                json!({"status":"awaiting_start","saved":false,"bytes":0,"total_bytes":null}),
            );
        };
        if starts.next().is_some() || start["data"]["frame_id"] != frame.as_str() {
            return Err("UNEXPECTED_DOWNLOAD".into());
        }
        let guid = field(&start["data"], "guid")?;
        let progress = events
            .iter()
            .rev()
            .find(|e| e["method"] == "Browser.downloadProgress" && e["data"]["guid"] == guid);
        let p = progress.map(|e| &e["data"]);
        let bytes = p
            .and_then(|d| d["received_bytes"].as_f64())
            .filter(|n| n.is_finite() && *n >= 0.)
            .unwrap_or(0.) as u64;
        let total = p
            .and_then(|d| d["total_bytes"].as_f64())
            .filter(|n| n.is_finite() && *n > 0.)
            .map(|n| n as u64);
        if bytes > 1_048_576 || total.is_some_and(|n| n > 1_048_576) {
            return Err("DOWNLOAD_SIZE_EXCEEDED".into());
        }
        let status = match p.and_then(|d| d["state"].as_str()) {
            Some("completed") => "ready",
            Some("canceled") => "canceled",
            _ => "in_progress",
        };
        Ok(
            json!({"status":status,"saved":false,"name":start["data"]["name"],"bytes":bytes,"total_bytes":total}),
        )
    }
    pub(super) fn wf_disarm(&mut self) -> Result<()> {
        if let Some((_, _, old, _)) = &self.download {
            for e in self.cdp.download_events() {
                if e["method"] == "Browser.downloadWillBegin"
                    && let Some(g) = e["data"]["guid"]
                        .as_str()
                        .filter(|g| !old.iter().any(|x| x == g))
                {
                    let _ = self
                        .cdp
                        .call("Browser.cancelDownload", json!({"guid":g}), None);
                }
            }
        }
        let r = self.cdp.call(
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny","eventsEnabled":true}),
            None,
        );
        self.download.take();
        r.map(|_| ())
    }
    pub(super) fn wf_download(
        &mut self,
        args: &Value,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        let op = field(args, "operation")?;
        let (page, session) = self.page(args)?;
        let frame = if args.get("frame_id").is_some() {
            self.resolve_frame_context(args)?.frame
        } else {
            self.frame(&session)?.1
        };
        if op != "save"
            && self
                .download
                .as_ref()
                .is_some_and(|(_, allowed, _, _)| *allowed != frame)
        {
            return Err("DOWNLOAD_PAGE_CHANGED: use the original page and frame".into());
        }
        if op == "status" {
            let ms = args.get("wait_ms").map_or(Ok(0), |v| {
                v.as_u64().filter(|n| *n <= 8000).ok_or("Invalid wait_ms")
            })?;
            if ms == 0 {
                return self.wf_progress(&frame);
            }
            return wait_download_status(Duration::from_millis(ms), || {
                if !active() || !self.lease_active() {
                    return Err("BROWSER_REVOKED".into());
                }
                if !self.lease.as_ref().is_some_and(|l| l.detached()) {
                    self.cdp.verify_placement()?;
                }
                self.wf_progress(&frame)
            });
        }
        let path = field(args, "path")?;
        if path.is_empty() || path.len() > 1024 {
            return Err("Invalid workspace-relative output path".into());
        }
        let mut trigger = Value::Null;
        if op == "save" {
            let obs = field(args, "observation_id")?;
            let reference = field(args, "reference")?;
            if !self.observation.as_ref().is_some_and(|o| {
                o.page == page
                    && o.frame == frame
                    && o.when.elapsed() < Duration::from_secs(30)
                    && o.refs.get(obs).is_some_and(|r| r.0 == -1)
                    && o.refs.get(reference).is_some_and(|r| r.0 > 0)
            }) {
                return Err("STALE_BROWSER_OBSERVATION".into());
            }
            self.execute(
                "browser_download",
                &json!({"operation":"arm","page_id":page}),
                active,
            )?;
            if let Some(d) = self.download.as_mut() {
                d.1 = frame.clone();
            } else {
                return Err("DOWNLOAD_NOT_ARMED".into());
            }
            let mut action = args.clone();
            action["action"] = json!("click");
            if let Some(obj) = action.as_object_mut() {
                obj.remove("operation");
                obj.remove("expect");
                obj.remove("observe");
                obj.remove("path");
            }
            match self.execute("browser_action", &action, active) {
                Ok(v) => {
                    if v["delivery"] == "not_delivered"
                        || v["delivery_status"] == "not_delivered"
                        || v["status"] == "not_delivered"
                    {
                        self.wf_disarm()?;
                        return Ok(json!({"saved":false,"status":"not_delivered","trigger":v}));
                    }
                    trigger = v;
                }
                Err(_) => {
                    trigger = json!({"status":"unknown","note":"Delivery uncertain, do not replay the click."});
                }
            }
        } else if op != "wait" {
            return Err("Unknown download operation".into());
        }
        let deadline = Instant::now()
            + Duration::from_millis(args["timeout_ms"].as_u64().unwrap_or(6000).clamp(100, 8000));
        let mut progress = Vec::new();
        loop {
            if !active() || !self.lease_active() {
                self.wf_disarm()?;
                return Err("BROWSER_REVOKED".into());
            }
            if !self.lease.as_ref().is_some_and(|l| l.detached())
                && let Err(e) = self.cdp.verify_placement()
            {
                self.wf_disarm()?;
                return Err(e);
            }
            let state = match self.wf_progress(&frame) {
                Ok(s) => s,
                Err(e) => {
                    self.wf_disarm()?;
                    return Ok(
                        json!({"status":"failed","error":e,"saved":false,"trigger":trigger,"progress":progress}),
                    );
                }
            };
            if progress.last() != Some(&state) && progress.len() < 16 {
                progress.push(state.clone())
            }
            if state["status"] == "ready" {
                let result = (|| -> Result<Value> {
                    self.cdp.call(
                        "Browser.setDownloadBehavior",
                        json!({"behavior":"deny","eventsEnabled":true}),
                        None,
                    )?;
                    let latest = self.wf_progress(&frame)?;
                    if latest["status"] != "ready" {
                        return Err("Download changed before export".into());
                    }
                    let (mut stage, bound, old, when) =
                        self.download.take().ok_or("NO_ARMED_DOWNLOAD")?;
                    if !active()
                        || !self.lease_active()
                        || when.elapsed() >= Duration::from_secs(30)
                        || bound != frame
                    {
                        return Err("DOWNLOAD_PERMISSION_EXPIRED".into());
                    }
                    let events = self.cdp.download_events();
                    let mut starts = events.iter().filter(|e| {
                        e["method"] == "Browser.downloadWillBegin"
                            && e["data"]["frame_id"] == bound
                            && e["data"]["guid"]
                                .as_str()
                                .is_some_and(|g| !old.iter().any(|id| g == id))
                    });
                    let guid = starts
                        .next()
                        .and_then(|e| e["data"]["guid"].as_str())
                        .ok_or("Download event lost")?;
                    if starts.next().is_some() {
                        return Err("UNEXPECTED_DOWNLOAD".into());
                    }
                    let bytes = stage.export(guid, &self.workspace, path)?;
                    Ok(
                        json!({"status":"completed","saved":true,"name":latest["name"],"path":path,"bytes":bytes,"progress":progress,"trigger":trigger}),
                    )
                })();
                return match result {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        self.wf_disarm()?;
                        Ok(
                            json!({"status":"failed","saved":false,"error":e,"progress":progress,"trigger":trigger}),
                        )
                    }
                };
            }
            if state["status"] == "canceled" {
                self.wf_disarm()?;
                return Ok(
                    json!({"status":"canceled","saved":false,"trigger":trigger,"progress":progress}),
                );
            }
            if Instant::now() >= deadline {
                return Ok(
                    json!({"status":"pending","saved":false,"last":state,"trigger":trigger,"progress":progress,
                "next":"Use wait with the same page and path, or cancel. Do not repeat the click."}),
                );
            }
            std::thread::sleep(Duration::from_millis(70));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_requires_owned_opener_in_same_context() {
        let infos = json!({"targetInfos":[{"targetId":"owned","type":"page","url":"about:blank","browserContextId":"a"},
            {"targetId":"good","type":"page","url":"https://three.test/","openerId":"owned","browserContextId":"a"},
            {"targetId":"bad","type":"page","url":"https://three.test/","openerId":"owned","browserContextId":"b"},
            {"targetId":"other","type":"page","url":"about:blank"}]});
        let rows = page_rows(
            &infos,
            &HashMap::from([("owned".to_string(), String::new())]),
            &HashMap::new(),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["page_id"], "good");
        assert_eq!(rows[0]["opener_page_id"], "owned");
    }
    #[test]
    fn status_wait_preserves_pending_and_handles_completion_and_revocation() {
        let mut steps = ["awaiting_start", "in_progress", "ready"].into_iter();
        let result = wait_download_status(Duration::from_secs(3), || {
            Ok(json!({"status":steps.next().unwrap()}))
        })
        .unwrap();
        assert_eq!(result["status"], "ready");
        for state in ["in_progress", "canceled"] {
            assert_eq!(
                wait_download_status(Duration::ZERO, || Ok(json!({"status":state}))).unwrap()["status"],
                state
            );
        }
        assert!(
            wait_download_status(Duration::from_secs(3), || Err("BROWSER_REVOKED".into())).is_err()
        );
    }
    #[test]
    fn upload_discloses_recipient_not_credentials_paths_or_fragments() {
        assert_eq!(
            origin("https://example.test:8443/private?q=secret").unwrap(),
            "https://example.test:8443"
        );
        assert!(origin("https://name:secret@example.test/").is_err());
    }
}
