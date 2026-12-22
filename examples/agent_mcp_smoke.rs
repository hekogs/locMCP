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
    };
    fn call(s: &LocalServer, method: &str, params: Value) -> Value {
        let address = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(12)))
            .unwrap();
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
        write!(socket,"POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        serde_json::from_str(reply.split_once("\r\n\r\n").unwrap().1).unwrap()
    }
    fn tool(s: &LocalServer, name: &str, args: Value) -> Value {
        call(s, "tools/call", json!({"name":name,"arguments":args}))["result"].clone()
    }
    let root = std::env::temp_dir().join(format!("locmcp-fixture-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    assert_eq!(tool(&s, "agent_snapshot", json!({}))["isError"], true);
    assert_eq!(
        tool(&s, "agent_app", json!({"operation":"start"}))["isError"],
        true
    );
    assert_eq!(tool(&s, "agent_clipboard_read", json!({}))["isError"], true);
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("owned_app_fixture.exe");
    s.approve_app_local(&exe).unwrap();
    assert_ne!(
        tool(&s, "agent_app", json!({"operation":"start"}))["isError"],
        true
    );
    let status = tool(&s, "agent_app", json!({"operation":"status"}));
    let status: Value =
        serde_json::from_str(status["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(status["active_processes"].as_u64().unwrap() > 0);
    assert_ne!(
        tool(&s, "agent_app", json!({"operation":"stop"}))["isError"],
        true
    );
    let status = tool(&s, "agent_app", json!({"operation":"status"}));
    let status: Value =
        serde_json::from_str(status["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["active_processes"], 0);
    s.revoke_app();
    assert_eq!(
        tool(&s, "agent_app", json!({"operation":"start"}))["isError"],
        true
    );
    println!("Locally approved application start/status/stop/revoke passed.");
    let terminal = tool(&s, "terminal_run", json!({"operation":"version"}));
    let version: Value =
        serde_json::from_str(terminal["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(version["exit_code"], 0);
    assert_eq!(
        tool(&s, "terminal_run", json!({"operation":"Get-Process"}))["isError"],
        true
    );
    s.grant_agent_local("locMCP action fixture 6852".into())
        .unwrap();
    let first = s.agent_sessions()[0].0.clone();
    let second = s
        .add_agent_local("locMCP second fixture 6852".into(), false, false, false)
        .unwrap();
    assert_ne!(first, second);
    let sessions = tool(&s, "agent_sessions", json!({}));
    let sessions: Value =
        serde_json::from_str(sessions["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(tool(&s, "agent_snapshot", json!({}))["isError"], true);
    let snap = tool(&s, "agent_snapshot", json!({"session_id":first}));
    let tree: Value = serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
    let get_ref = |name: &str| {
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == name)
            .unwrap()["reference"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let check = get_ref("Fixture check");
    let edit = get_ref("Fixture edit");
    let other = tool(&s, "agent_snapshot", json!({"session_id":second}));
    assert_ne!(other["isError"], true);
    assert_eq!(
        tool(
            &s,
            "agent_action",
            json!({"session_id":second,"reference":check,"action":"check","state":true})
        )["isError"],
        true
    );
    let args = json!({"session_id":first,"steps":[{"reference":check,"action":"check","state":true},{"reference":edit,"action":"set_value","value":"batch fixture"}]});
    let result = tool(&s, "agent_action_batch", args.clone());
    let result: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["complete"], true, "{result}");
    assert_eq!(result["completed"], 2);
    assert_eq!(tool(&s, "agent_action_batch", args)["isError"], true);
    let snap = tool(&s, "agent_snapshot", json!({"session_id":first}));
    let tree: Value = serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture checked")
    );
    assert!(
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture text: batch fixture")
    );
    let edit = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture edit")
        .unwrap()["reference"]
        .as_str()
        .unwrap();
    assert_ne!(
        tool(
            &s,
            "agent_action",
            json!({"session_id":first,"reference":edit,"action":"set_value","value":""})
        )["isError"],
        true
    );
    s.revoke_agent_session(&second);
    assert_eq!(
        tool(&s, "agent_snapshot", json!({"session_id":second}))["isError"],
        true
    );
    assert_ne!(
        tool(&s, "agent_snapshot", json!({"session_id":first}))["isError"],
        true
    );
    println!(
        "Two independent window sessions, cross-session reference denial, individual revocation and semantic batch passed."
    );
    let list = call(&s, "tools/list", json!({}));
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "agent_action")
    );
    assert_eq!(tool(&s, "agent_screenshot", json!({}))["isError"], true);
    assert_eq!(tool(&s, "agent_clipboard_read", json!({}))["isError"], true);
    assert_eq!(
        tool(&s, "agent_clipboard_write", json!({"text":"fixture"}))["isError"],
        true
    );
    assert_eq!(
        tool(&s, "agent_window_action", json!({"operation":"minimize"}))["isError"],
        true
    );
    let found = tool(&s, "agent_find", json!({"query":"fixture invoke"}));
    let found: Value = serde_json::from_str(found["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        found["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoke")
    );
    let batch = tool(
        &s,
        "agent_inspect_batch",
        json!({"operations":["window","monitors","snapshot"]}),
    );
    let batch: Value = serde_json::from_str(batch["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(batch["results"].as_array().unwrap().len(), 3);
    let trace = tool(&s, "agent_trace", json!({}));
    let trace: Value = serde_json::from_str(trace["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        trace["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["tool"] == "agent_find")
    );
    assert!(!trace.to_string().contains("fixture invoke"));
    let snap = tool(&s, "agent_snapshot", json!({}));
    let tree: Value = serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
    let reference = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
        .unwrap()["reference"]
        .as_str()
        .unwrap();
    assert!(tree["nodes"].as_array().unwrap().iter().any(|n| {
        n["name"] == "Fixture invoke"
            && n["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a == "click")
    }));
    assert!(!tree["nodes"].as_array().unwrap().iter().any(|n| {
        n["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "double_click" || a == "press_key" || a == "drag_to")
    }));
    let args = json!({"reference":reference,"action":"invoke"});
    assert_ne!(tool(&s, "agent_action", args.clone())["isError"], true);
    assert_eq!(tool(&s, "agent_action", args)["isError"], true);
    std::thread::sleep(std::time::Duration::from_millis(200));
    let snap = tool(&s, "agent_snapshot", json!({}));
    let tree: Value = serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoked")
    );
    s.revoke_agent();
    assert_eq!(tool(&s, "agent_snapshot", json!({}))["isError"], true);
    s.grant_agent_local_with_images("locMCP action fixture 6852".into(), true)
        .unwrap();
    let list = call(&s, "tools/list", json!({}));
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "agent_screenshot")
    );
    let shot = tool(&s, "agent_screenshot", json!({}));
    assert_eq!(shot["content"][0]["type"], "image");
    assert_eq!(shot["content"][0]["mimeType"], "image/png");
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = STANDARD
        .decode(shot["content"][0]["data"].as_str().unwrap())
        .unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert!(info.width > 0 && info.height > 0);
    s.revoke_agent();
    assert_eq!(tool(&s, "agent_screenshot", json!({}))["isError"], true);
    println!("MCP PNG screenshot and consent tests passed.");
    s.grant_agent_local_with_options("locMCP action fixture 6852".into(), false, true)
        .unwrap();
    fn fresh(s: &LocalServer, label: &str, action: &str) -> String {
        let snap = tool(s, "agent_snapshot", json!({}));
        let tree: Value =
            serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| {
                n["name"] == label && n["actions"].as_array().unwrap().iter().any(|a| a == action)
            })
            .unwrap_or_else(|| panic!("No node for {label} {action}"))["reference"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn window(s: &LocalServer) -> Value {
        let r = tool(s, "agent_window_info", json!({}));
        serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn wait_window(s: &LocalServer, predicate: impl Fn(&Value) -> bool) {
        for _ in 0..30 {
            if predicate(&window(s)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("Window did not reach requested state: {}", window(s));
    }
    assert_ne!(
        tool(
            &s,
            "agent_window_action",
            json!({"operation":"resize","width":420,"height":300})
        )["isError"],
        true
    );
    wait_window(&s, |v| v["width"] == 420 && v["height"] == 300);
    let initial = window(&s);
    let x = initial["x"].as_i64().unwrap() + 15;
    let y = initial["y"].as_i64().unwrap() + 15;
    assert_ne!(
        tool(
            &s,
            "agent_window_action",
            json!({"operation":"move","x":x,"y":y})
        )["isError"],
        true
    );
    wait_window(&s, |v| v["x"] == x && v["y"] == y);
    assert_ne!(
        tool(&s, "agent_window_action", json!({"operation":"minimize"}))["isError"],
        true
    );
    wait_window(&s, |v| v["minimized"] == true);
    assert_ne!(
        tool(&s, "agent_window_action", json!({"operation":"restore"}))["isError"],
        true
    );
    wait_window(&s, |v| v["minimized"] == false);
    assert_ne!(
        tool(&s, "agent_window_action", json!({"operation":"maximize"}))["isError"],
        true
    );
    wait_window(&s, |v| v["maximized"] == true);
    assert_ne!(
        tool(&s, "agent_window_action", json!({"operation":"restore"}))["isError"],
        true
    );
    wait_window(&s, |v| v["maximized"] == false);
    println!("MCP find, monitor list, inspection batch, trace and window geometry/state passed.");
    let focus = tool(&s, "agent_window_action", json!({"operation":"focus"}));
    println!("Focus request: {}", focus["isError"] != true);
    std::thread::sleep(std::time::Duration::from_millis(250));
    let reference = fresh(&s, "Fixture edit", "click");
    let click = tool(
        &s,
        "agent_action",
        json!({"reference":reference,"action":"click"}),
    );
    if click["isError"] == true {
        println!(
            "Foreground fixture input not verified: {}",
            click["content"][0]["text"]
        );
    } else {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let reference = fresh(&s, "Fixture edit", "type_text");
        let typed = tool(
            &s,
            "agent_action",
            json!({"reference":reference,"action":"type_text","value":"mouse-keyboard"}),
        );
        assert_ne!(typed["isError"], true, "{typed}");
        std::thread::sleep(std::time::Duration::from_millis(150));
        let reference = fresh(&s, "Fixture edit", "press_key");
        let pressed = tool(
            &s,
            "agent_action",
            json!({"reference":reference,"action":"press_key","value":"Backspace"}),
        );
        assert_ne!(pressed["isError"], true, "{pressed}");
        std::thread::sleep(std::time::Duration::from_millis(150));
        let snap = tool(&s, "agent_snapshot", json!({}));
        let tree: Value =
            serde_json::from_str(snap["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(
            tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["name"] == "Fixture text: mouse-keyboar")
        );
        println!("MCP physical click, Unicode typing and Backspace passed.");
    }
    s.revoke_agent();
    *mode.lock().unwrap() = Mode::Read;
    assert_eq!(
        tool(&s, "terminal_run", json!({"operation":"version"}))["isError"],
        true
    );
    assert!(
        s.grant_agent_local("locMCP action fixture 6852".into())
            .is_err()
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "MCP agent integration passed: grant, discovery, snapshot, invoke, stale reference, revoke, Read denial."
    );
}
#[cfg(not(windows))]
fn main() {}
