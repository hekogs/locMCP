use super::frames::FrameContext;
use super::*;
use std::collections::HashSet;

const READ_READY: &str = r#"function(checkEnabled){
 const e=this, d=e.ownerDocument, w=d.defaultView;
 if(!e.isConnected) return 'STALE_REFERENCE';
 if(!(e instanceof w.Element)) return 'TARGET_HIDDEN';
 let n=e, hops=0;
 while(n && hops++<128){
   const st=w.getComputedStyle(n);
   if(st.display==='none'||st.contentVisibility==='hidden'||Number(st.opacity)===0)return 'TARGET_HIDDEN';
   if(checkEnabled && (n.inert || n.getAttribute('aria-disabled')==='true'))return 'TARGET_DISABLED';
   n=n.assignedSlot||n.parentElement||n.getRootNode().host;
 }
 if(n)return 'TARGET_NOT_READY';
 const st=w.getComputedStyle(e);
 if(st.visibility!=='visible')return 'TARGET_HIDDEN';
 if(checkEnabled && e.matches(':disabled'))return 'TARGET_DISABLED';
 return 'OK';
}"#;
const CONTAINS_HIT: &str = r#"function(hit){let n=hit;for(let i=0;n&&i<128;i++){if(n===this)return true;n=n.assignedSlot||n.parentElement||n.getRootNode().host;}return false;}"#;

