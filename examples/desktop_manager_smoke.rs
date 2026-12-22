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
        time::{Duration, Instant},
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
    fn ok(s: &LocalServer, name: &str, args: Value) -> Value {
        let v = tool(s, name, args);
        assert_ne!(v["isError"], true, "{name}: {v}");
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn released(s: &LocalServer, key: &str, id: &Value) {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let v = ok(
                s,
                "agent_desktop_manage",
                json!({"operation":"status","room_key":key,"lease_id":id}),
            );
            if v["state"] == "released" {
                break;
            }
            assert!(Instant::now() < until, "Lease not released: {v}");
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    let root = std::env::temp_dir().join(format!("locmcp-manager-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let mut s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let mut second = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("private_desktop_fixture.exe");
    let edge = browser::discover()
        .into_iter()
        .find(|b| {
            b.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .eq_ignore_ascii_case("msedge.exe")
        })
        .expect("Edge installed");
    s.approve_app_local(&exe).unwrap();
    s.approve_browser_local(&edge.path).unwrap();
    let task = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Desktop manager fixture"}),
    );
    let key = task["room_key"].as_str().unwrap();
    let tid = task["id"].as_str().unwrap();
    let other = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Other room"}),
    );
    let otherkey = other["room_key"].as_str().unwrap();
    let a = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"create","kind":"application","room_key":key,"task_id":tid}),
    );
    let b = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"create","kind":"browser","room_key":key,"task_id":tid}),
    );
    let aid = &a["lease_id"];
    let bid = &b["lease_id"];
    assert_eq!(a["state"], "reserved");
    assert_eq!(
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"list","room_key":otherkey})
        )["leases"],
        json!([])
    );
    assert_eq!(
        ok(
            &second,
            "agent_desktop_manage",
            json!({"operation":"list","room_key":key})
        )["leases"],
        json!([])
    );
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"start_background","lease_id":aid,"room_key":otherkey})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"start_background","lease_id":bid,"room_key":key})
        )["isError"],
        true
    );
    let app = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":aid,"room_key":key}),
    );
    assert_eq!(app["lease_id"], *aid);
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"start_background","lease_id":aid,"room_key":key})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"status","session_id":app["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        ok(&s, "agent_app", json!({"operation":"list"}))["sessions"],
        json!([])
    );
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let w = ok(
            &s,
            "agent_app",
            json!({"operation":"windows","session_id":app["session_id"],"room_key":key}),
        );
        if w["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "locMCP private desktop fixture")
        {
            break;
        }
        assert!(Instant::now() < until, "Owned window absent");
        std::thread::sleep(Duration::from_millis(100));
    }
    let title = "locMCP private desktop fixture\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    assert!(
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(
                std::ptr::null(),
                title.as_ptr(),
            )
        }
        .is_null()
    );
    let snap = ok(
        &s,
        "agent_app",
        json!({"operation":"snapshot","session_id":app["session_id"],"window_title":"locMCP private desktop fixture","room_key":key}),
    );
    let button = snap["snapshot"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
        .unwrap();
    ok(
        &s,
        "agent_app",
        json!({"operation":"action","session_id":app["session_id"],"reference":button["reference"],"action":"invoke","room_key":key}),
    );
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"start","lease_id":bid,"room_key":key})
        )["isError"],
        true
    );
    let browser = ok(
        &s,
        "browser_session",
        json!({"operation":"start","headless":false,"lease_id":bid,"room_key":key}),
    );
    assert_eq!(browser["lease_id"], *bid);
    assert_eq!(browser["headless"], false);
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"status","session_id":browser["session_id"]})
        )["isError"],
        true
    );
    let status = ok(
        &s,
        "browser_session",
        json!({"operation":"status","session_id":browser["session_id"],"room_key":key}),
    );
    assert!(status["active_processes"].as_u64().unwrap() > 0);
    assert_eq!(status["visible_windows"], 0);
    let stop = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"stop","room_key":key,"lease_id":aid}),
    );
    assert!(matches!(
        stop["state"].as_str(),
        Some("stopping" | "released")
    ));
    released(&s, key, aid);
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"status","session_id":app["session_id"],"room_key":key})
        )["isError"],
        true
    );
    assert_eq!(
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"status","room_key":key,"lease_id":bid})
        )["state"],
        "occupied"
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"final_review","room_key":key,"id":tid,"revision":0,"review_status":"pass","summary":"Fixture verified","evidence":["Owned desktop app and browser"]}),
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"complete","room_key":key,"id":tid,"revision":1}),
    );
    released(&s, key, bid);
    assert_eq!(
        ok(&s, "browser_session", json!({"operation":"status"}))["active_processes"],
        0
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":task["label"]}),
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":otherkey,"label":other["label"]}),
    );
    second.shutdown().unwrap();
    s.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "Desktop manager: endpoint and room isolation, one-shot typed leases, native private app UIA, private CDP browser, explicit stop and task completion cleanup passed."
    );
}
#[cfg(not(windows))]
fn main() {}
