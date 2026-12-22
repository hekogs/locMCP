use locmcp_core::{
    audit,
    policy::{Mode, Workspace},
    server::LocalServer,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

fn call(s: &LocalServer, method: &str, name: &str, args: Value) -> Value {
    let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
    let mut sock = std::net::TcpStream::connect(addr).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let body =
        json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"name":name,"arguments":args}})
            .to_string();
    write!(sock,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
    let mut response = String::new();
    sock.read_to_string(&mut response).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn main() {
    let root = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let logs = root.join("Logs");
    assert!(!logs.exists(), "Run only in an isolated fresh directory");
    audit::initialize().unwrap();
    let a = logs.join("audit.jsonl");
    let d = logs.join("control-panel-error.log");
    assert_eq!(fs::metadata(&a).unwrap().len(), 0);
    assert_eq!(fs::metadata(&d).unwrap().len(), 0);
    let marker = "SYNTHETIC_NEVER_LOG_761a385";
    let name = format!("{marker}.txt");
    fs::write(root.join(&name), marker).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let mut s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let token = s.token().to_owned();
    assert_eq!(
        call(&s, "tools/call", "workspace_read", json!({"path":name}))["result"]["content"][0]["text"],
        marker
    );
    assert_eq!(
        call(
            &s,
            "tools/call",
            "workspace_create",
            json!({"path":"new.txt","text":marker})
        )["result"]["isError"],
        true
    );
    assert_eq!(
        call(
            &s,
            "tools/call",
            "browser_snapshot",
            json!({"query":marker})
        )["result"]["isError"],
        true
    );
    assert_eq!(
        call(
            &s,
            "tools/call",
            "terminal_start",
            json!({"command":marker})
        )["result"]["isError"],
        true
    );
    assert_eq!(
        call(&s, "tools/call", "agent_windows", json!({}))["result"]["isError"],
        true
    );
    assert_eq!(
        call(
            &s,
            "tools/call",
            "artifact_manage",
            json!({"operation":marker})
        )["result"]["isError"],
        true
    );
    assert_eq!(
        call(&s, "tools/call", "task_manage", json!({"operation":marker}))["result"]["isError"],
        true
    );
    let _ = call(&s, "tools/call", marker, json!({"secret":marker}));
    assert_eq!(
        call(
            &s,
            "tools/call",
            "workspace_read",
            json!({"path":"Logs/audit.jsonl"})
        )["result"]["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Unlock;
    assert_eq!(
        call(
            &s,
            "tools/call",
            "workspace_read",
            json!({"path":"LOGS/audit.jsonl"})
        )["result"]["isError"],
        true
    );
    s.shutdown().unwrap();
    let raw_a = fs::read_to_string(a).unwrap();
    let raw_d = fs::read_to_string(d).unwrap();
    for raw in [&raw_a, &raw_d] {
        assert!(!raw.contains(marker));
        assert!(!raw.contains(&token));
        assert!(!raw.contains("arguments"));
    }
    let events: Vec<Value> = raw_a
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let failures: Vec<Value> = raw_d
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        events
            .iter()
            .any(|v| v["operation"] == "workspace_read" && v["stage"] == "success")
    );
    assert!(
        events
            .iter()
            .any(|v| v["operation"] == "unknown_tool" && v["stage"] == "denied_or_error")
    );
    for source in [
        "Files", "Browser", "Terminal", "Desktop", "Artifact", "Task", "Gateway",
    ] {
        assert!(
            failures.iter().any(|v| v["source"] == source
                && events
                    .iter()
                    .any(|a| a["event_id"] == v["event_id"] && a["stage"] == "denied_or_error")),
            "missing correlated source {source}"
        );
    }
    println!(
        "PASS: {} audit records, {} correlated diagnostics, 7 sources, both files created, synthetic argument/token absent, native Logs reads denied in Read and Unlock.",
        events.len(),
        failures.len()
    );
}
