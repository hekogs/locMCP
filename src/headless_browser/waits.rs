use super::{Browser, Result, ax_text};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MAX_LEAVES: usize = 12;
const MAX_DEPTH: usize = 4;

#[derive(Debug)]
enum Test {
    Compound(bool, Vec<Test>),
    Url(String),
    Text(String),
    Load(String),
    Element(Locator, State),
}
#[derive(Debug)]
enum Locator {
    Css(String),
    Role(String, Option<String>),
}

#[derive(Debug, Copy, Clone, PartialEq)]
enum State {
    Attached,
    Detached,
    Visible,
    Hidden,
    Enabled,
    Disabled,
    Checked,
    Unchecked,
}

impl State {
    fn parse(input: Option<&Value>) -> Result<Self> {
        match input
            .map(|s| s.as_str().unwrap_or(""))
            .unwrap_or("attached")
        {
            "attached" => Ok(Self::Attached),
            "detached" => Ok(Self::Detached),
            "visible" => Ok(Self::Visible),
            "hidden" => Ok(Self::Hidden),
            "enabled" => Ok(Self::Enabled),
            "disabled" => Ok(Self::Disabled),
            "checked" => Ok(Self::Checked),
            "unchecked" => Ok(Self::Unchecked),
            _ => Err("INVALID_WAIT: unknown element state".into()),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Attached => "attached",
            Self::Detached => "detached",
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Checked => "checked",
            Self::Unchecked => "unchecked",
        }
    }
    fn matches(self, seen: &Value) -> bool {
        let n = seen["count"].as_u64();
        if self == Self::Attached {
            return n.is_some_and(|n| n > 0);
        }
        if n == Some(0) {
            return matches!(self, Self::Detached | Self::Hidden);
        }
        if n != Some(1) {
            return false;
        }
        match self {
            Self::Visible | Self::Hidden => {
                seen["visible"].as_bool() == Some(self == Self::Visible)
            }
            Self::Enabled | Self::Disabled => {
                seen["enabled"].as_bool() == Some(self == Self::Enabled)
            }
            Self::Checked | Self::Unchecked => {
                seen["checked"].as_bool() == Some(self == Self::Checked)
            }
            _ => false,
        }
    }
}

fn string(v: &Value, key: &str, max: usize) -> Result<Option<String>> {
    let Some(v) = v.get(key) else { return Ok(None) };
    let s = v
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(|c| c == '\0'))
        .ok_or_else(|| format!("INVALID_WAIT: invalid {key}"))?;
    Ok(Some(s.to_owned()))
}

fn parse(v: &Value, depth: usize, n: &mut usize) -> Result<Test> {
    if depth > MAX_DEPTH || !v.is_object() {
        return Err("INVALID_WAIT: invalid or too deeply nested condition".into());
    }
    let has_locator = ["css", "selector", "role", "name", "locator"]
        .iter()
        .any(|k| v.get(k).is_some());
    if v.get("any").is_some() || v.get("all").is_some() {
        let all = v.get("all").is_some();
        if (all && v.get("any").is_some())
            || has_locator
            || ["state", "kind", "value"]
                .iter()
                .any(|k| v.get(k).is_some())
        {
            return Err("INVALID_WAIT: use either a group or one leaf".into());
        }
        let list = v[if all { "all" } else { "any" }]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= MAX_LEAVES)
            .ok_or("INVALID_WAIT: groups must contain 1 to 12 conditions")?;
        let mut children = Vec::with_capacity(list.len());
        for item in list {
            children.push(parse(item, depth + 1, n)?);
        }
        return Ok(Test::Compound(all, children));
    }
    *n += 1;
    if *n > MAX_LEAVES {
        return Err("INVALID_WAIT: maximum 12 leaves".into());
    }
    if let Some(kind) = string(v, "kind", 20)? {
        match kind.as_str() {
            "url" | "text" | "selector" | "load" => {
                if has_locator || (kind != "selector" && v.get("state").is_some()) {
                    return Err("INVALID_WAIT: conflicting leaf arguments".into());
                }
                let s = string(v, "value", if kind == "url" { 8192 } else { 512 })?
                    .ok_or("INVALID_WAIT: missing value")?;
                return Ok(match kind.as_str() {
                    "url" => Test::Url(s),
                    "text" => Test::Text(s),
                    "load" if matches!(s.as_str(), "interactive" | "complete") => Test::Load(s),
                    "load" => {
                        return Err("INVALID_WAIT: load expects interactive or complete".into());
                    }
                    _ => Test::Element(Locator::Css(s), State::parse(v.get("state"))?),
                });
            }
            "element" => {}
            _ => return Err("INVALID_WAIT: unknown kind".into()),
        }
    }
    if v.get("value").is_some() {
        return Err("INVALID_WAIT: value requires text, url, or selector kind".into());
    }
    if v.get("locator").is_some()
        && ["css", "selector", "role", "name"]
            .iter()
            .any(|k| v.get(k).is_some())
    {
        return Err("INVALID_WAIT: use only one locator object".into());
    }
    let l = v.get("locator").unwrap_or(v);
    if let Some(loc) = v.get("locator")
        && !loc.as_object().is_some_and(|obj| {
            obj.keys()
                .all(|k| matches!(k.as_str(), "role" | "name" | "css" | "selector"))
        })
    {
        return Err("INVALID_WAIT: unsupported field inside locator".into());
    }
    let a = string(l, "selector", 512)?;
    let b = string(l, "css", 512)?;
    let role = string(l, "role", 80)?;
    let name = string(l, "name", 512)?;
    let locator = match (a, b, role, name) {
        (Some(css), None, None, None) | (None, Some(css), None, None) => Locator::Css(css),
        (None, None, Some(role), name) => Locator::Role(role, name),
        _ => {
            return Err(
                "INVALID_WAIT: expected one CSS selector or a role with optional exact name".into(),
            );
        }
    };
    Ok(Test::Element(locator, State::parse(v.get("state"))?))
}

