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
    let root = std::env::temp_dir().join(format!("locmcp-desktop-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("private_desktop_fixture.exe");
    assert!(exe.is_file());
    assert_eq!(
        tool(&s, "agent_app", json!({"operation":"start_background"}))["isError"],
        true
    );
    s.approve_app_local(&exe).unwrap();
    let started = ok(&s, "agent_app", json!({"operation":"start_background"}));
    assert_eq!(started["background"], true);
    let mut found = false;
    for _ in 0..50 {
        let v = ok(&s, "agent_app", json!({"operation":"windows"}));
        if v["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "locMCP private desktop fixture")
        {
            found = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(found, "Private desktop fixture did not appear");
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title = "locMCP private desktop fixture\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    assert!(
        unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) }.is_null(),
        "Fixture appeared on user's desktop"
    );
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"screenshot","window_title":"locMCP private desktop fixture","session_id":started["session_id"]})
        )["isError"],
        true
    );
    let snapshot = ok(
        &s,
        "agent_app",
        json!({"operation":"snapshot","window_title":"locMCP private desktop fixture","session_id":started["session_id"]}),
    );
    let button = snapshot["snapshot"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| {
            n["name"] == "Fixture invoke"
                && n["actions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == "invoke"))
        })
        .expect("Native invoke control")
        .clone();
    let action = json!({"operation":"action","session_id":started["session_id"],"reference":button["reference"],"action":"invoke"});
    ok(&s, "agent_app", action.clone());
    assert_eq!(tool(&s, "agent_app", action)["isError"], true);
    let mut invoked = false;
    for _ in 0..20 {
        let v = ok(
            &s,
            "agent_app",
            json!({"operation":"snapshot","window_title":"locMCP private desktop fixture","session_id":started["session_id"]}),
        );
        if v["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoked")
        {
            invoked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(invoked, "Background UIA invoke not observed");
    println!("Private desktop semantic UIA snapshot, invoke and stale action rejection passed.");
    let second = ok(&s, "agent_app", json!({"operation":"start_background"}));
    assert_ne!(started["session_id"], second["session_id"]);
    assert_eq!(
        ok(&s, "agent_app", json!({"operation":"list"}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        tool(&s, "agent_app", json!({"operation":"windows"}))["isError"],
        true
    );
    let mut found2 = false;
    for _ in 0..50 {
        let v = ok(
            &s,
            "agent_app",
            json!({"operation":"windows","session_id":second["session_id"]}),
        );
        if v["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "locMCP private desktop fixture")
        {
            found2 = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(found2);
    let tree = ok(
        &s,
        "agent_app",
        json!({"operation":"snapshot","window_title":"locMCP private desktop fixture","session_id":second["session_id"]}),
    );
    let nodes = tree["snapshot"]["nodes"].as_array().unwrap();
    let steps = nodes
        .iter()
        .filter(|n| {
            matches!(
                n["name"].as_str(),
                Some("Fixture invoke" | "Fixture second")
            )
        })
        .map(|n| json!({"reference":n["reference"],"action":"invoke"}))
        .collect::<Vec<_>>();
    assert_eq!(steps.len(), 2);
    let result = ok(
        &s,
        "agent_app",
        json!({"operation":"batch","session_id":second["session_id"],"steps":steps}),
    );
    assert_eq!(result["completed"], 2, "{result}");
    assert_eq!(result["complete"], true);
    let tree = ok(
        &s,
        "agent_app",
        json!({"operation":"snapshot","window_title":"locMCP private desktop fixture","session_id":second["session_id"]}),
    );
    assert!(
        tree["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture second invoked")
    );
    println!("Background two-step semantic batch verified.");
    ok(
        &s,
        "agent_app",
        json!({"operation":"stop","session_id":started["session_id"]}),
    );
    assert!(
        ok(
            &s,
            "agent_app",
            json!({"operation":"status","session_id":second["session_id"]})
        )["active_processes"]
            .as_u64()
            .unwrap()
            > 0
    );
    ok(
        &s,
        "agent_app",
        json!({"operation":"stop","session_id":second["session_id"]}),
    );
    assert_eq!(
        ok(&s, "agent_app", json!({"operation":"status"}))["active_processes"],
        0
    );
    s.revoke_app();
    assert_eq!(
        tool(&s, "agent_app", json!({"operation":"start_background"}))["isError"],
        true
    );
    s.approve_app_local_with_images(&exe, true).unwrap();
    let img_app = ok(&s, "agent_app", json!({"operation":"start_background"}));
    for _ in 0..50 {
        let windows = ok(
            &s,
            "agent_app",
            json!({"operation":"windows","session_id":img_app["session_id"]}),
        );
        if windows["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "locMCP private desktop fixture")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let img = tool(
        &s,
        "agent_app",
        json!({"operation":"screenshot","window_title":"locMCP private desktop fixture","session_id":img_app["session_id"]}),
    );
    assert_eq!(img["content"][0]["mimeType"], "image/png", "{img}");
    use base64::{Engine, engine::general_purpose::STANDARD};
    let png = STANDARD
        .decode(img["content"][0]["data"].as_str().unwrap())
        .unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert!(info.width >= 300 && info.height >= 150);
    assert!(
        pixels[..info.buffer_size()]
            .as_chunks::<3>()
            .0
            .iter()
            .any(|p| p != &pixels[..3]),
        "Blank capture"
    );
    ok(
        &s,
        "agent_app",
        json!({"operation":"stop","session_id":img_app["session_id"]}),
    );
    println!("Explicit image permission, background capture and PNG decode passed.");
    drop(s);
    for _ in 0..40 {
        if std::fs::remove_dir_all(&root).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!root.exists(), "Fixture directory still locked");
    println!(
        "Private desktop process placement, owned-window enumeration, invisibility on current desktop, stop and revoke passed."
    );
}
#[cfg(not(windows))]
fn main() {}