fn err_code(e: &str) -> (&'static str, &'static str) {
    let s = e.to_ascii_lowercase();
    if s.contains("upload_preview") || s.contains("upload preview") {
        return (
            "UPLOAD_PREVIEW_REQUIRED",
            "Take a fresh snapshot and preview the exact files and receiving origin before assigning them.",
        );
    }
    if s.contains("invalid css") || s.contains("invalid_selector") || s.contains("selector syntax")
    {
        return (
            "INVALID_SELECTOR",
            "Correct the selector or use an exact role and name.",
        );
    }
    if s.contains("frame_geometry_unsupported") {
        return (
            "FRAME_GEOMETRY_UNSUPPORTED",
            "Inspect the transformed frame; no coordinate approximation was attempted.",
        );
    }
    if s.contains("obscured")
        || s.contains("covered")
        || s.contains("hit target")
        || s.contains("occluded")
    {
        return (
            "TARGET_OBSCURED",
            "Inspect the covering element or dismiss it, then take a fresh snapshot.",
        );
    }
    if s.contains("background_tab") {
        return (
            "BACKGROUND_TAB",
            "Select the intended page explicitly and take a fresh snapshot.",
        );
    }
    if s.contains("dialog") || s.contains("modal") {
        return (
            "DIALOG_OPEN",
            "Inspect the dialog; handle it only if authorized.",
        );
    }
    if s.contains("target_moving") {
        return (
            "TARGET_MOVING",
            "Wait for layout to settle, then take a fresh snapshot.",
        );
    }
    if s.contains("target_disabled") {
        return ("TARGET_DISABLED", "Wait for the control to become enabled.");
    }
    if s.contains("target_hidden") || s.contains("no visible box") || s.contains("outside viewport")
    {
        return (
            "TARGET_HIDDEN",
            "Wait for the control to be visible, then take a fresh snapshot.",
        );
    }
    if s.contains("stale")
        || s.contains("changed")
        || s.contains("reference")
        || s.contains("snapshot")
        || s.contains("frame not found")
    {
        return (
            "STALE_BROWSER_OBSERVATION",
            "Take a fresh snapshot of the intended page and frame.",
        );
    }
    if s.contains("timeout") || s.contains("timed out") {
        return (
            "TIMEOUT",
            "Inspect the page and wait for the intended state; do not replay input.",
        );
    }
    if s.contains("revoked") || s.contains("lease") || s.contains("handoff") {
        return (
            "BROWSER_REVOKED",
            "Restore authorized access before observing the browser again.",
        );
    }
    if s.contains("tab") || s.contains("page_id") || s.contains("unknown page") {
        return (
            "PAGE_REQUIRED",
            "List pages and select the intended page_id.",
        );
    }
    if s.contains("protected") || s.contains("password") {
        return ("PROTECTED_FIELD", "Hand the protected step to the user.");
    }
    if s.contains("cdp") {
        return (
            "BROWSER_TRANSPORT",
            "Inspect browser status; never repeat a possibly delivered action automatically.",
        );
    }
    (
        "INVALID_ACTION",
        "Check action arguments, refresh the snapshot, and inspect the intended target.",
    )
}
fn failure(e: &str, attempted: bool) -> Value {
    let (code, next) = err_code(e);
    let mut out = json!({"ok":false,"code":code,"next":next,"retry_automatically":false,"delivery":if attempted{"delivery_unknown"}else{"not_delivered"}});
    if let Some(tag) = e.strip_prefix("TARGET_OBSCURED:") {
        out["blocker"] = json!({"tag":tag.chars().filter(|c|c.is_ascii_alphanumeric()||*c=='-').take(32).collect::<String>()});
    }
    out
}
fn validate_action_data(a: &Value) -> Result<()> {
    let op = field(a, "action")?;
    match op {
        "fill" | "type_text" => {
            let v = field(a, "text")?;
            if v.len() > 4096 || v.contains('\0') {
                return Err("Invalid text".into());
            }
        }
        "press" => {
            if !matches!(
                field(a, "key")?,
                "Enter"
                    | "Backspace"
                    | "Delete"
                    | "ArrowLeft"
                    | "ArrowRight"
                    | "ArrowUp"
                    | "ArrowDown"
                    | "Home"
                    | "End"
            ) {
                return Err("Unsupported editing key".into());
            }
        }
        "scroll" => {
            if !a["delta_y"]
                .as_i64()
                .is_some_and(|v| v != 0 && (-2000..=2000).contains(&v))
            {
                return Err("Invalid scroll delta".into());
            }
        }
        "set_checked" => {
            if !a["checked"].is_boolean() {
                return Err("Missing checked state".into());
            }
        }
        "select" => {
            if field(a, "value")?.len() > 512 {
                return Err("Option value too long".into());
            }
        }
        "click" | "double_click" | "hover" | "drag" | "set_files" => (),
        _ => return Err("Unsupported action".into()),
    }
    Ok(())
}
fn validate_options(a: &Value) -> Result<()> {
    if let Some(v) = a.get("timeout_ms")
        && !v.as_u64().is_some_and(|i| (100..=8000).contains(&i))
    {
        return Err("Invalid timeout_ms (100-8000)".into());
    }
    for key in ["observe", "trace"] {
        if a.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("Invalid {key}"));
        }
    }
    if let Some(e) = a.get("expect") {
        if matches!(e["kind"].as_str(), Some("new_tab" | "download_started")) {
            if e.as_object().is_none_or(|o| o.len() != 1) {
                return Err("Invalid event expectation".into());
            }
        } else {
            super::waits::validate_wait_condition(e)?
        }
    }
    Ok(())
}
impl Browser {
    pub(super) fn guard_action_scope(&mut self) -> Result<FrameContext> {
        if !self.lease_active()
            || self
                .lease
                .as_ref()
                .map_or(0, |l| l.lease().handoff_generation())
                != self.handoff_generation
        {
            return Err("BROWSER_REVOKED".into());
        }
        let scope = self
            .action_scope
            .clone()
            .ok_or("STALE_BROWSER_OBSERVATION")?;
        let f = self.resolve_frame_context(&scope)?;
        if scope["url"] != f.url
            || scope["loader"] != f.loader
            || scope["frame_id"] != f.frame
            || scope["page_id"] != f.page
        {
            return Err("STALE_DOCUMENT".into());
        }
        Ok(f)
    }
    pub(super) fn guard_public_target(&mut self, s: &str, id: i64) -> Result<()> {
        let f = self.guard_action_scope()?;
        if f.session != s {
            return Err("STALE_REFERENCE".into());
        }
        let group = "locmcp-private-check";
        let result = (|| -> Result<()> {
            let el = self.cdp.call(
                "DOM.resolveNode",
                json!({"backendNodeId":id,"executionContextId":f.context,"objectGroup":group}),
                Some(s),
            )?;
            let obj = field(&el["object"], "objectId")?;
            let r=self.cdp.call("Runtime.callFunctionOn",json!({"objectId":obj,"functionDeclaration":"function(css){let e=this,i=0;if(!e.isConnected)return false;while(e&&i++<128){if(e.matches(css))return false;e=e.assignedSlot||e.parentElement||e.getRootNode().host;}return !e;}","arguments":[{"value":super::observe::PRIVATE}],"returnByValue":true,"silent":true}),Some(s))?;
            if r["result"]["value"] != true {
                return Err("PROTECTED_FIELD".into());
            }
            Ok(())
        })();
        let _ = self.cdp.call(
            "Runtime.releaseObjectGroup",
            json!({"objectGroup":group}),
            Some(s),
        );
        result
    }
    pub(super) fn mutation_call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value> {
        if !self.lease_active()
            || self
                .lease
                .as_ref()
                .map_or(0, |l| l.lease().handoff_generation())
                != self.handoff_generation
        {
            return Err("BROWSER_REVOKED".into());
        }
        self.input_attempted = true;
        self.cdp.call(method, params, session)
    }
    fn read_quad(&mut self, s: &str, id: i64) -> Result<[f64; 8]> {
        let b = self
            .cdp
            .call("DOM.getBoxModel", json!({"backendNodeId":id}), Some(s))
            .map_err(|_| "TARGET_HIDDEN")?;
        let quad = b["model"]["content"]
            .as_array()
            .filter(|q| q.len() == 8)
            .ok_or("No visible box")?;
        let mut out = [0.; 8];
        for (i, v) in quad.iter().enumerate() {
            out[i] = v
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or("No visible box")?
        }
        let area = (0..4)
            .map(|i| {
                let j = (i + 1) % 4;
                out[2 * i] * out[2 * j + 1] - out[2 * j] * out[2 * i + 1]
            })
            .sum::<f64>()
            .abs();
        if area < 0.01 {
            return Err("TARGET_HIDDEN".into());
        }
        Ok(out)
    }
    pub(super) fn action_point(&mut self, s: &str, id: i64, scroll: bool) -> Result<(f64, f64)> {
        let f = self.guard_action_scope()?;
        if s != f.session {
            return Err("STALE_REFERENCE".into());
        }
        let enabled = self.action_scope.as_ref().is_some_and(|v| {
            matches!(
                v["action"].as_str(),
                Some("click" | "double_click" | "drag")
            )
        });
        if scroll {
            self.cdp.call(
                "DOM.scrollIntoViewIfNeeded",
                json!({"backendNodeId":id}),
                Some(s),
            )?;
        }
        let group = "locmcp-readiness";
        let result = (|| -> Result<(f64, f64)> {
            let el = self.cdp.call(
                "DOM.resolveNode",
                json!({"backendNodeId":id,"executionContextId":f.context,"objectGroup":group}),
                Some(s),
            )?;
            let obj = field(&el["object"], "objectId")?;
            let initial = self.read_quad(s, id)?;
            if enabled {
                std::thread::sleep(Duration::from_millis(32));
            }
            let b = self.read_quad(s, id)?;
            if initial
                .iter()
                .zip(b.iter())
                .any(|(a, b)| (a - b).abs() > 0.5)
            {
                return Err("TARGET_MOVING".into());
            }
            let st=self.cdp.call("Runtime.callFunctionOn",json!({"objectId":obj,"functionDeclaration":READ_READY,"arguments":[{"value":enabled}],"returnByValue":true,"silent":true}),Some(s))?;
            match st["result"]["value"].as_str() {
                Some("OK") => (),
                Some("TARGET_HIDDEN") => return Err("TARGET_HIDDEN".into()),
                Some("TARGET_DISABLED") => return Err("TARGET_DISABLED".into()),
                Some("STALE_REFERENCE") => return Err("STALE_REFERENCE".into()),
                _ => return Err("TARGET_NOT_READY".into()),
            }
            let x = ((b[0] + b[2] + b[4] + b[6]) / 4.).round();
            let y = ((b[1] + b[3] + b[5] + b[7]) / 4.).round();
            if x < 0. || y < 0. || x > 32768. || y > 32768. {
                return Err("Element outside viewport".into());
            }
            let hit = self.cdp.call(
                "DOM.getNodeForLocation",
                json!({"x":x as i32,"y":y as i32}),
                Some(s),
            )?;
            let other = hit["backendNodeId"].as_i64().ok_or("TARGET_OBSCURED")?;
            if other != id {
                let check=(|| -> Result<bool>{
         let h=self.cdp.call("DOM.resolveNode",json!({"backendNodeId":other,"executionContextId":f.context,"objectGroup":group}),Some(s))?;
         let o=field(&h["object"],"objectId")?;
         let r=self.cdp.call("Runtime.callFunctionOn",json!({"objectId":obj,"functionDeclaration":CONTAINS_HIT,"arguments":[{"objectId":o}],"returnByValue":true,"silent":true}),Some(s))?;
         Ok(r["result"]["value"]==true)
       })().unwrap_or(false);
                if !check {
                    let d = self
                        .cdp
                        .call(
                            "DOM.describeNode",
                            json!({"backendNodeId":other,"depth":0}),
                            Some(s),
                        )
                        .ok();
                    let tag = d
                        .as_ref()
                        .and_then(|r| r["node"]["nodeName"].as_str())
                        .unwrap_or("unknown");
                    let tag = match tag {
                        "DIV" | "SPAN" | "BUTTON" | "DIALOG" | "IFRAME" | "INPUT" | "A"
                        | "SECTION" | "ASIDE" | "P" | "IMG" | "LABEL" | "HTML" | "BODY" => tag,
                        _ => "element",
                    };
                    return Err(format!("TARGET_OBSCURED:{tag}"));
                }
            }
            self.check_frame_point(&f, x, y)
        })();
        let _ = self.cdp.call(
            "Runtime.releaseObjectGroup",
            json!({"objectGroup":group}),
            Some(s),
        );
        result
    }

