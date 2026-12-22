use super::*;
use serde_json::Value as V;
use std::collections::{HashMap as Map, HashSet as Set};

#[derive(Default)]
pub(super) struct Baseline {
    key: String,
    revision: String,
    rows: Vec<(String, V)>,
    read_refs: Map<String, (i64, String, String)>,
}

fn nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn actionable(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "checkbox"
            | "radio"
            | "combobox"
            | "option"
            | "tab"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "switch"
            | "slider"
            | "spinbutton"
            | "treeitem"
    )
}
fn bounded<'a>(v: &'a V, key: &str, max: usize) -> Result<Option<&'a str>> {
    if v[key].is_null() {
        return Ok(None);
    }
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max)
        .map(Some)
        .ok_or_else(|| format!("Invalid {key}"))
}
fn prop(n: &V, key: &str) -> V {
    n["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == key)
        .map_or(V::Null, |p| match p["value"]["value"].as_str() {
            Some("true") => V::Bool(true),
            Some("false") => V::Bool(false),
            _ => p["value"]["value"].clone(),
        })
}
fn compares(s: &str, q: Option<&str>, exact: bool) -> bool {
    q.is_none_or(|q| {
        if exact {
            s.eq_ignore_ascii_case(q) || s.to_lowercase() == q.to_lowercase()
        } else {
            s.to_lowercase().contains(&q.to_lowercase())
        }
    })
}
pub(super) const PRIVATE: &str = r#"input[type=password i],input[type=hidden i],[autocomplete*="password" i],[autocomplete*="one-time-code" i],[autocomplete*="cc-" i],[data-private],[data-sensitive]"#;
const ARTICLE: &str = r#"function(privateCss,max,scope){
    let roots=scope?document.querySelectorAll(scope):null;if(roots&&roots.length!==1)return {error:'SCOPE_NOT_UNIQUE'};
    const root=roots?roots[0]:(document.querySelector('article')||document.querySelector('main,[role="main"]')||document.body);
    if(!root)return {text:'',truncated:false};const skip=privateCss+',nav,header,footer,aside,form,dialog,button,select,textarea,input,[contenteditable]:not([contenteditable="false"]),[aria-hidden="true"],[hidden],script,style,noscript,[role="navigation"],[role="textbox"],[role="button"],[role="menu"]';
    if(root.closest(skip))return {text:'',truncated:false};
    let parts=[],len=0,scanned=0,truncated=false;
    const walker=document.createTreeWalker(root,NodeFilter.SHOW_ELEMENT|NodeFilter.SHOW_TEXT,{acceptNode(n){if(++scanned>32000)return NodeFilter.FILTER_REJECT;if(n.nodeType===1){if(n.matches(skip))return NodeFilter.FILTER_REJECT;const s=getComputedStyle(n);if(s.display==='none'||s.visibility!=='visible')return NodeFilter.FILTER_REJECT;return NodeFilter.FILTER_SKIP;}return NodeFilter.FILTER_ACCEPT;}});
    for(let n=walker.nextNode();n;n=walker.nextNode()){let s=n.data.slice(0,max+1).replace(/\s+/g,' ').trim();if(s){parts.push(s.slice(0,max-len));len+=s.length+1;if(len>=max){truncated=true;break;}}}return {text:parts.join(' ').slice(0,max),truncated:truncated||scanned>32000};
}"#;
const FILTER: &str = r#"function(loc,privateCss){
    const low=s=>String(s||'').toLowerCase(),match=(s,q)=>loc.exact===false?low(s).includes(low(q)):low(s)===low(q);
    const q=loc.css||'*', es=document.querySelectorAll(q); if(es.length>32000)throw Error('QUERY_TOO_BROAD');
    const out=[];for(const e of es){if(e.closest(privateCss))continue;
        if(loc.testid!==undefined&&e.getAttribute('data-testid')!==loc.testid)continue;
        if(loc.label!==undefined){const labels=Array.from(e.labels||[]).map(l=>l.innerText);labels.push(e.getAttribute('aria-label')||'');
            for(const id of (e.getAttribute('aria-labelledby')||'').split(/\s+/).slice(0,32)){const l=document.getElementById(id);if(l&&!l.closest(privateCss))labels.push(l.innerText);}
            if(!labels.some(x=>match(x,loc.label)))continue;}
        if(loc.text!==undefined){if(e.childElementCount&&!e.matches('button,a,label,option,p,h1,h2,h3,h4,h5,h6,li,td,[role]'))continue;
            if(e.matches('input,textarea,[contenteditable],[role=textbox]')||e.querySelector(privateCss+',input,textarea,[contenteditable],[role=textbox]'))continue;
            if(!match((e.innerText||'').slice(0,4096).trim(),loc.text))continue;}
        out.push(e);if(out.length>256)throw Error('QUERY_TOO_BROAD');
    }return out;
}"#;
const INSPECT: &str = r#"function(privateCss){if(!this.isConnected||this.closest(privateCss))return {protected:true};
    const r=this.getBoundingClientRect(), s=getComputedStyle(this), edit='input,textarea,select,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[role="searchbox"],[role="combobox"]';
    const safeText=!(this.closest(edit)||this.querySelector(privateCss+','+edit));
    return {disabled:this.matches(':disabled')||!!this.closest('[aria-disabled="true"]'),role:this.getAttribute('role')||(this.localName==='button'?'button':this.localName==='a'&&this.hasAttribute('href')?'link':this.localName==='input'&&this.type==='checkbox'?'checkbox':this.localName==='input'&&this.type==='radio'?'radio':this.localName==='input'||this.localName==='textarea'?'textbox':this.localName==='select'?'combobox':'generic'),name:(this.getAttribute('aria-label')||Array.from(this.labels||[]).filter(l=>!l.closest(privateCss)).map(l=>l.innerText).join(' ')||(safeText?(this.innerText||''):'')).slice(0,512),checked:this.matches('input[type=checkbox],input[type=radio]')?this.checked:(this.getAttribute('aria-checked')==null?null:this.getAttribute('aria-checked')==='true'),visible:r.width>0&&r.height>0&&s.visibility==='visible'&&s.display!=='none',bounds:{x:r.x,y:r.y,width:r.width,height:r.height},text:safeText?(this.innerText||'').slice(0,1024):null};
}"#;