pub(super) fn validate_wait_condition(v: &Value) -> Result<()> {
    parse(v, 0, &mut 0).map(|_| ())
}

const PROBE: &str = r#"function(css) {
    let e;
    if(typeof css === "string") {
        const ns=document.querySelectorAll(css); if(ns.length!==1) return {count:ns.length};
        e=ns[0];
    } else {e=this;}
    if(!e || !e.isConnected)return {count:0};
    const b=e.getBoundingClientRect(), style=getComputedStyle(e);
    const visible=b.width>0 && b.height>0 && style.visibility!=="hidden" && style.visibility!=="collapse" &&
        (typeof e.checkVisibility!=="function" || e.checkVisibility({visibilityProperty:true}));
    const role=(e.getAttribute("role")||"").toLowerCase();
    const native=e.matches("button,input,select,textarea,option,optgroup,fieldset,a[href],summary");
    const supportsDisabled=native || ["button","link","menuitem","menuitemcheckbox","menuitemradio","checkbox","radio","switch","combobox","option","tab","textbox","searchbox","slider","spinbutton","treeitem"].includes(role) || e.hasAttribute("aria-disabled");
    const enabled=supportsDisabled ? !(e.matches(":disabled") || !!e.closest('[aria-disabled="true" i]')) : null;
    const input=e instanceof HTMLInputElement && ["checkbox","radio"].includes(e.type);
    const aria=e.getAttribute("aria-checked");
    const checked=input ? (e.indeterminate?null:e.checked) : (aria==="true"?true:aria==="false"?false:null);
    return {count:1,visible,enabled,checked};
}"#;

fn collect_css<'a>(test: &'a Test, out: &mut Vec<&'a str>) {
    match test {
        Test::Element(Locator::Css(s), _) => out.push(s),
        Test::Compound(_, children) => {
            for child in children {
                collect_css(child, out);
            }
        }
        _ => {}
    }
}

impl Browser {
    pub(super) fn preflight_wait_condition(
        &mut self,
        condition: &Value,
        f: &super::frames::FrameContext,
    ) -> Result<()> {
        let parsed = parse(condition, 0, &mut 0)?;
        let mut selectors = Vec::new();
        collect_css(&parsed, &mut selectors);
        selectors.sort_unstable();
        selectors.dedup();
        if selectors.is_empty() {
            return Ok(());
        }
        let r=self.cdp.call("Runtime.callFunctionOn",json!({
            "functionDeclaration":"function(ss){const d=document.createDocumentFragment();return ss.every(s=>{try{d.querySelector(s);return true}catch{return false}})}",
            "executionContextId":f.context,"arguments":[{"value":selectors}],
            "returnByValue":true,"silent":true
        }),Some(&f.session))?;
        if r.get("exceptionDetails").is_some() || r["result"]["value"] != true {
            return Err(
                "INVALID_WAIT: invalid CSS selector in expect; no action dispatched".into(),
            );
        }
        Ok(())
    }

