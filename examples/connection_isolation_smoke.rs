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
    let root = std::env::temp_dir().join(format!("locmcp-isolation-{}", uuid::Uuid::new_v4()));
    let a = root.join("a");
    let b = root.join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("fixture.txt"), "local-only fixture").unwrap();
    std::fs::write(b.join("fixture.txt"), "tunnel-only fixture").unwrap();
    let mode_a = Arc::new(Mutex::new(Mode::Full));
    let mode_b = Arc::new(Mutex::new(Mode::Read));
    let local = LocalServer::start(Workspace::open(&a).unwrap(), mode_a.clone()).unwrap();
    let remote = LocalServer::start(Workspace::open(&b).unwrap(), mode_b.clone()).unwrap();
    assert_ne!(local.token(), remote.token());
    assert_ne!(local.url, remote.url);
    let read = json!({"path":"fixture.txt"});
    assert_eq!(
        tool(&local, "workspace_read", read.clone())["content"][0]["text"],
        "local-only fixture"
    );
    assert_eq!(
        tool(&remote, "workspace_read", read.clone())["content"][0]["text"],
        "tunnel-only fixture"
    );
    fn auth_status(server: &LocalServer, token: &str) -> String {
        let addr = server
            .url
            .trim_start_matches("http://")
            .trim_end_matches("/mcp");
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
        write!(sock,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut s = String::new();
        sock.read_to_string(&mut s).unwrap();
        s.lines().next().unwrap_or("").to_owned()
    }
    assert!(auth_status(&local, remote.token()).contains("401"));
    assert!(auth_status(&remote, local.token()).contains("401"));
    assert_eq!(
        tool(
            &remote,
            "terminal_start",
            json!({"command":"Write-Output 'denied'"})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &remote,
            "workspace_create",
            json!({"path":"denied.txt","text":"denied"})
        )["isError"],
        true
    );
    let p = ok(&local, "terminal_start", json!({"operation":"echo_input"}));
    assert_eq!(
        tool(
            &remote,
            "terminal_read",
            json!({"session_id":p["session_id"]})
        )["isError"],
        true
    );
    *mode_b.lock().unwrap() = Mode::Write;
    assert_eq!(
        tool(
            &remote,
            "workspace_create",
            json!({"path":"written.txt","text":"remote-write"})
        )["content"][0]["text"],
        "File created"
    );
    assert!(b.join("written.txt").is_file());
    assert!(!a.join("written.txt").exists());
    *mode_b.lock().unwrap() = Mode::Full;
    let q = ok(&remote, "terminal_start", json!({"operation":"echo_input"}));
    assert_eq!(
        tool(
            &remote,
            "terminal_read",
            json!({"session_id":p["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &local,
            "terminal_read",
            json!({"session_id":q["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &remote,
            "terminal_start",
            json!({"command":"Write-Output 'denied cwd'","cwd":a.to_str().unwrap()})
        )["isError"],
        true
    );
    *mode_b.lock().unwrap() = Mode::Unlock;
    remote.clear_terminal_sessions();
    std::thread::sleep(Duration::from_millis(200));
    let q = ok(
        &remote,
        "terminal_start",
        json!({"command":"Write-Output 'remote-unlock-fixture'"}),
    );
    let mut seen = false;
    for _ in 0..100 {
        let v = ok(
            &remote,
            "terminal_read",
            json!({"session_id":q["session_id"]}),
        );
        if v["eof"] == true && v["exit_code"] == 0 {
            assert!(
                v["output"]
                    .as_str()
                    .unwrap()
                    .contains("remote-unlock-fixture")
            );
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(seen);
    assert_eq!(*mode_a.lock().unwrap(), Mode::Full);
    *mode_b.lock().unwrap() = Mode::Read;
    remote.clear_terminal_sessions();
    assert_eq!(
        tool(
            &remote,
            "terminal_read",
            json!({"session_id":q["session_id"]})
        )["isError"],
        true
    );
    drop(remote);
    assert_eq!(
        tool(&local, "workspace_read", read)["content"][0]["text"],
        "local-only fixture"
    );
    ok(
        &local,
        "terminal_stop",
        json!({"session_id":p["session_id"]}),
    );
    ok(
        &local,
        "terminal_close",
        json!({"session_id":p["session_id"]}),
    );
    drop(local);
    for _ in 0..40 {
        if std::fs::remove_dir_all(&root).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!root.exists());
    println!(
        "Separate endpoints, distinct bearers, cross-token denial, workspace and mode isolation, terminal session denial and independent stop passed."
    );
}
#[cfg(not(windows))]
fn main() {}