impl Browser {
    fn obs_script(
        &mut self,
        s: &str,
        ctx: i64,
        fun: &str,
        args: &[V],
        group: &str,
        by_value: bool,
    ) -> Result<V> {
        let r=self.cdp.call("Runtime.callFunctionOn",json!({"functionDeclaration":fun,"executionContextId":ctx,"arguments":args.iter().map(|v|json!({"value":v})).collect::<Vec<_>>(),"returnByValue":by_value,"objectGroup":group,"silent":true}),Some(s))?;
        if !r["exceptionDetails"].is_null() {
            return Err(
                "INVALID_OR_TOO_BROAD_QUERY: narrow the scope or check the selector".into(),
            );
        }
        Ok(r["result"].clone())
    }
    fn obs_css(&mut self, s: &str, root: i64, css: &str) -> Result<Set<i64>> {
        let v = self.cdp.call(
            "DOM.querySelectorAll",
            json!({"nodeId":root,"selector":css}),
            Some(s),
        )?;
        let ids = v["nodeIds"].as_array().ok_or("Invalid selector result")?;
        if ids.len() > 32000 {
            return Err("QUERY_TOO_BROAD: narrow the scope".into());
        }
        Ok(ids.iter().filter_map(V::as_i64).collect())
    }
    fn obs_group(&mut self, s: &str, g: &str) {
        let _ = self.cdp.call(
            "Runtime.releaseObjectGroup",
            json!({"objectGroup":g}),
            Some(s),
        );
    }

    pub(super) fn observe_v2(&mut self, tool: &str, args: &V) -> Result<V> {
        self.observe_from(tool, args, None)
    }