    fn validate_batch_against(obs: &Observation, steps: &[Value], args: &Value) -> Result<()> {
        if steps.is_empty() || steps.len() > 20 {
            return Err("Expected 1–20 steps".into());
        }
        let mut seen = HashSet::new();
        let mut wait_budget = 0;
        for (index, s) in steps.iter().enumerate() {
            let a = field(s, "action")?;
            validate_options(s)?;
            let expect = s.get("expect").or_else(|| {
                if index + 1 == steps.len() {
                    args.get("expect")
                } else {
                    None
                }
            });
            if a == "wait" || expect.is_some() {
                wait_budget += s
                    .get("timeout_ms")
                    .or_else(|| args.get("timeout_ms"))
                    .and_then(Value::as_u64)
                    .unwrap_or(3000);
                if wait_budget > 16000 {
                    return Err("Combined batch wait budget exceeds 16000 ms".into());
                }
            }
            if matches!(a, "get" | "is" | "wait" | "snapshot") {
                if expect.is_some() {
                    return Err("Use expect only on a mutation step".into());
                }
                if matches!(a, "wait" | "snapshot") {
                    if s.get("reference").is_some() {
                        return Err("Unexpected reference on wait or snapshot".into());
                    }
                    if a == "wait" {
                        super::waits::validate_wait_condition(&s["condition"])?;
                    }
                    continue;
                }
                if !obs
                    .refs
                    .get(field(s, "reference")?)
                    .is_some_and(|r| r.0 > 0)
                {
                    return Err("Invalid batch read reference".into());
                }
                if a == "get" {
                    if s.get("property").is_some()
                        && !matches!(
                            s["property"].as_str(),
                            Some("all" | "text" | "name" | "role" | "bounds" | "states")
                        )
                    {
                        return Err("Invalid property".into());
                    }
                } else if !matches!(
                    s["state"].as_str(),
                    Some(
                        "visible"
                            | "enabled"
                            | "disabled"
                            | "checked"
                            | "selected"
                            | "expanded"
                            | "focused"
                            | "pressed"
                            | "readonly"
                            | "required"
                            | "busy"
                    )
                ) || s.get("equals").is_some_and(|v| !v.is_boolean())
                {
                    return Err("Invalid state or expected boolean".into());
                }
                continue;
            }
            if !matches!(
                a,
                "click"
                    | "double_click"
                    | "hover"
                    | "scroll"
                    | "fill"
                    | "type_text"
                    | "press"
                    | "set_checked"
                    | "select"
                    | "drag"
            ) {
                return Err("Unsupported batch action".into());
            }
            for k in if a == "drag" {
                &["reference", "target_reference"][..]
            } else {
                &["reference"][..]
            } {
                let v = field(s, k)?;
                if !seen.insert(v) || !obs.refs.get(v).is_some_and(|r| r.0 > 0) {
                    return Err("Invalid or duplicate batch reference".into());
                }
            }
            validate_action_data(s)?;
        }
        Ok(())
    }
    fn batch_read(
        &mut self,
        obs: &Observation,
        id: &Value,
        step: &Value,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        if !active() || obs.when.elapsed() >= Duration::from_secs(30) {
            return Err("STALE_BROWSER_OBSERVATION".into());
        }
        let f = self.guard_action_scope()?;
        if self.wf_live_dialog(&f.session)["open"] == true
            || self.wf_live_dialog(&f.root_session)["open"] == true
        {
            return Err("DIALOG_OPEN".into());
        }
        let mut query = json!({"page_id":obs.page,"frame_id":obs.frame});
        let mut row = match field(step, "action")? {
            "wait" => {
                query["condition"] = step["condition"].clone();
                query["timeout_ms"] = step["timeout_ms"].clone();
                let wait = self.wait_states(&query, active)?;
                json!({"ok":wait["matched"],"code":wait["code"],"wait":wait})
            }
            "snapshot" => {
                let tree = self.observe_v2("browser_snapshot", &query)?;
                json!({"ok":true,"observation":tree})
            }
            op => {
                query["observation_id"] = id.clone();
                query["reference"] = step["reference"].clone();
                query["state"] = step["state"].clone();
                query["property"] = step["property"].clone();
                let tool = if op == "get" {
                    "browser_get"
                } else {
                    "browser_is"
                };
                let mut result = self.observe_from(tool, &query, Some(obs))?;
                if op == "is" && step.get("equals").is_some_and(|v| *v != result["value"]) {
                    result["ok"] = json!(false);
                    result["code"] = json!("STATE_MISMATCH");
                }
                result
            }
        };
        if !active() {
            return Err("BROWSER_REVOKED".into());
        }
        self.guard_action_scope()?;
        row["action"] = step["action"].clone();
        row["delivered"] = json!(false);
        Ok(row)
    }
    fn active_page_for_input(&mut self, f: &FrameContext) -> Result<()> {
        if self.pages.len() <= 1 {
            return Ok(());
        }
        let r=self.cdp.call("Runtime.evaluate",json!({"expression":"document.visibilityState","contextId":f.context,"returnByValue":true,"silent":true}),Some(&f.session))?;
        if r["result"]["value"].as_str() != Some("visible") {
            return Err("BACKGROUND_TAB".into());
        }
        Ok(())
    }
    fn action_step(
        &mut self,
        obs: &Observation,
        step: &Value,
        active: &impl Fn() -> bool,
    ) -> Value {
        self.input_attempted = false;
        let mut sent = false;
        let mut signals = Value::Null;
        let mut best_effort_mark = None;
        let result = (|| -> Result<Value> {
            if !active() {
                return Err("BROWSER_REVOKED".into());
            }
            if obs.when.elapsed() >= Duration::from_secs(30) {
                return Err("STALE_BROWSER_OBSERVATION".into());
            }
            let (_, root) = self.page(&json!({"page_id":obs.page}))?;
            let pre_dialog = self.wf_live_dialog(&root);
            if pre_dialog["open"] == true {
                signals = json!({"dialog":pre_dialog});
                return Err("DIALOG_OPEN".into());
            }
            let f = self.guard_action_scope()?;
            let is_root = self.frame(&root)?.1 == f.frame;
            let modal = self.wf_live_dialog(&f.session);
            if modal["open"] == true || self.wf_live_dialog(&f.root_session)["open"] == true {
                return Err("DIALOG_OPEN".into());
            }
            self.active_page_for_input(&f)?;
            if let Some(c) = step.get("expect")
                && !matches!(c["kind"].as_str(), Some("new_tab" | "download_started"))
            {
                self.preflight_wait_condition(c, &f)?;
            }
            let mut mark = self.wf_mark(&f.page, &f.session, step["trace"] == true)?;
            mark.frame_id = f.frame.clone();
            best_effort_mark = Some(mark);
            if !active() || obs.when.elapsed() >= Duration::from_secs(30) {
                return Err("BROWSER_REVOKED".into());
            }
            self.apply(obs, &f.session, step)?;
            sent = true;
            if !active() || !self.lease_active() {
                return Err("BROWSER_REVOKED".into());
            }
            let mark = best_effort_mark.as_ref().unwrap();
            signals = self.wf_report(mark)?;
            let mut out =
                json!({"ok":true,"delivery":"delivered_unverified","retry_automatically":false});
            let timeout = step["timeout_ms"].as_u64().unwrap_or(1500);
            if let Some(e) = step.get("expect") {
                let event_kind = e["kind"]
                    .as_str()
                    .filter(|k| matches!(*k, "new_tab" | "download_started"));
                let blocked = signals["dialog"]["blocked"] == true;
                if event_kind.is_none() && blocked {
                    out["ok"] = json!(false);
                    out["code"] = json!("DIALOG_OPEN");
                    out["next"] = json!("Inspect the blocking dialog; do not replay the action.");
                } else {
                    let checked = if let Some(k) = event_kind {
                        self.wf_wait_result(mark, k, active, timeout)?
                    } else {
                        let mut request =
                            json!({"page_id":f.page,"condition":e,"timeout_ms":timeout});
                        if !is_root {
                            request["frame_id"] = json!(f.frame);
                        }
                        self.wait_states(&request, active)?
                    };
                    let ok = checked["matched"] == true;
                    out["ok"] = json!(ok);
                    out["delivery"] = json!(if ok {
                        "delivered_verified"
                    } else {
                        "delivered_unverified"
                    });
                    if !ok {
                        out["code"] = json!("EXPECT_NOT_MET");
                        out["next"] = json!("Inspect the new state; do not replay the action.");
                    }
                    out["verification"] = checked;
                }
            } else if step["action"] == "set_checked" || step["action"] == "select" {
                out["delivery"] = json!("delivered_verified");
                if !self.input_attempted {
                    out["already_satisfied"] = json!(true);
                }
            }
            Ok(out)
        })();
        if !active() || !self.lease_active() {
            let mut out = failure("BROWSER_REVOKED", self.input_attempted);
            if sent {
                out["delivery"] = json!("delivered_unverified");
            }
            return out;
        }
        if (signals.is_null() || step.get("expect").is_some())
            && let Some(m) = best_effort_mark.as_ref()
            && let Ok(s) = self.wf_report(m)
        {
            signals = s
        }
        let mut out = result.unwrap_or_else(|e| {
            let mut v = failure(&e, self.input_attempted);
            if sent {
                v["delivery"] = json!("delivered_unverified");
            }
            v
        });
        if !signals.is_null() {
            for k in [
                "action_id",
                "popups",
                "dialog",
                "download_started",
                "trace",
                "event_history_complete",
                "new_tab_attribution",
            ] {
                if let Some(v) = signals.get(k) {
                    out[k] = v.clone();
                }
            }
            if out["ok"] != true && out["dialog"]["blocked"] == true && self.input_attempted {
                out["code"] = json!("DIALOG_OPEN");
                out["next"] = json!("Inspect the dialog rather than replaying the action.");
            }
        }
        out
    }

