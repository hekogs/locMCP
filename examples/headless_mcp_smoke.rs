#[cfg(windows)]
fn main() {
    use locmcp_core::{
        browser,
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        sync::{Arc, Mutex},
        time::Duration,
    };
    fn tool(s: &LocalServer, name: &str, args: Value) -> Value {
        let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(40)))
            .unwrap();
        let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        write!(sock,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
        let mut response = String::new();
        sock.read_to_string(&mut response).unwrap();
        serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap()["result"]
            .clone()
    }
    fn ok(s: &LocalServer, n: &str, a: Value) -> Value {
        let v = tool(s, n, a);
        assert_ne!(v["isError"], true, "{n}: {v}");
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    let root = std::env::temp_dir().join(format!("locmcp-cdp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("upload-fixture.txt"), b"fixture upload").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let mut s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let browser = browser::discover()
        .into_iter()
        .find(|b| {
            b.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .eq_ignore_ascii_case("msedge.exe")
        })
        .expect("Edge installed");
    assert_eq!(
        tool(&s, "browser_session", json!({"operation":"start"}))["isError"],
        true
    );
    s.approve_browser_local(&browser.path).unwrap();
    ok(&s, "browser_session", json!({"operation":"start"}));
    let status = ok(&s, "browser_session", json!({"operation":"status"}));
    assert_eq!(status["visible_windows"], 0);
    assert!(status["active_processes"].as_u64().unwrap() > 0);
    println!("CDP headless browser started without visible windows.");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                break;
            };
            let mut buf = [0; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            if String::from_utf8_lossy(&buf[..n]).starts_with("GET /download ") {
                let body = b"fixture download";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture.bin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
                continue;
            }
            let html = r#"<!doctype html><title>locMCP CDP fixture</title><h1>Headless fixture</h1><button onclick="this.textContent='Clicked'">Click fixture</button><label>Fixture text<input oninput="document.getElementById('result').textContent=this.value"></label><p id="result">Empty</p><button id="hover" onmouseenter="document.getElementById('hover-result').textContent='Hovered'" ondblclick="document.getElementById('hover-result').textContent='Double clicked'">Hover target</button><p id="hover-result">Waiting</p><button id="batch" onclick="this.textContent='Batch clicked'">Batch target</button><label>Fixture check<input id="check" type="checkbox" onchange="document.getElementById('check-result').textContent=this.checked?'Checked fixture':'Unchecked fixture'"></label><p id="check-result">Unchecked fixture</p><label>Fixture choice<select id="choice" onchange="document.getElementById('choice-result').textContent=this.value"><option value="one">One</option><option value="two">Two</option></select></label><p id="choice-result">one</p><button id="dialog" onclick="setTimeout(()=>{document.getElementById('dialog-result').textContent=confirm('Fixture dialog')?'Accepted fixture':'Dismissed fixture'},200)">Dialog fixture</button><p id="dialog-result">Waiting dialog</p><script>console.log('fixture diagnostic')</script><button id="drag-source" onmousedown="window.dragActive=true">Drag source</button><button id="drag-target" onmouseup="if(window.dragActive){document.getElementById('drag-result').textContent='Drag complete';window.dragActive=false}">Drag target</button><p id="drag-result">Drag waiting</p><button id="save" onclick="localStorage.setItem('fixture','Saved fixture');document.getElementById('saved').textContent='Saved fixture'">Save fixture</button><p id="saved">Empty saved</p><script>document.getElementById('saved').textContent=localStorage.getItem('fixture')||'Empty saved'</script><label>Upload fixture<input id="upload" type="file" onchange="document.getElementById('upload-result').textContent=this.files[0].name+':'+this.files[0].size"></label><p id="upload-result">No file</p><div id="batch20"></div><script>window.batchCount=0;for(let i=1;i<=20;i++){const b=document.createElement("button");b.textContent="Batch "+i;b.onclick=()=>{b.textContent="Done "+i;window.batchCount++;document.getElementById("count").textContent="Batch count "+window.batchCount};document.getElementById("batch20").appendChild(b)}</script><p id="count">Batch count 0</p><a id="download" href="/download">Download fixture</a>"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
        }
    });
    assert_eq!(
        tool(&s, "browser_navigate", json!({"url":"file:///C:/"}))["isError"],
        true
    );
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    let mut snap = Value::Null;
    for _ in 0..30 {
        snap = ok(&s, "browser_snapshot", json!({}));
        if snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Click fixture")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let button = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Click fixture" && n["role"] == "button")
        .unwrap()["reference"]
        .clone();
    let args = json!({"observation_id":snap["observation_id"],"reference":button,"action":"click"});
    ok(&s, "browser_action", args.clone());
    assert_eq!(tool(&s, "browser_action", args)["isError"], true);
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Clicked")
    );
    let edit = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["role"] == "textbox")
        .unwrap()["reference"]
        .clone();
    ok(
        &s,
        "browser_action",
        json!({"observation_id":snap["observation_id"],"reference":edit,"action":"type_text","text":"CDP fixture text"}),
    );
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "CDP fixture text")
    );
    let snap = ok(
        &s,
        "browser_snapshot",
        json!({"selector":"input:not([type])"}),
    );
    assert_eq!(snap["nodes"].as_array().unwrap().len(), 1);
    let reference = snap["nodes"][0]["reference"].clone();
    ok(
        &s,
        "browser_action",
        json!({"observation_id":snap["observation_id"],"reference":reference,"action":"fill","text":"Replacement!"}),
    );
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Replacement!")
    );
    let edit = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["role"] == "textbox")
        .unwrap()["reference"]
        .clone();
    ok(
        &s,
        "browser_action",
        json!({"observation_id":snap["observation_id"],"reference":edit,"action":"press","key":"Backspace"}),
    );
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Replacement")
    );
    let h = ok(&s, "browser_snapshot", json!({"selector":"#hover"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":h["observation_id"],"reference":h["nodes"][0]["reference"],"action":"hover"}),
    );
    std::thread::sleep(Duration::from_millis(250));
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Hovered"),
        "{snap}"
    );
    let h = ok(&s, "browser_snapshot", json!({"selector":"#hover"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":h["observation_id"],"reference":h["nodes"][0]["reference"],"action":"double_click"}),
    );
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Double clicked")
    );
    let edit = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["role"] == "textbox")
        .unwrap()["reference"]
        .clone();
    let button = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Batch target")
        .unwrap()["reference"]
        .clone();
    let batch = ok(
        &s,
        "browser_action_batch",
        json!({"observation_id":snap["observation_id"],"steps":[{"reference":edit,"action":"fill","text":"Batch value"},{"reference":button,"action":"click"}]}),
    );
    assert_eq!(batch["completed"], 2, "{batch}");
    let snap = ok(&s, "browser_snapshot", json!({}));
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Batch clicked")
    );
    assert!(
        snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Batch value")
    );
    ok(&s, "browser_history", json!({"direction":"reload"}));
    println!("CSS lookup, fill, keyboard, hover, double-click, batch and reload passed.");
    let check = ok(&s, "browser_snapshot", json!({"selector":"#check"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":check["observation_id"],"reference":check["nodes"][0]["reference"],"action":"set_checked","checked":true}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Checked fixture"})
        )["matched"],
        true
    );
    let select = ok(&s, "browser_snapshot", json!({"selector":"#choice"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":select["observation_id"],"reference":select["nodes"][0]["reference"],"action":"select","value":"two"}),
    );
    assert_eq!(
        ok(&s, "browser_wait", json!({"kind":"text","value":"two"}))["matched"],
        true
    );
    let diagnostics = ok(&s, "browser_diagnostics", json!({}));
    assert!(
        diagnostics["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["method"] == "Runtime.consoleAPICalled")
    );
    assert!(
        diagnostics["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["method"] == "Network.responseReceived")
    );
    assert!(!diagnostics.to_string().contains("fixture diagnostic"));
    let d = ok(&s, "browser_snapshot", json!({"selector":"#dialog"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":d["observation_id"],"reference":d["nodes"][0]["reference"],"action":"click"}),
    );
    for _ in 0..20 {
        if ok(&s, "browser_dialog", json!({"operation":"status"}))["open"] == true {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    ok(
        &s,
        "browser_dialog",
        json!({"operation":"handle","accept":true}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Accepted fixture"})
        )["matched"],
        true
    );
    println!("Checkbox, select, console/network metadata and dialog passed.");
    let drag = ok(
        &s,
        "browser_snapshot",
        json!({"selector":"#drag-source,#drag-target"}),
    );
    let source = drag["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Drag source")
        .unwrap()["reference"]
        .clone();
    let dest = drag["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Drag target")
        .unwrap()["reference"]
        .clone();
    ok(
        &s,
        "browser_action",
        json!({"observation_id":drag["observation_id"],"reference":source,"target_reference":dest,"action":"drag"}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Drag complete"})
        )["matched"],
        true
    );
    println!("Browser drag via CDP passed.");
    let up = ok(&s, "browser_snapshot", json!({"selector":"#upload"}));
    assert!(
        up["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["reference"].is_string()),
        "{up}"
    );
    let reference = up["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["reference"].is_string())
        .unwrap()["reference"]
        .clone();
    assert_eq!(
        tool(
            &s,
            "browser_upload_preview",
            json!({"observation_id":up["observation_id"],"reference":reference,"paths":["../outside.txt"]})
        )["isError"],
        true
    );
    let up = ok(&s, "browser_snapshot", json!({"selector":"#upload"}));
    let reference = up["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["reference"].is_string())
        .unwrap()["reference"]
        .clone();
    let preview = ok(
        &s,
        "browser_upload_preview",
        json!({"observation_id":up["observation_id"],"reference":reference,"paths":["upload-fixture.txt"]}),
    );
    ok(
        &s,
        "browser_action",
        json!({"observation_id":up["observation_id"],"reference":reference,"action":"set_files","upload_preview_id":preview["upload_preview_id"]}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"upload-fixture.txt:14"})
        )["matched"],
        true
    );
    println!("Workspace-only file input, traversal denial and staged file upload passed.");
    let many = ok(
        &s,
        "browser_snapshot",
        json!({"selector":"#batch20 button"}),
    );
    assert_eq!(many["nodes"].as_array().unwrap().len(), 20, "{many}");
    let steps = many["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| json!({"reference":n["reference"],"action":"click"}))
        .collect::<Vec<_>>();
    let result = ok(
        &s,
        "browser_action_batch",
        json!({"observation_id":many["observation_id"],"steps":steps}),
    );
    assert_eq!(result["completed"], 20, "{result}");
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Batch count 20"})
        )["matched"],
        true
    );
    println!("All twenty distinct browser batch actions verified.");
    ok(&s, "browser_download", json!({"operation":"arm"}));
    println!("Download armed.");
    let d = ok(&s, "browser_snapshot", json!({"selector":"#download"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":d["observation_id"],"reference":d["nodes"][0]["reference"],"action":"click"}),
    );
    let saved = ok(
        &s,
        "browser_download",
        json!({"operation":"finish","path":"download-fixture.bin","publish":true}),
    );
    assert_eq!(saved["bytes"], 16);
    assert!(saved["artifact"]["id"].is_string());
    ok(
        &s,
        "artifact_manage",
        json!({"operation":"remove","id":saved["artifact"]["id"]}),
    );
    assert_eq!(
        std::fs::read(root.join("download-fixture.bin")).unwrap(),
        b"fixture download"
    );
    assert_eq!(
        tool(
            &s,
            "browser_download",
            json!({"operation":"finish","path":"second.bin"})
        )["isError"],
        true
    );
    println!(
        "Real browser download and artifact publication passed. Pages: {}",
        ok(&s, "browser_pages", json!({}))
    );
    let dimensions = ok(&s, "browser_viewport", json!({"width":800,"height":600}));
    assert_eq!(dimensions["width"], 800);
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"selector","value":"#hover"})
        )["matched"],
        true
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Headless fixture"})
        )["matched"],
        true
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"url","value":format!("http://{addr}/")})
        )["matched"],
        true
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"selector","value":"#does-not-exist","timeout_ms":200})
        )["matched"],
        false
    );
    let full = tool(
        &s,
        "browser_screenshot",
        json!({"full_page":true,"publish":true}),
    );
    let artifact: Value =
        serde_json::from_str(full["content"][1]["text"].as_str().unwrap()).unwrap();
    assert!(artifact["id"].is_string());
    ok(
        &s,
        "artifact_manage",
        json!({"operation":"remove","id":artifact["id"]}),
    );
    assert_eq!(full["content"][0]["mimeType"], "image/png");
    let first =
        ok(&s, "browser_session", json!({"operation":"list"}))["sessions"][0]["session_id"].clone();
    let second = ok(&s, "browser_session", json!({"operation":"start"}))["session_id"].clone();
    assert_ne!(first, second);
    assert_eq!(
        ok(&s, "browser_session", json!({"operation":"list"}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(tool(&s, "browser_snapshot", json!({}))["isError"], true);
    let blank = ok(&s, "browser_snapshot", json!({"session_id":second}));
    assert_eq!(blank["url"], "about:blank");
    let first_snap = ok(
        &s,
        "browser_snapshot",
        json!({"session_id":first,"selector":"#hover"}),
    );
    assert_eq!(
        tool(
            &s,
            "browser_action",
            json!({"session_id":second,"observation_id":first_snap["observation_id"],"reference":first_snap["nodes"][0]["reference"],"action":"click"})
        )["isError"],
        true
    );
    ok(
        &s,
        "browser_session",
        json!({"operation":"stop","session_id":second}),
    );
    assert_eq!(
        ok(&s, "browser_session", json!({"operation":"list"}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    println!(
        "Independent headless sessions, explicit routing, cross-session denial, viewport, waits and full-page screenshot passed."
    );
    let screenshot = tool(&s, "browser_screenshot", json!({}));
    assert_eq!(screenshot["content"][0]["mimeType"], "image/png");
    assert!(
        screenshot["content"][0]["data"]
            .as_str()
            .unwrap()
            .starts_with("iVBOR")
    );
    let new = ok(&s, "browser_session", json!({"operation":"new_page"}));
    let pages = ok(&s, "browser_pages", json!({}));
    assert_eq!(pages["pages"].as_array().unwrap().len(), 2);
    ok(
        &s,
        "browser_session",
        json!({"operation":"close_page","page_id":new["page_id"]}),
    );
    ok(&s, "browser_session", json!({"operation":"stop"}));
    let status = ok(&s, "browser_session", json!({"operation":"status"}));
    assert_eq!(status["active_processes"], 0);
    let saved = ok(
        &s,
        "browser_session",
        json!({"operation":"start","persist":true}),
    );
    let profile = saved["profile_id"].as_str().unwrap().to_owned();
    assert!(
        ok(&s, "browser_session", json!({"operation":"list_profiles"}))["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == &profile)
    );
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"start","profile_id":profile})
        )["isError"],
        true
    );
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"selector","value":"#save"})
        )["matched"],
        true
    );
    let save = ok(&s, "browser_snapshot", json!({"selector":"#save"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":save["observation_id"],"reference":save["nodes"][0]["reference"],"action":"click"}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Saved fixture"})
        )["matched"],
        true
    );
    let stopped = ok(&s, "browser_session", json!({"operation":"stop"}));
    assert_eq!(stopped["graceful"], true, "{stopped}");
    ok(
        &s,
        "browser_session",
        json!({"operation":"start","profile_id":profile}),
    );
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Saved fixture"})
        )["matched"],
        true
    );
    ok(&s, "browser_session", json!({"operation":"stop"}));
    println!(
        "Persistent profile created, concurrent reuse denied, graceful stop and localStorage restoration passed."
    );
    let headed = ok(
        &s,
        "browser_session",
        json!({"operation":"start","headless":false,"diagnostics_detail":true}),
    );
    assert_eq!(headed["headless"], false);
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Headless fixture"})
        )["matched"],
        true
    );
    let status = ok(&s, "browser_session", json!({"operation":"status"}));
    assert_eq!(status["headless"], false);
    assert_eq!(status["visible_windows"], 0);
    assert!(status["private_windows"].as_u64().unwrap() > 0, "{status}");
    let snap = ok(&s, "browser_snapshot", json!({"selector":"#hover"}));
    ok(
        &s,
        "browser_action",
        json!({"observation_id":snap["observation_id"],"reference":snap["nodes"][0]["reference"],"action":"double_click"}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Double clicked"})
        )["matched"],
        true
    );
    let diagnostics = ok(&s, "browser_diagnostics", json!({}));
    assert_eq!(diagnostics["detailed"], true);
    assert!(
        diagnostics["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["method"] == "Runtime.consoleAPICalled"
                && e["data"]["arguments_redacted"] == true
                && e["data"]["argument_count"].as_u64().is_some_and(|n| n > 0)),
        "{diagnostics}"
    );
    assert!(
        diagnostics["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["method"] == "Network.requestWillBeSent"
                && e["data"]["method"] == "GET"
                && e["data"]["origin"] == format!("http://{addr}"))
    );
    println!("Opt-in redacted console metadata and request origin/method diagnostics passed.");
    let img = tool(&s, "browser_screenshot", json!({}));
    assert_eq!(img["content"][0]["mimeType"], "image/png");
    ok(&s, "browser_session", json!({"operation":"stop"}));
    println!("Headed Chromium on a private desktop, CDP actions and screenshot passed.");
    s.revoke_browser();
    assert_eq!(
        tool(&s, "browser_session", json!({"operation":"start"}))["isError"],
        true
    );
    s.approve_browser_local(&browser.path).unwrap();
    assert!(
        ok(&s, "browser_session", json!({"operation":"list_profiles"}))["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == &profile)
    );
    ok(
        &s,
        "browser_session",
        json!({"operation":"start","profile_id":profile}),
    );
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"delete_profile","profile_id":profile})
        )["isError"],
        true
    );
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Saved fixture"})
        )["matched"],
        true
    );
    ok(&s, "browser_session", json!({"operation":"stop"}));
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"start","profile_id":profile,"restore_url":format!("http://{addr}/")})
        )["isError"],
        true
    );
    let restore = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Browser restore fixture"}),
    );
    let key = &restore["room_key"];
    let recovered = ok(
        &s,
        "browser_session",
        json!({"operation":"start","profile_id":profile,"restore_url":format!("http://{addr}/"),"room_key":key,"task_id":restore["id"]}),
    );
    assert_eq!(recovered["task_owned"], true);
    let bid = &recovered["session_id"];
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"session_id":bid,"room_key":key,"kind":"text","value":"Saved fixture"})
        )["matched"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"clear_profile","profile_id":profile})
        )["isError"],
        true
    );
    ok(
        &s,
        "browser_session",
        json!({"operation":"stop","session_id":bid,"room_key":key}),
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":restore["label"]}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_session",
            json!({"operation":"clear_profile","profile_id":profile})
        )["cleared"],
        true
    );
    ok(
        &s,
        "browser_session",
        json!({"operation":"start","profile_id":profile}),
    );
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert_eq!(
        ok(
            &s,
            "browser_wait",
            json!({"kind":"text","value":"Empty saved"})
        )["matched"],
        true
    );
    ok(&s, "browser_session", json!({"operation":"stop"}));
    println!(
        "Explicit task-scoped URL restore and idle profile clear preserve authorization and reset local storage."
    );
    assert_eq!(
        ok(
            &s,
            "browser_session",
            json!({"operation":"delete_profile","profile_id":profile})
        )["deleted"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"start","profile_id":profile})
        )["isError"],
        true
    );
    println!(
        "Saved profile restored across grants; active deletion denied and closed profile deleted."
    );
    let task = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Task browser fixture"}),
    );
    let key = task["room_key"].as_str().unwrap();
    let task_id = task["id"].as_str().unwrap();
    let bound = ok(
        &s,
        "browser_session",
        json!({"operation":"start","room_key":key,"task_id":task_id}),
    );
    assert_eq!(bound["task_owned"], true);
    let bound_id = bound["session_id"].as_str().unwrap();
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"status","session_id":bound_id})
        )["isError"],
        true
    );
    assert_eq!(
        ok(&s, "browser_session", json!({"operation":"list"}))["sessions"],
        json!([])
    );
    assert_eq!(
        ok(
            &s,
            "browser_session",
            json!({"operation":"list","room_key":key})
        )["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        ok(
            &s,
            "browser_session",
            json!({"operation":"status","session_id":bound_id,"room_key":key})
        )["active_processes"]
            .as_u64()
            .unwrap()
            > 0
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"final_review","room_key":key,"id":task_id,"revision":0,"review_status":"pass","summary":"Browser fixture verified","evidence":["owned browser active"]}),
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"complete","room_key":key,"id":task_id,"revision":1}),
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let result = tool(&s, "browser_session", json!({"operation":"status"}));
        if result["isError"] != true {
            let v: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            if v["active_processes"] == 0 {
                break;
            }
        }
        assert!(
            std::time::Instant::now() < until,
            "Task-owned browser failed to close"
        );
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":task["label"]}),
    );
    println!("Task-owned browser authorization and automatic close after final review passed.");
    ok(&s, "browser_session", json!({"operation":"start"}));
    ok(
        &s,
        "browser_navigate",
        json!({"url":format!("http://{addr}/")}),
    );
    assert!(
        ok(&s, "browser_session", json!({"operation":"status"}))["active_processes"]
            .as_u64()
            .unwrap()
            > 0
    );
    s.shutdown().unwrap();
    assert!(!s.is_running());
    println!("Shutdown with an active owned Chromium session confirmed.");
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "Real headless MCP navigation, accessibility, click, typing, screenshot, tabs, stale observation and revocation passed."
    );
}
#[cfg(not(windows))]
fn main() {}