    pub(super) fn observe_from(
        &mut self,
        tool: &str,
        args: &V,
        batch: Option<&Observation>,
    ) -> Result<V> {
        let f = self.resolve_frame_context(args)?;
        let s = &f.session;
        let ctx = f.context;
        let scope = bounded(args, "scope", 512)?;
        if tool == "browser_read_text" {
            let mx = args["max_chars"].as_u64().unwrap_or(8192).clamp(1, 32768);
            let r = self.obs_script(
                s,
                ctx,
                ARTICLE,
                &[json!(PRIVATE), json!(mx), json!(scope)],
                "article",
                true,
            )?["value"]
                .clone();
            if !r["error"].is_null() {
                return Err("SCOPE_NOT_UNIQUE".into());
            }
            self.check_frame_context(&f)?;
            return Ok(
                json!({"page_id":f.page,"frame_id":f.frame,"text":r["text"],"truncated":r["truncated"]}),
            );
        }
        let single = matches!(tool, "browser_get" | "browser_is");
        let find = tool == "browser_find";
        let reference = bounded(args, "reference", 128)?;
        let mut wanted = None;
        if let Some(reference) = reference {
            if !single {
                return Err("reference is only supported by browser_get/is".into());
            }
            let obs = batch
                .or(self.observation.as_ref())
                .ok_or("STALE_REFERENCE: take a fresh snapshot")?;
            let obsid = field(args, "observation_id")?;
            if !obs.refs.get(obsid).is_some_and(|r| r.0 == -1)
                || obs.when.elapsed() > Duration::from_secs(30)
                || obs.page != f.page
                || obs.url != f.url
                || obs.frame != f.frame
                || obs.loader != f.loader
            {
                return Err("STALE_REFERENCE: take a fresh snapshot".into());
            }
            wanted = Some(
                obs.refs
                    .get(reference)
                    .or_else(|| {
                        self.view_baseline
                            .as_ref()
                            .filter(|b| b.revision == obsid)
                            .and_then(|b| b.read_refs.get(reference))
                    })
                    .filter(|r| r.0 > 0)
                    .cloned()
                    .ok_or("STALE_REFERENCE: take a fresh snapshot")?,
            );
        }
        if !single {
            self.observation = None;
        }
        let loc = &args["locator"];
        if !loc.is_null() && !loc.is_object() {
            return Err("Invalid locator".into());
        }
        let role = bounded(loc, "role", 128)?;
        let name = bounded(loc, "name", 512)?;
        let exact = loc["exact"].as_bool().unwrap_or(true);
        let css = bounded(loc, "css", 512)?.or(bounded(args, "selector", 512)?);
        let text = bounded(loc, "text", 512)?;
        let label = bounded(loc, "label", 512)?;
        let testid = bounded(loc, "testid", 256)?;
        let query = if args["query"] == "" {
            None
        } else {
            bounded(args, "query", 256)?
        };
        if (find || single)
            && wanted.is_none()
            && role.is_none()
            && name.is_none()
            && css.is_none()
            && text.is_none()
            && label.is_none()
            && testid.is_none()
        {
            return Err("Provide a locator".into());
        }
        let limit = args["limit"]
            .as_u64()
            .unwrap_or(if single || find { 32 } else { 200 })
            .clamp(1, 500) as usize;
        let maxdepth = args["depth"].as_u64().unwrap_or(128).min(128) as usize;
        let interactive = args["interactive_only"] == true;
        let group = format!("lm-observe-{}", nonce());
        let result = (|| -> Result<_> {
            self.cdp
                .call("DOM.getDocument", json!({"depth":0}), Some(s))?;
            let doc = self.obs_script(s, ctx, "function(){return document}", &[], &group, false)?;
            let root = self.cdp.call(
                "DOM.requestNode",
                json!({"objectId":field(&doc,"objectId")?}),
                Some(s),
            )?["nodeId"]
                .as_i64()
                .filter(|i| *i > 0)
                .ok_or("Frame document is unavailable")?;
            let private = self.obs_css(s, root, &format!(":is({PRIVATE}),:is({PRIVATE}) *"))?;
            let scoped = if let Some(q) = scope {
                let ids = self.obs_css(s, root, q)?;
                if ids.len() != 1 {
                    return Err("SCOPE_NOT_UNIQUE: narrow the region".into());
                }
                let id = *ids.iter().next().unwrap();
                let mut set = self.obs_css(s, id, "*")?;
                set.insert(id);
                Some(set)
            } else {
                None
            };
            let selected = if text.is_some() || label.is_some() || testid.is_some() {
                let arr = self.obs_script(
                    s,
                    ctx,
                    FILTER,
                    &[loc.clone(), json!(PRIVATE)],
                    &group,
                    false,
                )?;
                let props = self.cdp.call(
                    "Runtime.getProperties",
                    json!({"objectId":field(&arr,"objectId")?,"ownProperties":true}),
                    Some(s),
                )?;
                let mut ids = Set::new();
                for p in props["result"].as_array().into_iter().flatten() {
                    if p["name"]
                        .as_str()
                        .and_then(|n| n.parse::<usize>().ok())
                        .is_some()
                    {
                        let nid = self.cdp.call(
                            "DOM.requestNode",
                            json!({"objectId":field(&p["value"],"objectId")?}),
                            Some(s),
                        )?;
                        if let Some(id) = nid["nodeId"].as_i64() {
                            ids.insert(id);
                        }
                    }
                }
                Some(ids)
            } else if let Some(q) = css {
                Some(self.obs_css(s, root, q)?)
            } else {
                None
            };
            let ax = self.cdp.call(
                "Accessibility.getFullAXTree",
                json!({"frameId":f.frame}),
                Some(s),
            )?;
            let tree = ax["nodes"].as_array().ok_or("No accessibility tree")?;
            if tree.len() > 32000 {
                return Err("TREE_TOO_LARGE".into());
            }
            let mut ids: Vec<_> = tree
                .iter()
                .filter_map(|n| n["backendDOMNodeId"].as_i64())
                .collect();
            if let Some(w) = wanted.as_ref()
                && !ids.contains(&w.0)
            {
                ids.push(w.0);
            }
            let front = if ids.is_empty() {
                json!({"nodeIds":[]})
            } else {
                self.cdp.call(
                    "DOM.pushNodesByBackendIdsToFrontend",
                    json!({"backendNodeIds":ids}),
                    Some(s),
                )?
            };
            let map: Map<i64, i64> = ids
                .into_iter()
                .zip(
                    front["nodeIds"]
                        .as_array()
                        .ok_or("Incomplete DOM map")?
                        .iter()
                        .map(|v| v.as_i64().unwrap_or(0)),
                )
                .collect();
            let by_ax: Map<&str, &V> = tree
                .iter()
                .filter_map(|n| Some((n["nodeId"].as_str()?, n)))
                .collect();
            let mut represented = Set::new();
            let mut readonly_ids = Set::new();
            let mut rows: Vec<(String, V)> = Vec::new();
            let mut refs = Map::new();
            let mut total = 0usize;
            let mut matched = None;
            for n in tree {
                if n["ignored"] == true {
                    continue;
                }
                let nodeid = n["backendDOMNodeId"].as_i64().unwrap_or(0);
                let fid = map.get(&nodeid).copied().unwrap_or(0);
                if (scoped.is_some() || selected.is_some()) && fid <= 0 {
                    continue;
                }
                if scoped.as_ref().is_some_and(|v| !v.contains(&fid))
                    || selected.as_ref().is_some_and(|v| !v.contains(&fid))
                {
                    continue;
                }
                represented.insert(fid);
                let mut scoped_depth = 0usize;
                let mut curr = Some(n);
                let mut depth = 0usize;
                let mut omit = false;
                while let Some(a) = curr {
                    let aid = a["backendDOMNodeId"].as_i64().and_then(|id| map.get(&id));
                    if depth > 0
                        && aid.is_some_and(|id| {
                            scoped.as_ref().is_some_and(|scope| scope.contains(id))
                        })
                    {
                        scoped_depth += 1;
                    }
                    let r = a["role"]["value"].as_str().unwrap_or("");
                    if aid.is_some_and(|id| private.contains(id))
                        || prop(a, "protected") == true
                        || (depth > 0
                            && matches!(r, "textbox" | "searchbox" | "combobox" | "spinbutton"))
                    {
                        omit = true;
                        break;
                    }
                    curr = a["parentId"].as_str().and_then(|id| by_ax.get(id).copied());
                    if curr.is_some() {
                        depth += 1;
                        if depth > 128 {
                            omit = true;
                            break;
                        }
                    }
                }
                let depth = if scoped.is_some() {
                    scoped_depth
                } else {
                    depth
                };
                if omit || depth > maxdepth {
                    continue;
                }
                let r = ax_text(n, "role");
                let lab = ax_text(n, "name");
                if wanted
                    .as_ref()
                    .is_some_and(|w| w.0 != nodeid || w.1 != r || w.2 != lab)
                {
                    continue;
                }
                if role.is_some_and(|q| !q.eq_ignore_ascii_case(&r))
                    || !compares(&lab, name, exact)
                    || !compares(&lab, query, false)
                {
                    continue;
                }
                if interactive && !actionable(&r) {
                    continue;
                }
                if matches!(r.as_str(), "InlineTextBox") {
                    continue;
                }
                if lab.is_empty() && !actionable(&r) && role.is_none() && selected.is_none() {
                    continue;
                }
                total += 1;
                if rows.len() >= limit {
                    continue;
                }
                let id = format!(
                    "n{}",
                    if nodeid > 0 {
                        nodeid.to_string()
                    } else {
                        format!("ax{}", n["nodeId"].as_str().unwrap_or(""))
                    }
                );
                let mut row = json!({"id":id,"role":r,"name":lab,"depth":depth});
                for p in [
                    "checked", "selected", "expanded", "disabled", "readonly", "focused",
                    "pressed", "required", "invalid", "busy",
                ] {
                    let v = prop(n, p);
                    if !v.is_null() {
                        row[p] = v;
                    }
                }
                if nodeid > 0 {
                    matched = Some(nodeid);
                }
                rows.push((id.clone(), row));
                if nodeid > 0 {
                    refs.insert(id, (nodeid, r, lab));
                }
            }
            let dom_reference = if let Some(w) = wanted.as_ref() {
                map.get(&w.0)
                    .copied()
                    .filter(|id| *id > 0)
                    .map(|v| Set::from([v]))
            } else {
                None
            };
            if (single || find)
                && let Some(sel) = selected.as_ref().or(dom_reference.as_ref())
            {
                let missing: Vec<_> = sel
                    .iter()
                    .filter(|id| {
                        !represented.contains(*id)
                            && !private.contains(*id)
                            && scoped.as_ref().is_none_or(|x| x.contains(*id))
                    })
                    .copied()
                    .collect();
                if missing.len() > 128 {
                    return Err("QUERY_TOO_BROAD: narrow the DOM locator".into());
                }
                for frontend in missing {
                    let desc =
                        self.cdp
                            .call("DOM.describeNode", json!({"nodeId":frontend}), Some(s))?;
                    let Some(backend) = desc["node"]["backendNodeId"].as_i64() else {
                        continue;
                    };
                    let obj=self.cdp.call("DOM.resolveNode",json!({"backendNodeId":backend,"executionContextId":ctx,"objectGroup":group}),Some(s))?;
                    let v=self.cdp.call("Runtime.callFunctionOn",json!({"objectId":field(&obj["object"],"objectId")?,"functionDeclaration":INSPECT,"arguments":[{"value":PRIVATE}],"returnByValue":true,"silent":true}),Some(s))?;
                    let d = &v["result"]["value"];
                    if !v["exceptionDetails"].is_null() || d["protected"] == true || !d.is_object()
                    {
                        continue;
                    }
                    let r = d["role"].as_str().unwrap_or("generic");
                    let lab = d["name"].as_str().unwrap_or("");
                    if wanted
                        .as_ref()
                        .is_some_and(|w| w.0 != backend || w.1 != r || w.2 != lab)
                    {
                        continue;
                    }
                    if !compares(r, role, true)
                        || !compares(lab, name, exact)
                        || !compares(lab, query, false)
                        || interactive && !actionable(r)
                    {
                        continue;
                    }
                    total += 1;
                    if rows.len() >= limit {
                        continue;
                    }
                    let id = format!("n{backend}");
                    let mut row = json!({"id":id,"role":r,"name":lab,"visible":d["visible"],"disabled":d["disabled"],"accessibility_exposed":false});
                    if !d["checked"].is_null() {
                        row["checked"] = d["checked"].clone();
                    }
                    matched = Some(backend);
                    readonly_ids.insert(id.clone());
                    refs.insert(id.clone(), (backend, r.to_owned(), lab.to_owned()));
                    rows.push((id, row));
                }
            }
            Ok((rows, refs, total, matched, readonly_ids))
        })();
        self.obs_group(s, &group);
        let (rows, refs, total, matched, readonly_ids) = result?;
        self.check_frame_context(&f)?;
        if single {
            if total != 1 || matched.is_none() {
                let code = if wanted.is_some() {
                    "STALE_REFERENCE"
                } else if total == 0 {
                    "NOT_FOUND"
                } else {
                    "AMBIGUOUS"
                };
                return Ok(
                    json!({"ok":false,"code":code,"count":total,"candidates":rows.iter().map(|r|&r.1).collect::<Vec<_>>(),"next":"Refine the locator or take a fresh snapshot"}),
                );
            }
            let node = matched.unwrap();
            let mut row = rows[0].1.clone();
            let res = (|| -> Result<V> {
                let obj = self.cdp.call(
                    "DOM.resolveNode",
                    json!({"backendNodeId":node,"executionContextId":ctx,"objectGroup":group}),
                    Some(s),
                )?;
                let v=self.cdp.call("Runtime.callFunctionOn",json!({"objectId":field(&obj["object"],"objectId")?,"functionDeclaration":INSPECT,"arguments":[{"value":PRIVATE}],"returnByValue":true,"silent":true}),Some(s))?;
                if !v["exceptionDetails"].is_null() || v["result"]["value"]["protected"] == true {
                    return Err("STALE_OR_PROTECTED_ELEMENT".into());
                }
                Ok(v["result"]["value"].clone())
            })();
            self.obs_group(s, &group);
            let details = res?;
            self.check_frame_context(&f)?;
            for k in ["visible", "bounds", "text", "disabled"] {
                row[k] = details[k].clone();
            }
            row["enabled"] = json!(row["disabled"] != true);
            let prop = if tool == "browser_is" {
                field(args, "state")?
            } else {
                args["property"].as_str().unwrap_or("all")
            };
            let valid = if tool == "browser_is" {
                matches!(
                    prop,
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
            } else {
                matches!(prop, "all" | "text" | "name" | "role" | "bounds" | "states")
            };
            if !valid {
                return Err("Unsupported property or state".into());
            }
            let val = match prop {
                "all" => row.clone(),
                "states" => {
                    let mut v = json!({});
                    for k in [
                        "visible", "enabled", "disabled", "checked", "selected", "expanded",
                        "focused", "pressed", "readonly", "required", "busy",
                    ] {
                        v[k] = row[k].clone();
                    }
                    v
                }
                "disabled" => json!(row["disabled"] == true),
                k => row[k].clone(),
            };
            return Ok(
                json!({"ok":true,"page_id":f.page,"frame_id":f.frame,"property":prop,"value":val,"supported":!val.is_null()}),
            );
        }
        let rev = nonce();
        let key = json!([
            f.page,
            f.url,
            f.frame,
            f.loader,
            tool,
            loc,
            scope,
            query,
            css,
            limit,
            maxdepth,
            interactive,
            self.handoff_generation
        ])
        .to_string();
        let base = self.view_baseline.as_ref().filter(|b| {
            b.key == key
                && (args["base_revision"] == b.revision.as_str()
                    || (args["base_revision"].is_null() && args["delta"] == true))
        });
        let mut out = json!({"mode":"full","revision":rev,"url":f.url,"page_id":f.page,"frame_id":f.frame,"observation_id":rev,"count":total,"complete":total<=limit});
        let mut read_refs = Map::new();
        let mut fresh = Map::new();
        let mut bindings = json!({});
        let mut full = Vec::new();
        for (id, row) in &rows {
            let mut row = row.clone();
            if let Some(binding) = refs.get(id)
                && ((!find && actionable(&binding.1)) || (find && total == 1))
            {
                let token = nonce();
                if actionable(&binding.1) && !readonly_ids.contains(id) {
                    fresh.insert(token.clone(), binding.clone());
                } else {
                    read_refs.insert(token.clone(), binding.clone());
                }
                row["reference"] = json!(token);
                bindings[id] = json!(token);
            }
            full.push(row);
        }
        if find {
            out["status"] = json!(if total == 1 {
                "unique"
            } else if total > 1 {
                "ambiguous"
            } else {
                "not_found"
            });
        }
        if let Some(b) = base {
            let prev: Map<&String, &V> = b.rows.iter().map(|(k, v)| (k, v)).collect();
            let now: Set<_> = rows.iter().map(|r| &r.0).collect();
            let removed: Vec<_> = b
                .rows
                .iter()
                .filter(|r| !now.contains(&r.0))
                .map(|r| &r.0)
                .collect();
            let upsert: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| prev.get(&r.0).copied() != Some(&r.1))
                .map(|(i, _)| &full[i])
                .collect();
            let reorder = b.rows.iter().map(|r| &r.0).ne(rows.iter().map(|r| &r.0));
            out["mode"] = json!(if removed.is_empty() && upsert.is_empty() && !reorder {
                "unchanged"
            } else {
                "delta"
            });
            out["base_revision"] = json!(b.revision);
            out["removed"] = json!(removed);
            out["upsert"] = json!(upsert);
            if reorder {
                out["order"] = json!(rows.iter().map(|r| &r.0).collect::<Vec<_>>());
            }
            out["references"] = bindings;
        } else {
            out["nodes"] = json!(full);
        }
        fresh.insert(rev.clone(), (-1, String::new(), String::new()));
        self.observation = Some(Observation {
            page: f.page,
            url: f.url,
            frame: f.frame,
            loader: f.loader,
            when: Instant::now(),
            refs: fresh,
        });
        self.view_baseline = Some(Baseline {
            revision: rev,
            key,
            rows,
            read_refs,
        });
        Ok(out)
    }
}

#[cfg(test)]
mod observe_tests {
    use super::*;
    #[test]
    fn locator_names_and_state_are_exact_by_default() {
        assert!(compares("Сохранить", Some("сохранить"), true));
        assert!(!compares("Сохранить как", Some("Сохранить"), true));
        assert!(compares("Сохранить как", Some("Сохранить"), false));
        let n = json!({"properties":[{"name":"checked","value":{"value":"false"}}]});
        assert_eq!(prop(&n, "checked"), false);
        assert!(prop(&n, "expanded").is_null());
    }
    #[test]
    fn selector_bounds_block_empty_or_invalid_queries() {
        assert!(bounded(&json!({"css":""}), "css", 512).is_err());
        assert!(bounded(&json!({"css":true}), "css", 512).is_err());
        assert!(bounded(&json!({"css":"#safe"}), "css", 512).is_ok());
        assert!(!actionable("StaticText"));
    }
}