    pub(super) fn action_request(
        &mut self,
        name: &str,
        args: &Value,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        let batch = name == "browser_action_batch";
        let obs = match self.observation.take() {
            Some(o) => o,
            None => return Ok(failure("STALE_BROWSER_OBSERVATION", false)),
        };
        let pre = (|| -> Result<()> {
            if !active() {
                return Err("BROWSER_REVOKED".into());
            }
            validate_options(args)?;
            if !batch {
                validate_action_data(args)?;
            }
            let (p, _) = self.page(args)?;
            if p != obs.page
                || obs.when.elapsed() >= Duration::from_secs(30)
                || args["frame_id"].as_str().is_some_and(|s| s != obs.frame)
                || !obs
                    .refs
                    .get(field(args, "observation_id")?)
                    .is_some_and(|r| r.0 == -1)
            {
                return Err("STALE_BROWSER_OBSERVATION".into());
            }
            if batch {
                Self::validate_batch_against(
                    &obs,
                    args["steps"].as_array().ok_or("Missing steps")?,
                    args,
                )?
            }
            Ok(())
        })();
        if let Err(e) = pre {
            let mut r = failure(&e, false);
            if batch {
                r["complete"] = json!(false);
                r["completed"] = json!(0);
                r["steps"] = json!([]);
                r["stopped_at"] = json!(0);
            }
            return Ok(r);
        }
        let items = if batch {
            args["steps"].as_array().unwrap().clone()
        } else {
            vec![args.clone()]
        };
        let mut rows = Vec::new();
        let mut completed = 0;
        let mut stop = None;
        let mut stop_reason = None;
        for (i, raw) in items.iter().enumerate() {
            self.observation = None;
            let mut step = raw.clone();
            if batch {
                for k in ["trace", "timeout_ms"] {
                    if step.get(k).is_none()
                        && let Some(v) = args.get(k)
                    {
                        step[k] = v.clone();
                    }
                }
                if i + 1 == items.len()
                    && step.get("expect").is_none()
                    && let Some(e) = args.get("expect")
                {
                    step["expect"] = e.clone()
                }
            }
            self.action_scope = Some(
                json!({"page_id":obs.page,"frame_id":obs.frame,"loader":obs.loader,"url":obs.url,"action":step["action"]}),
            );
            let mut row = if batch
                && matches!(
                    step["action"].as_str(),
                    Some("get" | "is" | "wait" | "snapshot")
                ) {
                match self.batch_read(&obs, &args["observation_id"], &step, active) {
                    Ok(row) => row,
                    Err(e) => {
                        self.observation = None;
                        failure(&e, false)
                    }
                }
            } else {
                self.action_step(&obs, &step, active)
            };
            let want = step["observe"] == true
                || (args["observe"] == true
                    && (i + 1 == items.len()
                        || row["ok"] != true
                        || row["dialog"]["blocked"] == true));
            if want
                && row.get("observation").is_none()
                && active()
                && self.lease_active()
                && row["code"] != "BROWSER_REVOKED"
                && row["dialog"]["blocked"] != true
            {
                let snapshot = json!({"page_id":obs.page,"frame_id":obs.frame,"delta":true});
                match self.observe_v2("browser_snapshot", &snapshot) {
                    Ok(o) => row["observation"] = o,
                    Err(e) => {
                        row["observation_error"] = json!({"code":err_code(&e).0,"next":"Take a fresh snapshot of the intended page or frame."})
                    }
                }
            }
            self.action_scope = None;
            if !batch {
                return Ok(row);
            }
            row["index"] = json!(i);
            let ok = row["ok"] == true;
            let blocked = row["dialog"]["blocked"] == true;
            if ok {
                completed += 1
            }
            if ok
                && !blocked
                && i + 1 < items.len()
                && let Some(o) = row.get_mut("observation").and_then(Value::as_object_mut)
            {
                for k in ["observation_id", "references"] {
                    o.remove(k);
                }
                for k in ["upsert", "nodes"] {
                    if let Some(ns) = o.get_mut(k).and_then(Value::as_array_mut) {
                        for n in ns {
                            if let Some(v) = n.as_object_mut() {
                                v.remove("reference");
                            }
                        }
                    }
                }
                o.insert("actionable".into(), Value::Bool(false));
            }
            rows.push(row);
            if !ok {
                stop = Some(i);
                break;
            }
            if blocked && i + 1 < items.len() {
                stop = Some(i + 1);
                stop_reason = Some("DIALOG_OPEN");
                break;
            }
        }
        let mut out = json!({"ok":stop.is_none(),"complete":stop.is_none(),"completed":completed,"steps":rows,"stopped_at":stop,"retry_automatically":false});
        if stop.is_some() {
            out["code"] = stop_reason.map(|s| json!(s)).unwrap_or_else(|| {
                out["steps"]
                    .as_array()
                    .and_then(|r| r.last())
                    .map(|r| r["code"].clone())
                    .unwrap_or(Value::Null)
            });
            out["next"] = json!(
                "Inspect completed steps and take a fresh snapshot. Do not replay the batch."
            );
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_steps_are_validated_before_input() {
        let obs = Observation {
            page: "p".into(),
            frame: "f".into(),
            url: "about:blank".into(),
            loader: "l".into(),
            when: Instant::now(),
            refs: HashMap::from([("r".into(), (1, "button".into(), "Next".into()))]),
        };
        let validate = |steps: Value| {
            Browser::validate_batch_against(&obs, steps.as_array().unwrap(), &json!({}))
        };
        let click = json!({"action":"click","reference":"r"});
        let wait =
            json!({"action":"wait","condition":{"kind":"text","value":"ready"},"timeout_ms":8000});
        assert!(validate(json!([{"action":"get","reference":"r"},click,wait,
            {"action":"is","reference":"r","state":"enabled","equals":false},{"action":"snapshot"}])).is_ok());
        assert!(validate(json!([click, click])).is_err());
        assert!(validate(json!([click, wait, wait, wait])).is_err());
        assert!(validate(json!([click,{"action":"wait"}])).is_err());
        assert!(validate(json!([click,{"action":"is","reference":"r","state":"other"}])).is_err());
        assert!(validate(json!([click,{"action":"get","reference":"unknown"}])).is_err());
    }
    #[test]
    fn covered_is_not_delivered() {
        let r = failure("TARGET_OBSCURED:DIV", false);
        assert_eq!(r["delivery"], "not_delivered");
        assert_eq!(r["blocker"]["tag"], "DIV");
    }
    #[test]
    fn ambiguous_transport_is_not_replayed() {
        let r = failure("CDP disconnected or timed out", true);
        assert_eq!(r["delivery"], "delivery_unknown");
        assert_eq!(r["retry_automatically"], false);
    }
    #[test]
    fn invalid_options_do_not_dispatch() {
        assert!(validate_options(&json!({"timeout_ms":1})).is_err());
        assert!(validate_options(&json!({"expect":{"kind":"new_tab","url":"no"}})).is_err());
    }
}
