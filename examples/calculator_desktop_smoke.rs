#[cfg(windows)]
fn main() {
    use locmcp_core::{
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
    let exe = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("Calculator executable path"),
    );
    s.approve_app_local(&exe).unwrap();
    let task = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Calculator desktop smoke"}),
    );
    let key = task["room_key"].as_str().unwrap();
    let tid = task["id"].as_str().unwrap();
    s.set_bound_desktops(std::slice::from_ref(target)).unwrap();
    let a = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"create","kind":"application","room_key":key,"task_id":tid,"desktop_id":target}),
    );
    let aid = &a["lease_id"];
    let v = tool(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":aid,"room_key":key}),
    );
    let success = v["isError"] != true;
    if success {
        let app: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        let w = ok(
            &s,
            "agent_app",
            json!({"operation":"windows","session_id":app["session_id"],"room_key":key}),
        );
        println!("Calculator owned window(s), verified desktop GUID: {w}");
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"stop","room_key":key,"lease_id":aid}),
        );
    } else {
        println!("Calculator launch rejected: {v}");
    }
    released(&s, key, aid);
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":task["label"]}),
    );
    second.shutdown().unwrap();
    s.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert!(
        success,
        "Calculator not supported by owned executable launch"
    );
}
#[cfg(not(windows))]
fn main() {}