    fn wait_probe_state(
        &mut self,
        session: &str,
        ctx: i64,
        locator: &Locator,
        nodes: &Value,
    ) -> Result<Value> {
        let (sel, backend) = match locator {
            Locator::Css(s) => (Some(s.as_str()), None),
            Locator::Role(role, name) => {
                let mut ids = Vec::new();
                for n in nodes["nodes"].as_array().into_iter().flatten() {
                    if n["ignored"] == true
                        || !ax_text(n, "role").eq_ignore_ascii_case(role)
                        || name
                            .as_ref()
                            .is_some_and(|name| n["name"]["value"].as_str() != Some(name.as_str()))
                    {
                        continue;
                    }
                    if let Some(id) = n["backendDOMNodeId"].as_i64() {
                        ids.push(id)
                    }
                }
                ids.sort_unstable();
                ids.dedup();
                if ids.len() != 1 {
                    return Ok(json!({"count":ids.len()}));
                }
                (None, Some(ids[0]))
            }
        };
        let mut params = json!({"functionDeclaration":PROBE,"arguments":[{"value":sel}],"returnByValue":true,"silent":true});
        let object = if let Some(id) = backend {
            let obj = self.cdp.call(
                "DOM.resolveNode",
                json!({"backendNodeId":id,"executionContextId":ctx}),
                Some(session),
            )?;
            let o = obj["object"]["objectId"]
                .as_str()
                .ok_or("WAIT_TARGET_CHANGED: refresh the observation")?
                .to_owned();
            params["objectId"] = json!(o);
            Some(o)
        } else {
            params["executionContextId"] = json!(ctx);
            None
        };
        let res = self
            .cdp
            .call("Runtime.callFunctionOn", params, Some(session));
        if let Some(obj) = object {
            let _ = self.cdp.call(
                "Runtime.releaseObject",
                json!({"objectId":obj}),
                Some(session),
            );
        }
        let res = res?;
        if res.get("exceptionDetails").is_some() {
            return Err(
                "INVALID_WAIT_PROBE: check the CSS selector or refresh the page snapshot".into(),
            );
        }
        let out = &res["result"]["value"];
        if out["count"].as_u64().is_none() {
            return Err("WAIT_UNAVAILABLE: refresh the page snapshot".into());
        }
        Ok(out.clone())
    }

