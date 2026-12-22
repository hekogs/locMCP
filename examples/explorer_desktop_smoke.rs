#[cfg(windows)]
fn main() {
    use locmcp_core::{
        browser,
        policy::{Mode, Workspace},
        server::LocalServer,
        virtual_desktops,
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
                assert_eq!(v["hud_ready"], false);
                assert_eq!(v["hud_visible"], false);
                break;
            }
            assert!(Instant::now() < until, "Lease not released: {v}");
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    let ds = virtual_desktops::discover().unwrap();
    let d = ds
        .iter()
        .find(|d| d.number == 2)
        .expect("Create desktop 2 before running this test");
    let target = &d.id;
    let root = std::env::temp_dir().join(format!("locmcp-explorer-{}", uuid::Uuid::new_v4()));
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
        json!({"operation":"create","title":"Explorer desktop smoke"}),
    );
    let key = task["room_key"].as_str().unwrap();
    let tid = task["id"].as_str().unwrap();
    let reserve = |kind: &str| json!({"operation":"create","kind":kind,"room_key":key,"task_id":tid,"desktop_id":target});
    assert_eq!(
        tool(&s, "agent_desktop_manage", reserve("application"))["isError"],
        true
    );
    s.set_bound_desktops(std::slice::from_ref(target)).unwrap();
    second
        .set_bound_desktops(std::slice::from_ref(target))
        .unwrap();
    let a = ok(&s, "agent_desktop_manage", reserve("application"));
    assert_eq!(a["desktop_id"], *target);
    assert_eq!(a["desktop_type"], "explorer_virtual");
    assert_eq!(a["hud_ready"], true);
    println!(
        "HUD layered-window rendering and worker heartbeat confirmed; hud_visible={}",
        a["hud_visible"]
    );
    let aid = &a["lease_id"];
    assert_eq!(
        tool(&second, "agent_desktop_manage", reserve("browser"))["isError"],
        true
    );
    let app = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":aid,"room_key":key}),
    );
    assert_eq!(app["desktop_id"], *target);
    let w = ok(
        &s,
        "agent_app",
        json!({"operation":"windows","session_id":app["session_id"],"room_key":key}),
    );
    assert!(
        w["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["title"] == "locMCP private desktop fixture")
    );
    println!("Real Win32 application moved to desktop 2 and COM GUID verified.");
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let snap = ok(
            &s,
            "agent_app",
            json!({"operation":"snapshot","session_id":app["session_id"],"window_title":"locMCP private desktop fixture","room_key":key}),
        );
        if let Some(button) = snap["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "Fixture invoke")
        {
            let reference = button["reference"].clone();
            let args = json!({"operation":"action","session_id":app["session_id"],"reference":reference,"action":"invoke","room_key":key});
            let action = ok(&s, "agent_app", args.clone());
            assert_eq!(action["transport"], "uia_invoke");
            assert_eq!(
                tool(&s, "agent_app", args)["isError"],
                true,
                "Observation must be single-use"
            );
            let snap = ok(
                &s,
                "agent_app",
                json!({"operation":"snapshot","session_id":app["session_id"],"window_title":"locMCP private desktop fixture","room_key":key}),
            );
            assert!(
                snap["snapshot"]["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|n| n["name"] == "Fixture invoked")
            );
            println!("Background semantic UIA invoke passed.");
            break;
        }
        assert!(
            Instant::now() < until,
            "Inactive desktop child controls missing"
        );
        std::thread::sleep(Duration::from_millis(150));
    }
    ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"stop","room_key":key,"lease_id":aid}),
    );
    released(&s, key, aid);
    let b = ok(&s, "agent_desktop_manage", reserve("browser"));
    let bid = &b["lease_id"];
    let browser = ok(
        &s,
        "browser_session",
        json!({"operation":"start","headless":false,"lease_id":bid,"room_key":key}),
    );
    let status = ok(
        &s,
        "browser_session",
        json!({"operation":"status","session_id":browser["session_id"],"room_key":key}),
    );
    assert_eq!(status["desktop_id"], *target);
    assert_eq!(status["headless"], false);
    assert!(status["private_windows"].as_u64().unwrap() > 0);
    let shot = tool(
        &s,
        "browser_screenshot",
        json!({"session_id":browser["session_id"],"room_key":key}),
    );
    assert_ne!(shot["isError"], true, "{shot}");
    assert_eq!(shot["content"][0]["mimeType"], "image/png");
    println!("Real headed Edge moved to desktop 2; CDP screenshot passed.");
    s.set_bound_desktops(&[]).unwrap();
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
    second.shutdown().unwrap();
    s.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    println!("Unbind cleanup, exclusive desktop reservation and cross-endpoint denial passed.");
}
#[cfg(not(windows))]
fn main() {}
