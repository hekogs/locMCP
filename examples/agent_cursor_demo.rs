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
    use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
    let root = std::env::temp_dir().join(format!("locmcp-cursor-demo-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let s = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Full)),
    )
    .unwrap();
    let title = "locMCP private desktop fixture";
    let id = s.add_agent_local(title.into(), false, true, false).unwrap();
    let initial = ok(&s, "agent_window_info", json!({"session_id":id}));
    let mut area: RECT = unsafe { std::mem::zeroed() };
    assert_ne!(
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) },
        0
    );
    let width = initial["width"].as_i64().unwrap();
    let height = initial["height"].as_i64().unwrap();
    let x = (area.left as i64 + area.right as i64 - width) / 2;
    let y = area.top as i64 + 48;
    assert!(
        x >= area.left as i64 && x + width <= area.right as i64 && y + height <= area.bottom as i64
    );
    locmcp_core::agent_cursor::set_enabled(true);
    let tree = ok(&s, "agent_snapshot", json!({"session_id":id}));
    if let Some(button) = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
    {
        ok(
            &s,
            "agent_action",
            json!({"session_id":id,"reference":button["reference"],"action":"virtual_click"}),
        );
        std::thread::sleep(Duration::from_millis(900));
    }
    ok(
        &s,
        "agent_window_action",
        json!({"session_id":id,"operation":"drag_window","x":x,"y":y}),
    );
    for (tx, ty) in [
        (x, area.top as i64 + 48),
        (
            x + ((area.right as i64 - width - x) / 2).max(0),
            area.top as i64 + 48,
        ),
        (x, area.top as i64 + 48),
        (area.left as i64 + 48, area.top as i64 + 48),
        (x, y),
    ] {
        std::thread::sleep(Duration::from_millis(950));
        ok(
            &s,
            "agent_window_action",
            json!({"session_id":id,"operation":"drag_window","x":tx,"y":ty}),
        );
    }
    let mut moved = false;
    for _ in 0..20 {
        let info = ok(&s, "agent_window_info", json!({"session_id":id}));
        if info["x"] == x && info["y"] == y {
            moved = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(moved, "Target placement not confirmed");
    println!(
        "Demo: fixture moved from ({},{}) to upper center ({x},{y}) using agent cursor; hardware input not injected.",
        initial["x"], initial["y"]
    );
    std::thread::sleep(Duration::from_millis(1600));
    locmcp_core::agent_cursor::set_enabled(false);
    s.revoke_agent();
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(not(windows))]
fn main() {}
