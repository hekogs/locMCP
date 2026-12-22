#[cfg(windows)]
fn main() {
    use locmcp_core::{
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
    use std::process::{Child, Command};
    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = std::env::temp_dir().join(format!("locmcp-mode-desktop-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("private_desktop_fixture.exe");
    let title = "locMCP private desktop fixture";
    assert!(
        !locmcp_core::desktop::windows()
            .iter()
            .any(|w| w.title == title),
        "Close previous test fixture first"
    );
    let mode = Arc::new(Mutex::new(Mode::Read));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    assert!(server.enable_mode_desktop().is_err());
    assert_eq!(tool(&server, "agent_windows", json!({}))["isError"], true);
    assert_eq!(
        tool(
            &server,
            "terminal_elevated_start",
            json!({"command":"Write-Output 'not run'"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Full;
    server.enable_mode_desktop().unwrap();
    assert_eq!(
        ok(&server, "agent_app", json!({"operation":"list"}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        tool(
            &server,
            "agent_app",
            json!({"operation":"start_background","path":exe})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &server,
            "terminal_elevated_start",
            json!({"command":"Write-Output 'not run'"})
        )["isError"],
        true
    );
    let fixture = Fixture(Command::new(&exe).spawn().unwrap());
    let mut found = false;
    for _ in 0..60 {
        if ok(&server, "agent_windows", json!({}))["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == title)
        {
            found = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(found, "Fixture window missing");
    let session = ok(&server, "agent_open", json!({"title":title}));
    let id = session["session_id"].clone();
    assert_eq!(session["screenshots"], true);
    assert_eq!(session["foreground_input"], true);
    assert_eq!(session["clipboard"], false);
    assert_eq!(
        ok(&server, "agent_open", json!({"title":title}))["session_id"],
        id
    );
    let tree = ok(&server, "agent_snapshot", json!({"session_id":id}));
    let node = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
        .unwrap();
    ok(
        &server,
        "agent_action",
        json!({"session_id":id,"reference":node["reference"],"action":"virtual_click"}),
    );
    let image = tool(&server, "agent_screenshot", json!({"session_id":id}));
    assert_eq!(image["content"][0]["mimeType"], "image/png", "{image}");
    let mut clicked = false;
    for _ in 0..20 {
        if ok(&server, "agent_snapshot", json!({"session_id":id}))["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoked")
        {
            clicked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(clicked);
    assert_eq!(
        tool(&server, "agent_clipboard_read", json!({"session_id":id}))["isError"],
        true
    );
    ok(&server, "agent_close", json!({"session_id":id}));
    assert_eq!(
        tool(&server, "agent_snapshot", json!({"session_id":id}))["isError"],
        true
    );
    let second = ok(&server, "agent_open", json!({"title":title}));
    *mode.lock().unwrap() = Mode::Read;
    server.revoke_agent();
    server.revoke_app();
    server.revoke_browser();
    server.clear_terminal_sessions();
    assert_eq!(
        tool(
            &server,
            "agent_snapshot",
            json!({"session_id":second["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        tool(&server, "agent_open", json!({"title":title}))["isError"],
        true
    );
    drop(fixture);
    *mode.lock().unwrap() = Mode::Unlock;
    server.enable_mode_desktop().unwrap();
    assert_eq!(
        tool(
            &server,
            "terminal_elevation_request",
            json!({"command":"Write-Output 'not run'"})
        )["isError"],
        true
    );
    assert_eq!(
        tool(&server, "terminal_elevated_start", json!({"command":""}))["isError"],
        true
    );
    let app = ok(
        &server,
        "agent_app",
        json!({"operation":"start_background","path":exe}),
    );
    let id = app["session_id"].clone();
    let mut owned = false;
    for _ in 0..60 {
        if ok(
            &server,
            "agent_app",
            json!({"operation":"windows","session_id":id}),
        )["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == title)
        {
            owned = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(owned);
    ok(
        &server,
        "agent_app",
        json!({"operation":"stop","session_id":id}),
    );
    let terminal = ok(
        &server,
        "terminal_start",
        json!({"shell":"cmd","pty":true,"interactive":true}),
    );
    assert!(terminal["expires_in_seconds"].is_null());
    ok(
        &server,
        "terminal_stop",
        json!({"session_id":terminal["session_id"]}),
    );
    ok(
        &server,
        "terminal_close",
        json!({"session_id":terminal["session_id"]}),
    );
    drop(server);
    for _ in 0..40 {
        if std::fs::remove_dir_all(&root).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!root.exists());
    println!(
        "Mode-scoped desktop: Read denied; Full discovery, virtual click, PNG, close and downgrade; Unlock dynamic owned background launch; no fixed terminal expiry; elevation denied/invalid input only. Passed."
    );
}
#[cfg(not(windows))]
fn main() {}