    fn wait_sample(
        &mut self,
        test: &Test,
        context: &super::frames::FrameContext,
        tree: &mut Option<Value>,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        if !active() || !self.lease_active() {
            return Err("BROWSER_REVOKED".into());
        }
        let session = context.session.as_str();
        let frame = context.frame.as_str();
        let ctx = context.context;
        let url = context.url.as_str();
        if matches!(test, Test::Text(_) | Test::Element(Locator::Role(..), _)) && tree.is_none() {
            *tree = Some(self.cdp.call(
                "Accessibility.getFullAXTree",
                json!({"frameId":frame}),
                Some(session),
            )?);
        }
        match test {
            Test::Compound(all, children) => {
                let mut entries = Vec::new();
                for t in children {
                    entries.push(self.wait_sample(t, context, tree, active)?);
                }
                let matched = if *all {
                    entries.iter().all(|e| e["matched"] == true)
                } else {
                    entries.iter().any(|e| e["matched"] == true)
                };
                let mut out = json!({"matched":matched});
                out[if *all { "all" } else { "any" }] = json!(entries);
                Ok(out)
            }
            Test::Url(expected) => {
                let origin = url.parse::<axum::http::Uri>().ok().and_then(|u| {
                    let scheme = u.scheme_str()?;
                    let authority = u.authority()?.as_str();
                    if !matches!(scheme, "http" | "https") || authority.contains('@') {
                        return None;
                    }
                    Some(format!("{scheme}://{authority}"))
                });
                Ok(
                    json!({"kind":"url","matched":url==expected,"last_origin":origin,"blank":url=="about:blank"}),
                )
            }
            Test::Load(expected) => {
                let r = self.cdp.call("Runtime.callFunctionOn", json!({"functionDeclaration":"function(){return document.readyState}","executionContextId":ctx,"returnByValue":true,"silent":true}),Some(session))?;
                let state = r["result"]["value"]
                    .as_str()
                    .filter(|v| matches!(*v, "loading" | "interactive" | "complete"))
                    .ok_or("WAIT_UNAVAILABLE: page load state unavailable")?;
                Ok(
                    json!({"kind":"load","last_state":state,"matched":state==expected || (expected=="interactive" && state=="complete")}),
                )
            }
            Test::Text(expected) => {
                let n = tree.as_ref().unwrap()["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|n| n["ignored"] != true && ax_text(n, "name").contains(expected))
                    .count();
                let seen_nodes = tree.as_ref().unwrap()["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|node| node["ignored"] != true)
                    .count();
                Ok(json!({"kind":"text","matched":n>0,"count":n,"accessible_nodes":seen_nodes}))
            }
            Test::Element(loc, state) => {
                let mut seen = self.wait_probe_state(
                    session,
                    ctx,
                    loc,
                    tree.as_ref().unwrap_or(&Value::Null),
                )?;
                seen["matched"] = json!(state.matches(&seen));
                seen["state"] = json!(state.label());
                seen["locator_type"] = json!(if matches!(loc, Locator::Css(_)) {
                    "css"
                } else {
                    "role"
                });
                if seen["count"].as_u64().is_some_and(|n| n > 1)
                    && !matches!(state, State::Attached | State::Detached)
                {
                    seen["reason"] = json!("AMBIGUOUS_LOCATOR");
                }
                Ok(seen)
            }
        }
    }

    pub(super) fn wait_states(
        &mut self,
        args: &Value,
        active: &impl Fn() -> bool,
    ) -> Result<Value> {
        let cond = args.get("condition").unwrap_or(args);
        if args.get("condition").is_some()
            && [
                "kind", "value", "role", "name", "selector", "css", "state", "locator", "all",
                "any",
            ]
            .iter()
            .any(|k| args.get(k).is_some())
        {
            return Err("INVALID_WAIT: do not mix condition and legacy arguments".into());
        }
        let parsed = parse(cond, 0, &mut 0)?;
        let timeout = args["timeout_ms"].as_u64().unwrap_or(3000).clamp(100, 8000);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(timeout);
        let kind = cond["kind"].as_str().unwrap_or(match parsed {
            Test::Compound(..) => "group",
            _ => "element",
        });
        let mut samples = 0u32;
        loop {
            if !active() || !self.lease_active() {
                return Err("BROWSER_REVOKED".into());
            }
            let (_, root_session) = self.page(args)?;
            let modal = self.cdp.events(&root_session).into_iter().rev().find(|e| {
                e["method"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("Page.javascriptDialog"))
            });
            if modal.as_ref().is_some_and(|e| e["data"]["open"] == true) {
                return Err(
                    "DIALOG_OPEN: inspect browser_dialog status; do not confirm automatically"
                        .into(),
                );
            }
            let f = self.resolve_frame_context(args)?;
            let sample = self.wait_sample(&parsed, &f, &mut None, active)?;
            self.check_frame_context(&f)?;
            if !active() || !self.lease_active() {
                return Err("BROWSER_REVOKED".into());
            }
            samples += 1;
            let matched = sample["matched"] == true;
            if matched || Instant::now() >= deadline {
                return Ok(
                    json!({"matched":matched,"kind":kind,"timed_out":!matched,"code":if matched{"WAIT_MATCHED"}else{"WAIT_TIMEOUT"},"last":sample,"samples":samples,"elapsed_ms":start.elapsed().as_millis() as u64,"next":if matched{Value::Null}else{json!("Inspect last, then refresh the snapshot or refine the condition. Do not replay an action.")}}),
                );
            }
            std::thread::sleep(
                Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compound_validated_and_bounded() {
        assert!(validate_wait_condition(&json!({"all":[{"selector":"button","state":"enabled"},{"any":[{"kind":"url","value":"about:blank"},{"role":"status","name":"Done","state":"visible"}]}]})).is_ok());
        assert!(validate_wait_condition(&json!({"all":[]})).is_err());
        assert!(validate_wait_condition(&json!({"any":[{"selector":"a"}],"role":"link"})).is_err());
        assert!(validate_wait_condition(&json!({"selector":"a","role":"link"})).is_err());
        assert!(validate_wait_condition(&json!({"any":vec![json!({"selector":"a"});13]})).is_err());
        assert!(
            validate_wait_condition(&json!({"kind":"text","value":"ok","state":"enabled"}))
                .is_err()
        );
    }
    #[test]
    fn absence_ambiguity_and_unsupported_are_not_false_states() {
        assert!(validate_wait_condition(&json!({"kind":"load","value":"complete"})).is_ok());
        assert!(validate_wait_condition(&json!({"kind":"load","value":"forever"})).is_err());
        let absent = json!({"count":0});
        assert!(State::Hidden.matches(&absent) && State::Detached.matches(&absent));
        assert!(!State::Unchecked.matches(&absent) && !State::Disabled.matches(&absent));
        let unknown = json!({"count":1,"checked":null,"visible":false});
        assert!(!State::Unchecked.matches(&unknown) && State::Hidden.matches(&unknown));
        assert!(State::Attached.matches(&json!({"count":2})));
        assert!(!State::Visible.matches(&json!({"count":2,"visible":true})));
    }
}
