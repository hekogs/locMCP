use super::{Browser, Result, field, web_url};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const LIMIT: usize = 96;
const DEPTH: usize = 24;
const STALE: &str = "STALE_FRAME_DOCUMENT: refresh the frame list and take a new snapshot";
const UNKNOWN: &str = "UNKNOWN_FRAME: list frames on the selected page";

#[derive(Clone, Debug)]
struct Row {
    frame: String,
    loader: String,
    url: String,
    name: String,
    parent: Option<String>,
    session: String,
    boundary: bool,
}
#[derive(Clone, Debug)]
pub(super) struct FrameContext {
    pub(super) page: String,
    pub(super) session: String,
    pub(super) root_session: String,
    pub(super) frame: String,
    pub(super) loader: String,
    pub(super) url: String,
    pub(super) context: i64,
    chain: Vec<Row>,
}

fn allowed(url: &str, child: bool) -> bool {
    web_url(url) || (child && url == "about:srcdoc")
}
fn origin(url: &str) -> String {
    if url == "about:blank" || url == "about:srcdoc" {
        return url.into();
    }
    if !web_url(url) {
        return "(restricted)".into();
    }
    url.parse::<axum::http::Uri>()
        .ok()
        .and_then(|u| Some(format!("{}://{}", u.scheme_str()?, u.authority()?)))
        .unwrap_or_default()
}
fn encode_frame(f: &Value, parent: Option<String>, session: &str, boundary: bool) -> Result<Row> {
    Ok(Row {
        frame: field(f, "id")?.to_owned(),
        loader: field(f, "loaderId")?.to_owned(),
        url: field(f, "url")?.to_owned(),
        name: f["name"]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .take(100)
            .collect(),
        parent,
        session: session.into(),
        boundary,
    })
}
fn add_tree(
    tree: &Value,
    parent: Option<String>,
    session: &str,
    boundary: bool,
    remote: &HashSet<String>,
    rows: &mut HashMap<String, Row>,
    depth: usize,
) -> Result<()> {
    if depth > DEPTH || rows.len() >= LIMIT {
        return Err("FRAME_LIMIT: frame inventory exceeds the supported limit".into());
    }
    let r = encode_frame(&tree["frame"], parent, session, boundary)?;
    let id = r.frame.clone();
    if rows.insert(id.clone(), r).is_some() {
        return Err(STALE.into());
    }
    for child in tree["childFrames"].as_array().into_iter().flatten() {
        if !remote.contains(field(&child["frame"], "id")?) {
            add_tree(
                child,
                Some(id.clone()),
                session,
                false,
                remote,
                rows,
                depth + 1,
            )?;
        }
    }
    Ok(())
}
fn ancestry(rows: &HashMap<String, Row>, id: &str) -> Result<Vec<Row>> {
    let mut chain = Vec::new();
    let mut ptr = Some(id);
    while let Some(key) = ptr {
        let row = rows.get(key).ok_or(UNKNOWN)?;
        if chain.len() >= DEPTH || chain.iter().any(|r: &Row| r.frame == row.frame) {
            return Err("FRAME_LIMIT: invalid or excessively nested frame path".into());
        }
        chain.push(row.clone());
        ptr = row.parent.as_deref();
    }
    chain.reverse();
    Ok(chain)
}
fn locate<'a>(tree: &'a Value, id: &str, depth: usize) -> Option<&'a Value> {
    if depth > DEPTH {
        return None;
    }
    if tree["frame"]["id"].as_str() == Some(id) {
        return Some(&tree["frame"]);
    }
    tree["childFrames"]
        .as_array()?
        .iter()
        .find_map(|t| locate(t, id, depth + 1))
}
fn frame_identity(node: &Row, f: &Value) -> bool {
    f["id"] == node.frame
        && !node.loader.is_empty()
        && f["loaderId"] == node.loader
        && f["url"] == node.url
}

