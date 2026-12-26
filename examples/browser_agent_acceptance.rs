#[cfg(windows)]
mod win {
    use locmcp_core::{
        browser,
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value as V, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        path::{Path, PathBuf},
        process::Command,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        thread,
        time::{Duration, Instant},
    };
    type R<T> = Result<T, String>;
    macro_rules! check { ($e:expr,$($arg:tt)*)=>{if !($e){return Err(format!($($arg)*));}} }
    const SHELL: &str = r#"<!doctype html><meta charset=utf-8><title>QA Fixture</title>
    <body><button id=save>Save</button><output id=result></output><div id=overlay>Overlay</div>
    <button id="choose" onclick="document.getElementById('file').click()">Browse fixture files</button>
    <label>Attach fixture<input type=file id=file onchange="document.getElementById('result').textContent='Assigned '+this.files[0].size"></label>
    <button id=trace onclick="fetch('/missing?LOCAL_FIXTURE_QUERY');console.warn('LOCAL_FIXTURE_CONSOLE');this.textContent='Trace complete'">Trace action</button>
    <button id=next>Navigate</button><button id=later>Must not run</button><button id=popup>Open tab</button>
    <button id=dialog>Open confirm</button><a id=download href="/download" download="fixture.txt">Download</a>
    <label><input id=flag type=checkbox checked>Sample flag</label><button id=disabled disabled>Disabled action</button>
    <section id="qa-inspect"><button data-testid="qa-inspect-button">Unique control</button><button>Duplicate</button><button>Duplicate</button>
    <label>Private<input type=password value="SYNTHETIC-PRIVATE-FIXTURE-3409"></label></section><article id="qa-article"><h1>Offline fixture article</h1><p>Article body marker.</p></article>
    <style>#save,#overlay{width:64px;height:32px}#overlay{position:absolute;left:8px;top:8px;z-index:5;background:silver}</style>
    <script>
    const by=id=>document.getElementById(id);
    const ping=path=>{const x=new XMLHttpRequest();x.open('GET',path,false);x.send();};
    function stage(n){by('save').hidden=n==0;by('overlay').hidden=n!=1}
    const mode=location.pathname;
    stage(mode==='/phases'?0:2);
    if(mode==='/phases'){let old=0;setInterval(async()=>{let n=Number(await(await fetch('/phase')).text());if(n!==old){stage(n);old=n;ping('/seen/'+n)}},100)}
    by('save').onclick=()=>{by('save').style.backgroundColor='#c40000';ping('/hit/save');if(mode!=='/unconfirmed')setTimeout(()=>by('result').textContent='Saved marker',80)};
    by('later').onclick=()=>ping('/hit/later');
    by('next').onclick=()=>{ping('/hit/nav');location.assign('/destination')};
    by('popup').onclick=()=>window.open('/child','_blank');
    by('dialog').onclick=()=>{by('result').textContent=confirm('QA confirm only')?'Accepted':'Dismissed'};
    </script>"#;
    #[derive(Default)]
    struct Counters {
        phase: AtomicUsize,
        seen: AtomicUsize,
        save: AtomicUsize,
        later: AtomicUsize,
        nav: AtomicUsize,
        inner: AtomicUsize,
        epoch: AtomicUsize,
        doc: AtomicUsize,
    }
    struct Fixture {
        c: Arc<Counters>,
        stop: Arc<AtomicBool>,
        addr: std::net::SocketAddr,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.stop.store(true, SeqCst);
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
    impl Fixture {
        fn new() -> R<Self> {
            let listener = TcpListener::bind("127.0.0.1:0").map_err(err)?;
            let addr = listener.local_addr().map_err(err)?;
            let c = Arc::new(Counters::default());
            let stop = Arc::new(AtomicBool::new(false));
            let cc = c.clone();
            let ending = stop.clone();
            let port = addr.port();
            let th = thread::spawn(move || {
                for conn in listener.incoming() {
                    if ending.load(SeqCst) {
                        break;
                    }
                    if let Ok(stream) = conn {
                        let c = cc.clone();
                        thread::spawn(move || {
                            let _ = serve(stream, c, port);
                        });
                    }
                }
            });
            Ok(Self {
                c,
                stop,
                addr,
                thread: Some(th),
            })
        }
        fn url(&self, p: &str) -> String {
            format!("http://{}{}", self.addr, p)
        }
    }
    fn serve(mut sock: TcpStream, c: Arc<Counters>, port: u16) -> std::io::Result<()> {
        sock.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        let mut buf = BufReader::new(sock.try_clone()?);
        (&mut buf).take(4096).read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("/missing");
        let mut headers = String::new();
        let mut len = 0;
        loop {
            let mut h = String::new();
            let n = (&mut buf).take(8192).read_line(&mut h)?;
            len += n;
            if n == 0 || h == "\r\n" || len > 16384 {
                break;
            }
        }
        let body=match path {
            "/phases"|"/confirmed"|"/unconfirmed"|"/basic"|"/batch"|"/dialogs"|"/tabs"|"/downloads"=>SHELL.to_owned(),
            "/phase"=>c.phase.load(SeqCst).to_string(),
            "/seen/1"|"/seen/2"=>{c.seen.store(if path.ends_with('1'){1}else{2},SeqCst);"ok".into()},
            "/hit/save"|"/hit/later"|"/hit/nav"|"/hit/inner"=>{let a=match path{"/hit/save"=>&c.save,"/hit/later"=>&c.later,"/hit/nav"=>&c.nav,_=>&c.inner};a.fetch_add(1,SeqCst);"ok".into()},
            "/child"=> "<!doctype html><title>QA Fixture</title><h1>Popup target</h1>".into(),
            "/destination"=>"<!doctype html><h1>Destination</h1><button id=later onclick=\"fetch('/hit/later')\">Must not run</button>".into(),
            "/download"=>{headers="Content-Disposition: attachment; filename=fixture.txt\r\n".into();"offline acceptance payload\n".into()},
            "/frames"=>"<title>Frames outer</title><iframe title=middle name=middle src='/middle'></iframe>".to_string(),
            "/middle"=>format!("<title>Middle</title><iframe title=leaf name=leaf src='http://localhost:{port}/inner'></iframe>"),
            "/epoch"=>c.epoch.load(SeqCst).to_string(),
            p if p.starts_with("/doc/")=>{if let Ok(n)=p[5..].parse::<usize>(){c.doc.store(n,SeqCst)}"ok".into()},
            p if p=="/inner"||p=="/inner?version=2"=>r#"<title>Leaf</title><button id=inner onclick="const x=new XMLHttpRequest();x.open('GET','/hit/inner',false);x.send();this.textContent='Clicked leaf'">Leaf action</button><script>
            const v=location.search?2:1; fetch('/doc/'+v);if(v===1)setInterval(async()=>{if(await(await fetch('/epoch')).text()==='2')location.replace('/inner?version=2')},120);
            </script>"#.into(),
            _ => {write!(sock,"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;return Ok(())}
        };
        write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            if path == "/download" {
                "application/octet-stream"
            } else {
                "text/html; charset=utf-8"
            },
            body.len()
        )?;
        Ok(())
    }
    fn err(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
    fn until(mut f: impl FnMut() -> bool) -> R<()> {
        let t = Instant::now();
        while !f() {
            if t.elapsed() > Duration::from_secs(6) {
                return Err("fixture acknowledgement timeout".into());
            }
            thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }
    struct Lab<'a> {
        s: &'a LocalServer,
        fixture: Fixture,
        count: u32,
        page: String,
        root: &'a Path,
    }
    impl Lab<'_> {
        fn raw(&mut self, name: &str, args: V) -> R<V> {
            let addr = self
                .s
                .url
                .trim_start_matches("http://")
                .trim_end_matches("/mcp");
            self.count += 1;
            let mut stream = TcpStream::connect(addr).map_err(err)?;
            stream
                .set_read_timeout(Some(Duration::from_secs(40)))
                .map_err(err)?;
            let body=json!({"jsonrpc":"2.0","id":self.count,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
            write!(stream,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",self.s.token(),body.len(),body).map_err(err)?;
            let mut resp = String::new();
            stream.read_to_string(&mut resp).map_err(err)?;
            let (_, b) = resp.split_once("\r\n\r\n").ok_or("invalid HTTP response")?;
            let v: V = serde_json::from_str(b).map_err(err)?;
            let r = &v["result"];
            check!(v["error"].is_null(), "MCP {name}: {}", v["error"]);
            let image = r["content"][0]["type"] == "image";
            if image {
                check!(
                    r["content"][0]["mimeType"] == "image/png"
                        && r["content"][0]["data"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty()),
                    "invalid screenshot payload"
                );
            }
            let txt = r["content"][if image { 1 } else { 0 }]["text"]
                .as_str()
                .ok_or("missing MCP content")?;
            Ok(serde_json::from_str(txt)
                .unwrap_or_else(|_| json!({"code":txt,"mcp_error":r["isError"]})))
        }
        fn page_call(&mut self, n: &str, mut a: V) -> R<V> {
            a["page_id"] = json!(self.page);
            self.raw(n, a)
        }
        fn go(&mut self, path: &str) -> R<()> {
            let r = self.page_call("browser_navigate", json!({"url":self.fixture.url(path)}))?;
            check!(
                r["code"].is_null() && r["mcp_error"] != true,
                "navigate failed: {r}"
            );
            Ok(())
        }
        fn snap(&mut self, selector: &str) -> R<V> {
            self.page_call("browser_snapshot", json!({"selector":selector}))
        }
        fn act(&mut self, s: &V, id: &str, mut a: V) -> R<V> {
            let nodes = s["nodes"]
                .as_array()
                .ok_or_else(|| format!("snapshot has no nodes: {s}"))?;
            let el = nodes
                .iter()
                .find(|n| n["name"] == id && n["reference"].is_string())
                .ok_or_else(|| format!("missing referenced {id}: {s}"))?;
            a["reference"] = el["reference"].clone();
            a["observation_id"] = s["observation_id"].clone();
            a["action"] = json!("click");
            self.page_call("browser_action", a)
        }
        fn wait(&mut self, a: V, expected: bool) -> R<V> {
            let v = self.page_call("browser_wait", a)?;
            check!(
                v["matched"].as_bool() == Some(expected),
                "unexpected wait: {v}"
            );
            Ok(v)
        }
        fn run(&mut self, n: &str) -> R<()> {
            match n {
                "headless" => {
                    let s = self.raw("browser_session", json!({"operation":"status"}))?;
                    check!(
                        s["headless"] == true
                            && s["visible_windows"] == 0
                            && s["active_processes"].as_u64().unwrap_or(0) > 0,
                        "headless status: {s}"
                    );
                }
                "phases" => {
                    self.go("/phases")?;
                    self.wait(json!({"kind":"selector","value":"#save"}), true)?;
                    let v = self.wait(
                        json!({"selector":"#save","state":"visible","timeout_ms":200}),
                        false,
                    )?;
                    check!(
                        v["code"] == "WAIT_TIMEOUT" && !v["last"].is_null(),
                        "timeout must report last observation: {v}"
                    );
                    self.fixture.c.phase.store(1, SeqCst);
                    until(|| self.fixture.c.seen.load(SeqCst) == 1)?;
                    self.wait(json!({"selector":"#save","state":"visible"}), true)?;
                    let snap = self.snap("#save")?;
                    let v = self.act(&snap, "Save", json!({}))?;
                    check!(
                        v["delivery"] == "not_delivered" && v["code"] == "TARGET_OBSCURED",
                        "overlay must be identified: {v}"
                    );
                    check!(
                        self.fixture.c.save.load(SeqCst) == 0,
                        "covered button received input"
                    );
                    self.fixture.c.phase.store(2, SeqCst);
                    until(|| self.fixture.c.seen.load(SeqCst) == 2)?;
                    self.wait(json!({"condition":{"all":[{"role":"button","name":"Save","state":"enabled"},{"any":[{"selector":"#overlay","state":"hidden"},{"selector":".nonexistent","state":"visible"}]},{"selector":"#flag","state":"checked"},{"selector":"#disabled","state":"disabled"}]}}),true)?;
                    let s = self.snap("#save")?;
                    let v = self.act(
                        &s,
                        "Save",
                        json!({"expect":{"kind":"text","value":"Saved marker"}}),
                    )?;
                    check!(
                        v["delivery"] == "delivered_verified"
                            && self.fixture.c.save.load(SeqCst) == 1,
                        "uncovered click not verified exactly once: {v}"
                    );
                }
                "save-confirmed" | "save-unconfirmed" => {
                    let yes = n == "save-confirmed";
                    self.go(if yes { "/confirmed" } else { "/unconfirmed" })?;
                    self.wait(json!({"kind":"selector","value":"#save"}), true)?;
                    let s = self.snap("#save")?;
                    let args = json!({"observe":true,"expect":{"kind":"text","value":"Saved marker"},"timeout_ms":800});
                    let v = self.act(&s, "Save", args.clone())?;
                    check!(
                        v["delivery"]
                            == if yes {
                                "delivered_verified"
                            } else {
                                "delivered_unverified"
                            },
                        "save outcome: {v}"
                    );
                    check!(
                        v["observation"]["observation_id"].is_string()
                            && v["observation"]["observation_id"] != s["observation_id"],
                        "must return a fresh observation, not old refs: {v}"
                    );
                    let replay = self.act(&s, "Save", args)?;
                    check!(
                        replay.to_string().contains("STALE_BROWSER_OBSERVATION"),
                        "replay was not refused: {replay}"
                    );
                    check!(
                        self.fixture.c.save.load(SeqCst) == 1,
                        "save delivered {} times",
                        self.fixture.c.save.load(SeqCst)
                    );
                }
                "batch-navigation" => {
                    self.go("/batch")?;
                    self.wait(json!({"kind":"selector","value":"#next"}), true)?;
                    let first = self.snap("#next")?;
                    let target = first["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|n| n["name"] == "Navigate")
                        .ok_or("missing Navigate")?["reference"]
                        .clone();
                    let mixed = self.page_call(
                        "browser_action_batch",
                        json!({
                        "observation_id":first["observation_id"], "steps":[
                            {"action":"get","property":"name","reference":target},
                            {"action":"is","state":"enabled","equals":true,"reference":target},
                            {"action":"hover","reference":target},
                            {"action":"wait","condition":{"kind":"selector","value":"#next"}},
                            {"action":"snapshot"}
                        ]}),
                    )?;
                    check!(
                        mixed["completed"] == 5
                            && mixed["steps"][0]["value"] == "Navigate"
                            && mixed["steps"][4]["observation"]["observation_id"].is_string(),
                        "mixed batch failed: {mixed}"
                    );
                    let probe = self.snap("#next")?;
                    let button = probe["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|n| n["name"] == "Navigate")
                        .ok_or("missing button")?["reference"]
                        .clone();
                    let stopped = self.page_call(
                        "browser_action_batch",
                        json!({
                        "observation_id":probe["observation_id"], "steps":[
                            {"action":"is","state":"enabled","equals":false,"reference":button},
                            {"action":"click","reference":button}
                        ]}),
                    )?;
                    check!(
                        stopped["completed"] == 0
                            && stopped["code"] == "STATE_MISMATCH"
                            && self.fixture.c.nav.load(SeqCst) == 0,
                        "failed assertion allowed navigation: {stopped}"
                    );
                    let snap = self.snap("#next,#later")?;
                    let nodes = snap["nodes"].as_array().ok_or("missing batch nodes")?;
                    let rf = |n: &str| {
                        nodes
                            .iter()
                            .find(|r| r["name"] == n)
                            .map(|r| r["reference"].clone())
                            .ok_or("missing batch target")
                    };
                    let v=self.page_call("browser_action_batch",json!({"observation_id":snap["observation_id"],"steps":[{"action":"click","reference":rf("Navigate")?},{"action":"click","reference":rf("Must not run")?}]}))?;
                    check!(
                        v["complete"] == false
                            && v["stopped_at"].is_number()
                            && v["steps"].is_array(),
                        "missing partial report: {v}"
                    );
                    self.wait(json!({"kind":"text","value":"Destination"}), true)?;
                    check!(
                        self.fixture.c.nav.load(SeqCst) == 1
                            && self.fixture.c.later.load(SeqCst) == 0,
                        "batch replayed or continued after navigation"
                    );
                }
                "inspect" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#qa-inspect"}), true)?;
                    let ambiguous = self.page_call(
                        "browser_find",
                        json!({"locator":{"role":"button","name":"Duplicate","exact":true}}),
                    )?;
                    check!(
                        ambiguous["status"] == "ambiguous"
                            && ambiguous["count"] == 2
                            && ambiguous["nodes"]
                                .as_array()
                                .is_some_and(|ns| ns.iter().all(|n| !n["reference"].is_string())),
                        "ambiguous match must not directly authorize a click: {ambiguous}"
                    );
                    let get = self.page_call(
                        "browser_get",
                        json!({"locator":{"testid":"qa-inspect-button"},"property":"bounds"}),
                    )?;
                    check!(
                        get["ok"] == true && !get["value"].is_null(),
                        "missing bounds for unique test id: {get}"
                    );
                    let state = self.page_call(
                        "browser_is",
                        json!({"locator":{"testid":"qa-inspect-button"},"state":"visible"}),
                    )?;
                    check!(
                        state["value"] == true || state["matched"] == true,
                        "visibility missing: {state}"
                    );
                    for r in [
                        self.page_call("browser_snapshot", json!({}))?,
                        self.page_call(
                            "browser_get",
                            json!({"locator":{"css":"input[type=password]"},"property":"all"}),
                        )?,
                        self.page_call("browser_read_text", json!({}))?,
                    ] {
                        check!(
                            !r.to_string().contains("SYNTHETIC-PRIVATE-FIXTURE-3409"),
                            "synthetic protected value appeared in public MCP response"
                        );
                    }
                    let article = self.page_call(
                        "browser_read_text",
                        json!({"scope":"#qa-article","max_chars":1000}),
                    )?;
                    let text = article["text"].as_str().unwrap_or("");
                    check!(
                        text.contains("Article body marker.") && !text.contains("Unique control"),
                        "article text not scoped: {article}"
                    );
                }
                "compact" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#qa-inspect"}), true)?;
                    let opts = json!({"scope":"#qa-inspect","interactive_only":true,"depth":8,"delta":true});
                    let first = self.page_call("browser_snapshot", opts.clone())?;
                    check!(
                        first["mode"] == "full"
                            && first["nodes"].is_array()
                            && !first["revision"].is_null(),
                        "missing delta baseline: {first}"
                    );
                    check!(
                        !first.to_string().contains("Article body marker."),
                        "snapshot escaped subtree"
                    );
                    let mut opt = opts;
                    opt["base_revision"] = first["revision"].clone();
                    let next = self.page_call("browser_snapshot", opt.clone())?;
                    check!(
                        next["mode"] == "unchanged"
                            && next["observation_id"].is_string()
                            && next["observation_id"] != first["observation_id"],
                        "unchanged snapshot must refresh refs: {next}"
                    );
                    opt["scope"] = json!("#qa-article");
                    opt["base_revision"] = next["revision"].clone();
                    let fresh = self.page_call("browser_snapshot", opt)?;
                    check!(
                        fresh["mode"] == "full",
                        "delta crossed incompatible options: {fresh}"
                    );
                }
                "chooser" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#choose"}), true)?;
                    let snap = self.snap("#choose")?;
                    let r = self.act(&snap, "Browse fixture files", json!({}))?;
                    check!(
                        r["dialog"]["kind"] == "file_chooser" && r["dialog"]["blocked"] == true,
                        "file picker not reported as a blocker: {r}"
                    );
                }
                "upload" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#file"}), true)?;
                    let path = self.root.join("local-sample.txt");
                    fs::write(&path, b"SAMPLE").map_err(err)?;
                    let s = self.snap("#file")?;
                    let el = s["nodes"]
                        .as_array()
                        .and_then(|ns| ns.iter().find(|n| n["reference"].is_string()))
                        .ok_or("missing synthetic file input")?;
                    let raw = json!({"action":"set_files","paths":["local-sample.txt"],"reference":el["reference"],"observation_id":s["observation_id"]});
                    let blocked = self.page_call("browser_action", raw)?;
                    check!(
                        blocked["delivery"] == "not_delivered",
                        "files assigned without preview: {blocked}"
                    );
                    let s = self.snap("#file")?;
                    let el = s["nodes"]
                        .as_array()
                        .and_then(|ns| ns.iter().find(|n| n["reference"].is_string()))
                        .ok_or("missing synthetic file input")?;
                    let mut a = json!({"paths":["local-sample.txt"],"reference":el["reference"],"observation_id":s["observation_id"]});
                    let preview = self.page_call("browser_upload_preview", a.clone())?;
                    check!(
                        preview["uploaded"] == false
                            && preview["files"][0]["bytes"] == 6
                            && preview["files"][0]["workspace_path"] == "local-sample.txt"
                            && preview["receiving_page_origin"]
                                .as_str()
                                .is_some_and(|s| s.contains(&self.fixture.addr.to_string())),
                        "incorrect preview: {preview}"
                    );
                    fs::write(path, b"different bytes after preview").map_err(err)?;
                    a["action"] = json!("set_files");
                    a["upload_preview_id"] = preview["upload_preview_id"].clone();
                    a["expect"] = json!({"kind":"text","value":"Assigned 6"});
                    let r = self.page_call("browser_action", a)?;
                    check!(
                        r["delivery"] == "delivered_verified",
                        "approved bytes were not assigned: {r}"
                    );
                }
                "trace" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#trace"}), true)?;
                    let s = self.snap("#trace")?;
                    let r = self.act(
                        &s,
                        "Trace action",
                        json!({"trace":true,"expect":{"kind":"text","value":"Trace complete"}}),
                    )?;
                    let id = r
                        .get("action_id")
                        .or_else(|| r["trace"].get("action_id"))
                        .unwrap_or(&V::Null);
                    check!(id.is_string(), "no trace handle: {r}");
                    let q = self.page_call("browser_diagnostics", json!({"action_id":id}))?;
                    check!(
                        q["action_id"] == *id,
                        "could not retrieve exact action trace: {q}"
                    );
                    check!(
                        !q.to_string().contains("LOCAL_FIXTURE_QUERY")
                            && !q.to_string().contains("LOCAL_FIXTURE_CONSOLE"),
                        "fixture diagnostic details not redacted"
                    );
                }
                "visual" => {
                    self.go("/basic")?;
                    self.wait(json!({"kind":"selector","value":"#save"}), true)?;
                    let region = json!({"x":0,"y":0,"width":60,"height":60});
                    let b = self.page_call(
                        "browser_screenshot",
                        json!({"region":region,"save_baseline":true}),
                    )?;
                    check!(
                        b["region"] == json!([0, 0, 60, 60]) && b["baseline_id"].is_string(),
                        "invalid cropped baseline: {b}"
                    );
                    let params = json!({"region":region,"compare_to":b["baseline_id"]});
                    let no_change = self.page_call("browser_screenshot", params.clone())?;
                    check!(
                        no_change["comparison"]["changed_pixels"] == 0
                            && no_change["comparison"]["total_pixels"] == 3600,
                        "unchanged pixels differ: {no_change}"
                    );
                    let s = self.snap("#save")?;
                    let reference = s["nodes"][0]["reference"].clone();
                    check!(reference.is_string(), "visual target ref missing: {s}");
                    let element = self.page_call(
                        "browser_screenshot",
                        json!({"reference":reference,"observation_id":s["observation_id"]}),
                    )?;
                    check!(
                        element["region"][2].as_u64().is_some_and(|n| n > 0),
                        "element crop failed: {element}"
                    );
                    let annotation = self.page_call(
                        "browser_screenshot",
                        json!({"annotate":[reference],"observation_id":s["observation_id"]}),
                    )?;
                    check!(
                        annotation["annotations"][0]["number"] == 1
                            && annotation["annotations"][0]["reference"] == reference,
                        "missing visual annotation: {annotation}"
                    );
                    let r = self.act(
                        &s,
                        "Save",
                        json!({"expect":{"kind":"text","value":"Saved marker"}}),
                    )?;
                    check!(
                        r["delivery"] == "delivered_verified",
                        "cannot change captured region: {r}"
                    );
                    let changed = self.page_call("browser_screenshot", params)?;
                    check!(
                        changed["comparison"]["changed_pixels"]
                            .as_u64()
                            .unwrap_or(0)
                            > 0
                            && changed["comparison"]["changed_bounds"].is_array(),
                        "region change not detected: {changed}"
                    );
                }
                "frames" => {
                    self.go("/frames")?;
                    until(|| self.fixture.c.doc.load(SeqCst) == 1)?;
                    let v = self.page_call("browser_frames", json!({}))?;
                    let frames = v["frames"]
                        .as_array()
                        .ok_or_else(|| format!("frame list: {v}"))?;
                    let f = frames
                        .iter()
                        .find(|f| f["depth"].as_u64().unwrap_or(0) >= 2)
                        .ok_or_else(|| format!("nested frame not enumerated: {v}"))?;
                    let id = f["frame_id"].clone();
                    check!(
                        id.is_string()
                            && f["path"].is_array()
                            && f["origin"].as_str().unwrap_or("").contains("localhost"),
                        "wrong descendant frame metadata: {f}"
                    );
                    println!("frame process_boundary={}", f["process_boundary"]);
                    let args = json!({"frame_id":id,"selector":"#inner"});
                    let s = self.page_call("browser_snapshot", args.clone())?;
                    let r = self.act(&s, "Leaf action", json!({"frame_id":id}))?;
                    check!(
                        self.fixture.c.inner.load(SeqCst) == 1,
                        "click did not reach nested cross-site frame: {r}"
                    );
                    let s = self.page_call("browser_snapshot", args)?;
                    self.fixture.c.epoch.store(2, SeqCst);
                    until(|| self.fixture.c.doc.load(SeqCst) == 2)?;
                    let r = self.act(&s, "Clicked leaf", json!({"frame_id":id}))?;
                    check!(
                        r.to_string().to_ascii_uppercase().contains("STALE")
                            || r.to_string().contains("DOCUMENT_CHANGED"),
                        "stale frame ref not refused: {r}"
                    );
                    check!(
                        self.fixture.c.inner.load(SeqCst) == 1,
                        "stale frame action delivered"
                    );
                }
                "popup" => {
                    self.go("/tabs")?;
                    self.wait(json!({"kind":"selector","value":"#popup"}), true)?;
                    let s = self.snap("#popup")?;
                    let r = self.act(&s, "Open tab", json!({"expect":{"kind":"new_tab"}}))?;
                    check!(
                        r["delivery"] == "delivered_verified",
                        "popup not linked to action: {r}"
                    );
                    let l = self.raw("browser_pages", json!({}))?;
                    let pages = l["pages"].as_array().ok_or("missing pages")?;
                    let popup = pages
                        .iter()
                        .find(|p| {
                            p["opener_page_id"] == self.page.as_str()
                                && p["page_id"] != self.page.as_str()
                        })
                        .ok_or_else(|| format!("no verified opener: {l}"))?;
                    let w = self.raw(
                        "browser_wait",
                        json!({"page_id":popup["page_id"],"kind":"text","value":"Popup target"}),
                    )?;
                    check!(w["matched"] == true, "wrong popup: {w}");
                }
                "dialog" => {
                    self.go("/dialogs")?;
                    self.wait(json!({"kind":"selector","value":"#dialog"}), true)?;
                    let s = self.snap("#dialog")?;
                    let r = self.act(&s, "Open confirm", json!({}))?;
                    check!(
                        r.to_string().contains("confirm"),
                        "click did not report confirm dialog: {r}"
                    );
                    let d = self.page_call("browser_dialog", json!({"operation":"status"}))?;
                    check!(d["open"] == true, "confirm auto-closed: {d}");
                    self.page_call(
                        "browser_dialog",
                        json!({"operation":"handle","accept":false}),
                    )?;
                    self.wait(json!({"kind":"text","value":"Dismissed"}), true)?;
                }
                "download" => {
                    self.go("/downloads")?;
                    self.wait(json!({"kind":"selector","value":"#download"}), true)?;
                    self.page_call("browser_download", json!({"operation":"arm"}))?;
                    let pending = self.page_call(
                        "browser_download",
                        json!({"operation":"status","wait_ms":150}),
                    )?;
                    check!(
                        pending["status"] == "awaiting_start" && pending["saved"] == false,
                        "unexpected pre-click status: {pending}"
                    );
                    let before = self.snap("#download")?;
                    self.act(&before, "Download", json!({}))?;
                    let ready = self.page_call(
                        "browser_download",
                        json!({"operation":"status","wait_ms":5000}),
                    )?;
                    check!(
                        ready["status"] == "ready" && ready["saved"] == false,
                        "status did not reach ready: {ready}"
                    );
                    self.page_call(
                        "browser_download",
                        json!({"operation":"finish","path":"qa-wait.txt"}),
                    )?;
                    check!(
                        fs::read(self.root.join("qa-wait.txt")).map_err(err)?
                            == b"offline acceptance payload\n",
                        "wrong bytes after status wait"
                    );
                    let s = self.snap("#download")?;
                    let reference = s["nodes"]
                        .as_array()
                        .and_then(|n| n.iter().find(|n| n["name"] == "Download"))
                        .map(|n| n["reference"].clone())
                        .ok_or("missing download ref")?;
                    let r=self.page_call("browser_download",json!({"operation":"save","path":"qa-save.txt","timeout_ms":5000,"observation_id":s["observation_id"],"reference":reference}))?;
                    check!(r["saved"] == true, "download incomplete: {r}");
                    check!(
                        fs::read(self.root.join("qa-save.txt")).map_err(err)?
                            == b"offline acceptance payload\n",
                        "wrong downloaded bytes"
                    );
                }
                _ => return Err(format!("unknown case {n}")),
            }
            Ok(())
        }
    }
    const CASES: &[&str] = &[
        "headless",
        "phases",
        "save-confirmed",
        "save-unconfirmed",
        "batch-navigation",
        "inspect",
        "compact",
        "chooser",
        "upload",
        "trace",
        "visual",
        "frames",
        "popup",
        "dialog",
        "download",
    ];
    fn one(n: &str, root: &Path) -> R<V> {
        let dir = root.join(n);
        fs::create_dir(&dir).map_err(err)?;
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut s = LocalServer::start_with_profile_scope(
            Workspace::open(&dir).map_err(err)?,
            mode,
            &format!("qa-{}", uuid::Uuid::new_v4().simple()),
        )?;
        let fixture = Fixture::new()?;
        let browser = std::env::var_os("LOCMCP_QA_BROWSER")
            .map(PathBuf::from)
            .or_else(|| {
                browser::discover()
                    .into_iter()
                    .find(|b| b.name != "Firefox")
                    .map(|b| b.path)
            })
            .ok_or("no local Chromium browser installed")?;
        s.approve_browser_local(&browser)?;
        let mut l = Lab {
            s: &s,
            fixture,
            count: 0,
            page: String::new(),
            root: &dir,
        };
        let startup = l.raw("browser_session", json!({"operation":"start"}))?;
        let pages = l.raw("browser_pages", json!({}))?;
        l.page = pages["pages"][0]["page_id"]
            .as_str()
            .ok_or_else(|| format!("session setup failed: {startup} {pages}"))?
            .to_owned();
        if std::env::var_os("LOCMCP_QA_BROWSER").is_some() {
            thread::sleep(Duration::from_secs(2));
        }
        l.count = 0;
        let at = Instant::now();
        let result = l.run(n);
        let elapsed = at.elapsed().as_millis();
        let actual = l.fixture.c.save.load(SeqCst);
        let expected = usize::from(matches!(
            n,
            "save-confirmed" | "save-unconfirmed" | "phases" | "visual"
        ));
        let row = json!({"case":n,"passed":result.is_ok(),"failure":result.err(),"calls_excluding_setup":l.count,"wall_ms":elapsed,"save_clicks":actual,"duplicate_save_clicks":actual.saturating_sub(expected)});
        drop(l);
        s.shutdown()?;
        Ok(row)
    }
    fn child(args: &[String]) -> R<()> {
        let selected=match args{[]=>None,[flag,name] if flag=="--case"&&CASES.contains(&name.as_str())=>Some(name.as_str()),_=>return Err("usage: --case <headless|phases|save-confirmed|save-unconfirmed|batch-navigation|inspect|compact|chooser|upload|trace|visual|frames|popup|dialog|download>".into())};
        let mut rows = Vec::new();
        for n in CASES
            .iter()
            .copied()
            .filter(|n| selected.is_none() || selected == Some(*n))
        {
            let row = one(n, Path::new("."))
                .unwrap_or_else(|e| json!({"case":n,"passed":false,"setup_or_cleanup_failure":e}));
            println!("{row}");
            rows.push(row);
        }
        let good = rows.iter().filter(|r| r["passed"] == true).count();
        println!(
            "{}",
            json!({"passed":good,"total":rows.len(),"completion_rate":good as f64/rows.len() as f64,"mcp_calls":rows.iter().filter_map(|r|r["calls_excluding_setup"].as_u64()).sum::<u64>(),"duplicate_save_clicks":rows.iter().filter_map(|r|r["duplicate_save_clicks"].as_u64()).sum::<u64>(),"timing_scope":"scenario only; excludes launch and teardown"})
        );
        if good == rows.len() {
            Ok(())
        } else {
            Err("one or more acceptance scenarios failed".into())
        }
    }
    pub fn main() -> R<()> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("--worker") {
            return child(&args[1..]);
        }
        let root: PathBuf =
            std::env::temp_dir().join(format!("locmcp-browser-qa-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).map_err(err)?;
        let exe = root.join("browser-agent-qa.exe");
        let outcome = (|| {
            fs::copy(std::env::current_exe().map_err(err)?, &exe).map_err(err)?;
            let code = Command::new(&exe)
                .current_dir(&root)
                .arg("--worker")
                .args(args)
                .status()
                .map_err(err)?;
            if code.success() {
                Ok(())
            } else {
                Err("worker returned failure".to_string())
            }
        })();
        fs::remove_dir_all(&root).map_err(err)?;
        outcome
    }
}
#[cfg(windows)]
fn main() -> Result<(), String> {
    win::main()
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows-only real Chromium MCP acceptance");
}
