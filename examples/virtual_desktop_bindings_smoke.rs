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
        time::Duration,
    };
    fn call(s: &LocalServer) -> Value {
        let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"agent_desktop_bindings","arguments":{}}}).to_string();
        write!(sock,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
        let mut response = String::new();
        sock.read_to_string(&mut response).unwrap();
        serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap()["result"]
            .clone()
    }
    let actual = virtual_desktops::discover().expect("Explorer inventory");
    assert!(!actual.is_empty());
    assert_eq!(actual[0].number, 1);
    assert!(virtual_desktops::update_binding(&[], &actual, &actual[0].id, true).is_err());
    println!(
        "Actual Explorer inventory: {} desktop(s), first reserved",
        actual.len()
    );
    let root = std::env::temp_dir().join(format!("locmcp-bindings-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let mut s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let absent = uuid::Uuid::new_v4().to_string();
    s.set_bound_desktops(std::slice::from_ref(&absent)).unwrap();
    assert_eq!(call(&s)["isError"], true);
    *mode.lock().unwrap() = Mode::Full;
    let read = || {
        let v = call(&s);
        assert_ne!(v["isError"], true, "{v}");
        serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let result = read();
    assert_eq!(result["inventory_available"], true);
    assert_eq!(result["bindings"][0]["id"], absent);
    assert_eq!(result["bindings"][0]["available"], false);
    assert_eq!(result["bindings"][0]["control_enabled"], false);
    s.set_bound_desktops(&[]).unwrap();
    assert_eq!(read()["bindings"], json!([]));
    s.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "Authenticated binding inventory, Read denial, missing desktop state and live unbinding passed."
    );
}
#[cfg(not(windows))]
fn main() {}
