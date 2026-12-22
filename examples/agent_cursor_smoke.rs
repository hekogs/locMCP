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
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        UI::WindowsAndMessaging::*,
    };
    let root = std::env::temp_dir().join(format!("locmcp-cursor-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let s = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Full)),
    )
    .unwrap();
    let title = "locMCP private desktop fixture";
    let title_w = title.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let fixture = unsafe { FindWindowW(std::ptr::null(), title_w.as_ptr()) };
    assert!(!fixture.is_null(), "Start native test fixture first");
    let pid = s.add_agent_local(title.into(), false, true, false).unwrap();
    let initial = ok(&s, "agent_window_info", json!({"session_id":pid}));
    let tree = ok(&s, "agent_snapshot", json!({"session_id":pid}));
    let node = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
        .unwrap();
    let cursor = || {
        let mut p = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    };
    let before = cursor();
    let foreground = unsafe { GetForegroundWindow() };
    locmcp_core::agent_cursor::set_enabled(true);
    ok(
        &s,
        "agent_action",
        json!({"session_id":pid,"reference":node["reference"],"action":"virtual_click"}),
    );
    let overlay_title = "locMCP agent cursor"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut overlay = std::ptr::null_mut();
    for _ in 0..50 {
        overlay = unsafe { FindWindowW(std::ptr::null(), overlay_title.as_ptr()) };
        if !overlay.is_null() && unsafe { IsWindowVisible(overlay) } != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !overlay.is_null() && unsafe { IsWindowVisible(overlay) } != 0,
        "Overlay not visible"
    );
    let style = unsafe { GetWindowLongPtrW(overlay, GWL_EXSTYLE) } as u32;
    assert_eq!(
        style & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED),
        WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED
    );
    assert_eq!(
        unsafe { GetForegroundWindow() },
        foreground,
        "Overlay changed focus"
    );
    assert_eq!(
        cursor(),
        before,
        "Hardware cursor changed; avoid moving the mouse during automated assertion"
    );
    let mut invoked = false;
    for _ in 0..20 {
        let t = ok(&s, "agent_snapshot", json!({"session_id":pid}));
        if t["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoked")
        {
            invoked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(invoked);
    println!(
        "Virtual click changed native button label; overlay visible, click-through and no activation; hardware cursor unchanged."
    );
    std::thread::sleep(Duration::from_millis(300));
    let x = initial["x"].as_i64().unwrap() + 260;
    let y = initial["y"].as_i64().unwrap() + 180;
    let before = cursor();
    let foreground = unsafe { GetForegroundWindow() };
    ok(
        &s,
        "agent_window_action",
        json!({"session_id":pid,"operation":"drag_window","x":x,"y":y}),
    );
    let mut moved = false;
    for _ in 0..20 {
        let info = ok(&s, "agent_window_info", json!({"session_id":pid}));
        if info["x"] == x && info["y"] == y {
            moved = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(moved, "Native test window not moved");
    assert_eq!(cursor(), before);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    assert!(unsafe { IsWindowVisible(overlay) } != 0);
    let mut bounds: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(overlay, &mut bounds) };
    println!(
        "Animated window move verified at ({x},{y}); cursor overlay bounds ({},{}), hardware cursor and focus unchanged.",
        bounds.left, bounds.top
    );
    std::thread::sleep(Duration::from_millis(600));
    locmcp_core::agent_cursor::set_enabled(false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        unsafe { IsWindowVisible(overlay) },
        0,
        "Disabled overlay not hidden"
    );
    s.revoke_agent();
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
    println!("Agent cursor toggle hides overlay; all live checks passed.");
}
#[cfg(not(windows))]
fn main() {}