impl Browser {
    fn frame_inventory(
        &mut self,
        page: &str,
        root_session: &str,
    ) -> Result<(HashMap<String, Row>, bool)> {
        let targets = self.cdp.call("Target.getTargets", json!({}), None)?;
        let targets = targets["targetInfos"].as_array().ok_or(STALE)?;
        let remote: Vec<&Value> = targets.iter().filter(|t| t["type"] == "iframe").collect();
        if remote.len() > LIMIT {
            return Err("FRAME_LIMIT: too many iframe targets".into());
        }
        let ids: HashSet<_> = remote
            .iter()
            .filter_map(|t| t["targetId"].as_str().map(str::to_owned))
            .collect();
        self.frame_sessions.retain(|target, _| ids.contains(target));
        let top = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(root_session))?;
        let mut rows = HashMap::new();
        add_tree(
            &top["frameTree"],
            None,
            root_session,
            false,
            &ids,
            &mut rows,
            0,
        )?;
        let main = field(&top["frameTree"]["frame"], "id")?.to_owned();
        if self.pages.get(page).map(String::as_str) != Some(root_session) {
            return Err(UNKNOWN.into());
        }
        let mut pending = remote;
        let mut complete = true;
        for _ in 0..DEPTH {
            let mut rest = Vec::new();
            let mut added = false;
            for info in pending.drain(..) {
                let id = field(info, "targetId")?;
                if rows.contains_key(id) {
                    continue;
                }
                let hint = info["parentFrameId"].as_str();
                let parent_sessions: Vec<String> = if let Some(parent) = hint {
                    match rows.get(parent) {
                        Some(r) => vec![r.session.clone()],
                        None => {
                            rest.push(info);
                            continue;
                        }
                    }
                } else {
                    let sessions: HashSet<_> = rows.values().map(|r| r.session.clone()).collect();
                    sessions.into_iter().collect()
                };
                let mut verified = None;
                for s in parent_sessions {
                    if self
                        .cdp
                        .call("DOM.getFrameOwner", json!({"frameId":id}), Some(&s))
                        .ok()
                        .is_some_and(|x| x["backendNodeId"].as_i64().is_some_and(|n| n > 0))
                    {
                        verified = Some(s);
                        break;
                    }
                }
                let Some(embedder_session) = verified else {
                    rest.push(info);
                    continue;
                };
                if !self.frame_sessions.contains_key(id) {
                    if self.frame_sessions.len() >= LIMIT {
                        return Err("FRAME_LIMIT: child session count exceeded".into());
                    }
                    let a = self.cdp.call(
                        "Target.attachToTarget",
                        json!({"targetId":id,"flatten":true}),
                        None,
                    )?;
                    let s = field(&a, "sessionId")?.to_string();
                    let enable = (|| -> Result<()> {
                        self.cdp.call(
                            "Page.enable",
                            json!({"enableFileChooserOpenedEvent":true}),
                            Some(&s),
                        )?;
                        for method in ["DOM.enable", "Runtime.enable", "Network.enable"] {
                            self.cdp.call(method, json!({}), Some(&s))?;
                        }
                        let _ = self.cdp.call("DeviceAccess.enable", json!({}), Some(&s));
                        Ok(())
                    })();
                    if let Err(e) = enable {
                        let _ =
                            self.cdp
                                .call("Target.detachFromTarget", json!({"sessionId":s}), None);
                        return Err(e);
                    }
                    self.frame_sessions.insert(id.to_string(), s);
                }
                let s = self.frame_sessions[id].clone();
                let t = match self.cdp.call("Page.getFrameTree", json!({}), Some(&s)) {
                    Ok(v) => v,
                    Err(_) => {
                        self.frame_sessions.remove(id);
                        let _ =
                            self.cdp
                                .call("Target.detachFromTarget", json!({"sessionId":s}), None);
                        return Err(STALE.into());
                    }
                };
                let f = &t["frameTree"]["frame"];
                if f["id"] != id {
                    return Err(STALE.into());
                }
                let p = f["parentId"].as_str().or(hint).ok_or(STALE)?;
                if hint.is_some_and(|h| h != p)
                    || !rows.get(p).is_some_and(|r| r.session == embedder_session)
                {
                    return Err(STALE.into());
                }
                add_tree(
                    &t["frameTree"],
                    Some(p.into()),
                    &s,
                    true,
                    &ids,
                    &mut rows,
                    0,
                )?;
                added = true;
            }
            complete = !rest.iter().any(|t| {
                t["parentFrameId"]
                    .as_str()
                    .is_some_and(|id| rows.contains_key(id))
                    || t["parentId"].as_str() == Some(page)
            });
            if !added || rest.is_empty() {
                break;
            }
            pending = rest;
        }
        if !rows.contains_key(&main) {
            return Err(STALE.into());
        }
        Ok((rows, complete))
    }
    pub(super) fn browser_frames(&mut self, args: &Value) -> Result<Value> {
        let (page, s) = self.page(args)?;
        let (rows, complete) = self.frame_inventory(&page, &s)?;
        let mut keys: Vec<&String> = rows.keys().collect();
        keys.sort();
        let mut frames = Vec::with_capacity(keys.len());
        for id in keys {
            let chain = ancestry(&rows, id)?;
            let r = chain.last().ok_or(STALE)?;
            let path: Vec<String> = chain
                .iter()
                .enumerate()
                .map(|(i, node)| {
                    if i == 0 {
                        "main".into()
                    } else if node.name.is_empty() {
                        format!("[{}]", origin(&node.url))
                    } else {
                        node.name.clone()
                    }
                })
                .collect();
            frames.push(json!({"frame_id":r.frame,"document_id":r.loader,"parent_frame_id":r.parent,"is_main":r.parent.is_none(),
                "origin":origin(&r.url),"name":r.name,"depth":chain.len()-1,"path":path,"process_boundary":r.boundary,
                "supported":chain.iter().enumerate().all(|(i,n)|allowed(&n.url,i>0) && !n.loader.is_empty())}));
        }
        frames.sort_by(|a, b| {
            a["depth"]
                .as_u64()
                .cmp(&b["depth"].as_u64())
                .then_with(|| a["frame_id"].as_str().cmp(&b["frame_id"].as_str()))
        });
        Ok(json!({"page_id":page,"frames":frames,"complete":complete}))
    }
    pub(super) fn resolve_frame_context(&mut self, args: &Value) -> Result<FrameContext> {
        let (page, root_session) = self.page(args)?;
        let top = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(&root_session))?;
        let root = encode_frame(&top["frameTree"]["frame"], None, &root_session, false)?;
        let requested = match args.get("frame_id") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .ok_or(UNKNOWN)?,
            ),
        };
        let chain = if requested.is_none_or(|id| id == root.frame) {
            vec![root]
        } else {
            ancestry(
                &self.frame_inventory(&page, &root_session)?.0,
                requested.ok_or(UNKNOWN)?,
            )?
        };
        if !chain
            .iter()
            .enumerate()
            .all(|(i, n)| allowed(&n.url, i > 0) && !n.loader.is_empty())
        {
            return Err("FRAME_UNSUPPORTED: expected an HTTP(S) document or an inherited blank/srcdoc frame".into());
        }
        let n = chain.last().ok_or(STALE)?;
        let world = self.cdp.call(
            "Page.createIsolatedWorld",
            json!({"frameId":n.frame,"worldName":"locmcp-frame-v1"}),
            Some(&n.session),
        )?;
        let result = FrameContext {
            page,
            frame: n.frame.clone(),
            session: n.session.clone(),
            url: n.url.clone(),
            loader: n.loader.clone(),
            context: world["executionContextId"].as_i64().ok_or(STALE)?,
            root_session,
            chain,
        };
        self.check_frame_context(&result)?;
        Ok(result)
    }
    pub(super) fn check_frame_context(&mut self, f: &FrameContext) -> Result<()> {
        if self.pages.get(&f.page) != Some(&f.root_session) {
            return Err(STALE.into());
        }
        let mut seen: HashMap<&str, Value> = HashMap::new();
        for (i, node) in f.chain.iter().enumerate() {
            if node.boundary {
                let owner = self
                    .cdp
                    .call(
                        "DOM.getFrameOwner",
                        json!({"frameId":node.frame}),
                        Some(&f.chain[i - 1].session),
                    )
                    .map_err(|_| STALE)?;
                if !owner["backendNodeId"].as_i64().is_some_and(|id| id > 0) {
                    return Err(STALE.into());
                }
            }
            if !seen.contains_key(node.session.as_str()) {
                let t = self
                    .cdp
                    .call("Page.getFrameTree", json!({}), Some(&node.session))
                    .map_err(|_| STALE)?;
                seen.insert(&node.session, t);
            }
            let doc =
                locate(&seen[node.session.as_str()]["frameTree"], &node.frame, 0).ok_or(STALE)?;
            if !frame_identity(node, doc)
                || doc["parentId"]
                    .as_str()
                    .zip(node.parent.as_deref())
                    .is_some_and(|(a, b)| a != b)
            {
                return Err(STALE.into());
            }
        }
        Ok(())
    }
    pub(super) fn check_frame_point(
        &mut self,
        f: &FrameContext,
        mut x: f64,
        mut y: f64,
    ) -> Result<(f64, f64)> {
        self.check_frame_context(f)?;
        for i in (1..f.chain.len()).rev() {
            let node = &f.chain[i];
            if !node.boundary {
                continue;
            }
            let parent = &f.chain[i - 1];
            let world = self.cdp.call(
                "Page.createIsolatedWorld",
                json!({"frameId":node.frame,"worldName":"locmcp-frame-v1"}),
                Some(&node.session),
            )?;
            let dims=self.cdp.call("Runtime.evaluate",json!({"contextId":world["executionContextId"],"expression":"[window.innerWidth,window.innerHeight]","returnByValue":true,"silent":true}),Some(&node.session))?;
            let d = &dims["result"]["value"];
            let w = d[0].as_f64().ok_or(STALE)?;
            let h = d[1].as_f64().ok_or(STALE)?;
            if !(x >= 0. && y >= 0. && x < w && y < h) {
                return Err("ELEMENT_OUTSIDE_FRAME".into());
            }
            let owner = self.cdp.call(
                "DOM.getFrameOwner",
                json!({"frameId":node.frame}),
                Some(&parent.session),
            )?;
            let id = owner["backendNodeId"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or(STALE)?;
            let model = self.cdp.call(
                "DOM.getBoxModel",
                json!({"backendNodeId":id}),
                Some(&parent.session),
            )?;
            let q = model["model"]["content"]
                .as_array()
                .filter(|a| a.len() == 8)
                .ok_or(STALE)?;
            let c: Vec<f64> = q
                .iter()
                .map(|v| v.as_f64().ok_or(STALE.to_string()))
                .collect::<Result<_>>()?;
            if (c[1] - c[3]).abs() > 0.25
                || (c[2] - c[4]).abs() > 0.25
                || (c[5] - c[7]).abs() > 0.25
                || (c[6] - c[0]).abs() > 0.25
                || c[2] <= c[0]
                || c[5] <= c[1]
            {
                return Err("FRAME_GEOMETRY_UNSUPPORTED: inspect a screenshot".into());
            }
            x = c[0] + (x / w) * (c[2] - c[0]);
            y = c[1] + (y / h) * (c[5] - c[1]);
            let hit = self.cdp.call(
                "DOM.getNodeForLocation",
                json!({"x":x.round() as i32,"y":y.round() as i32}),
                Some(&parent.session),
            )?;
            let inner = hit["frameId"]
                .as_str()
                .is_some_and(|hid| f.chain[i..].iter().any(|n| n.frame == hid));
            if hit["backendNodeId"].as_i64() != Some(id) && !inner {
                return Err("ELEMENT_OBSCURED: another element covers the containing frame".into());
            }
        }
        Ok((x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_paths_and_identity() {
        let ft = json!({"frame":{"id":"root","loaderId":"A","url":"https://a.test"},"childFrames":[{"frame":{"id":"child","parentId":"root","loaderId":"B","url":"about:srcdoc"}}]});
        let mut rows = HashMap::new();
        add_tree(
            &ft,
            None,
            "page-session",
            false,
            &HashSet::new(),
            &mut rows,
            0,
        )
        .unwrap();
        let c = ancestry(&rows, "child").unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].frame, "root");
        assert!(ancestry(&rows, "another-page").is_err());
        let mut f = locate(&ft, "child", 0).unwrap().clone();
        assert!(frame_identity(&c[1], &f));
        f["loaderId"] = json!("fresh");
        assert!(!frame_identity(&c[1], &f));
        assert!(!allowed("about:srcdoc", false));
        assert!(allowed("about:srcdoc", true));
        assert!(!allowed("chrome://settings", true));
    }
    #[test]
    fn private_urls_not_in_inventory() {
        assert_eq!(
            origin("https://bank.test/path?token=xyz"),
            "https://bank.test"
        );
        assert_eq!(origin("data:text/plain,secret"), "(restricted)");
    }
}

#[cfg(test)]
mod chromium_test {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
        time::{Duration, Instant},
    };
    #[test]
    #[ignore = "requires installed Chromium and an unlocked, interactive Windows desktop"]
    fn frame_boundary_native() {
        let paths = [
            (
                "ProgramFiles(x86)",
                r"Microsoft\Edge\Application\msedge.exe",
            ),
            ("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
            ("LOCALAPPDATA", r"Google\Chrome\Application\chrome.exe"),
        ];
        let exe = paths
            .iter()
            .filter_map(|(env, p)| Some(PathBuf::from(std::env::var_os(env)?).join(p)))
            .find(|p| p.is_file())
            .expect("no owned-browser executable found");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let _stop = Stop(stop);
        std::thread::spawn(move || {
            while !s.load(std::sync::atomic::Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut peer, _)) => {
                        std::thread::spawn(move || {
                            let _ = peer.set_read_timeout(Some(Duration::from_secs(2)));
                            let mut buf = [0u8; 2048];
                            let req = match peer.read(&mut buf) {
                                Ok(n) => String::from_utf8_lossy(&buf[..n]).into_owned(),
                                Err(_) => return,
                            };
                            let body = if req.starts_with("GET /root ") {
                                format!(
                                    r#"<!doctype html><style>body{{margin:0}}iframe{{position:absolute;left:120px;top:140px;width:430px;height:240px}}#overlay{{display:none;position:fixed;inset:0;background:silver}}</style><iframe name="remote" src="http://localhost:{port}/child"></iframe><div id="overlay"></div>"#
                                )
                            } else if req.starts_with("GET /child ") {
                                r#"<!doctype html><button id="go" onclick="this.textContent='Delivered'">Save</button><iframe name="inner" src="/inside"></iframe>"#.to_string()
                            } else {
                                "<!doctype html><b>Nested document</b>".to_string()
                            };
                            let _ = write!(
                                peer,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(4)),
                }
            }
        });
        let temp = std::env::temp_dir().join(format!("frame-qa-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&temp).unwrap();
        struct Tmp(PathBuf);
        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let _temp = Tmp(temp.clone());
        let grant =
            crate::browser_profiles::GrantScope::new(&temp, "locmcp-frames-local-test").unwrap();
        let mut b = Browser::launch(
            crate::cdp::LaunchOptions {
                scope: &grant,
                path: &exe,
                persist: false,
                profile_id: None,
                headless: true,
                detail: false,
            },
            &temp,
            None,
        )
        .unwrap();
        let (p, top) = b.page(&json!({})).unwrap();
        b.cdp
            .call(
                "Page.navigate",
                json!({"url":format!("http://127.0.0.1:{port}/root")}),
                Some(&top),
            )
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let (child, inner) = loop {
            let list = b.browser_frames(&json!({"page_id":p}));
            if let Ok(v) = &list {
                let ns = v["frames"].as_array().unwrap();
                if let (Some(c), Some(n)) = (
                    ns.iter().find(|c| c["is_main"] == false && c["depth"] == 1),
                    ns.iter().find(|c| {
                        c["depth"] == 2
                            && c["supported"] == true
                            && c["origin"] == format!("http://localhost:{port}")
                    }),
                ) {
                    assert_eq!(
                        c["process_boundary"], true,
                        "test requires real site isolation, not just cross-origin"
                    );
                    break (
                        c["frame_id"].as_str().unwrap().to_string(),
                        n["frame_id"].as_str().unwrap().to_string(),
                    );
                }
            }
            assert!(
                Instant::now() < until,
                "frame tree did not settle: {list:?}"
            );
            std::thread::sleep(Duration::from_millis(30));
        };
        let f = b
            .resolve_frame_context(&json!({"page_id":p,"frame_id":child}))
            .unwrap();
        let nested = b
            .resolve_frame_context(&json!({"page_id":p,"frame_id":inner}))
            .unwrap();
        let t=b.cdp.call("Runtime.evaluate",json!({"contextId":nested.context,"expression":"document.body.textContent","returnByValue":true}),Some(&nested.session)).unwrap();
        assert_eq!(t["result"]["value"], "Nested document");
        let o = b
            .cdp
            .call(
                "Runtime.evaluate",
                json!({"contextId":f.context,"expression":"document.querySelector('#go')"}),
                Some(&f.session),
            )
            .unwrap();
        let obj = field(&o["result"], "objectId").unwrap();
        let d = b
            .cdp
            .call(
                "DOM.describeNode",
                json!({"objectId":obj}),
                Some(&f.session),
            )
            .unwrap();
        let id = d["node"]["backendNodeId"].as_i64().unwrap();
        let bm = b
            .cdp
            .call(
                "DOM.getBoxModel",
                json!({"backendNodeId":id}),
                Some(&f.session),
            )
            .unwrap();
        let quad = bm["model"]["content"].as_array().unwrap();
        let x = (quad[0].as_f64().unwrap() + quad[4].as_f64().unwrap()) / 2.0;
        let y = (quad[1].as_f64().unwrap() + quad[5].as_f64().unwrap()) / 2.0;
        let (rx, ry) = b.check_frame_point(&f, x, y).unwrap();
        assert!(
            rx > x + 100. && ry > y + 100.,
            "root projection {x}/{y} -> {rx}/{ry}"
        );
        b.cdp
            .call(
                "Runtime.evaluate",
                json!({"expression":"document.querySelector('#overlay').style.display='block'"}),
                Some(&top),
            )
            .unwrap();
        assert!(
            b.check_frame_point(&f, x, y)
                .unwrap_err()
                .contains("OBSCURED")
        );
        b.cdp
            .call(
                "Runtime.evaluate",
                json!({"expression":"document.querySelector('#overlay').style.display='none'"}),
                Some(&top),
            )
            .unwrap();
        for event in ["mousePressed", "mouseReleased"] {
            b.cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({"type":event,"x":rx,"y":ry,"button":"left","clickCount":1}),
                    Some(&top),
                )
                .unwrap();
        }
        let res=b.cdp.call("Runtime.evaluate",json!({"contextId":f.context,"expression":"document.querySelector('#go').textContent","returnByValue":true}),Some(&f.session)).unwrap();
        assert_eq!(res["result"]["value"], "Delivered");
        b.cdp
            .call(
                "Runtime.evaluate",
                json!({"contextId":f.context,"expression":"location.reload()"}),
                Some(&f.session),
            )
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while b.check_frame_context(&f).is_ok() {
            assert!(Instant::now() < until, "stale document accepted");
            std::thread::sleep(Duration::from_millis(20));
        }
        b.close().unwrap();
    }
}
