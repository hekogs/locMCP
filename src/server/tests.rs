use super::*;
use std::io::{Read, Write};
#[cfg(windows)]
mod agent_tools {
    include!("../agent_tools_tests.rs");
}
fn request(
    server: &LocalServer,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> (String, Value) {
    request_with_headers(server, token, method, params, None, "")
}
fn request_with_headers(
    server: &LocalServer,
    token: Option<&str>,
    method: &str,
    params: Value,
    host_override: Option<&str>,
    extra: &str,
) -> (String, Value) {
    let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
    let (address, profile) = server
        .url
        .trim_start_matches("http://")
        .split_once("/mcp")
        .unwrap();
    let mut socket = std::net::TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let host = host_override.unwrap_or(address);
    write!(socket,"POST /mcp{profile} HTTP/1.1\r\nHost: {host}\r\n{auth}{extra}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    (
        headers.to_owned(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}
#[cfg(windows)]
#[test]
fn full_mode_without_grant_denied() {
    let root = std::env::temp_dir().join(format!("locmcp-agent-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let token = Some(server.token());
    let (_, list) = request(&server, token, "tools/list", json!({}));
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "agent_action")
    );
    let (_, denied) = request(
        &server,
        token,
        "tools/call",
        json!({"name":"agent_snapshot","arguments":{}}),
    );
    assert_eq!(denied["result"]["isError"], true);
    *mode.lock().unwrap() = Mode::Read;
    assert!(server.grant_agent_local("any".into()).is_err());
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(windows)]
#[test]
fn workspace_operations_mcp_permissions() {
    let root = std::env::temp_dir().join(format!("locmcp-mcp-ops-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file.txt"), "test needle").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let token = Some(server.token());
    let call = |name: &str, args: Value| {
        request(
            &server,
            token,
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
        .1["result"]
            .clone()
    };
    let mkdir = json!({"path":"folder"});
    let mv = json!({"source":"file.txt","destination":"folder/file.txt"});
    let search = json!({"query":"needle","kind":"content"});
    let (_, list) = request(&server, token, "tools/list", json!({}));
    let names = list["result"]["tools"].as_array().unwrap();
    assert!(names.iter().any(|t| t["name"] == "workspace_search"));
    assert!(
        names
            .iter()
            .any(|t| t["name"] == "workspace_mkdir" || t["name"] == "workspace_move")
    );
    assert_eq!(call("workspace_mkdir", mkdir.clone())["isError"], true);
    assert_eq!(call("workspace_move", mv.clone())["isError"], true);
    assert!(call("workspace_search", search.clone())["isError"].is_null());
    *mode.lock().unwrap() = Mode::Full;
    let (_, list) = request(&server, token, "tools/list", json!({}));
    for name in ["workspace_mkdir", "workspace_move", "workspace_search"] {
        assert!(
            list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        );
        assert_eq!(
            audit_operation(&json!({"method":"tools/call","params":{"name":name}})),
            name
        );
    }
    assert_eq!(
        call("workspace_mkdir", mkdir)["content"][0]["text"],
        "Directory created"
    );
    assert_eq!(
        {
            let mut mv = mv;
            mv["observation_id"]=call("workspace_read",json!({"path":"file.txt"}))["structuredContent"]["observation_id"].clone();
            call("workspace_move", mv)
        }["content"][0]["text"],
        "File moved"
    );
    let res = call("workspace_search", search);
    let parsed: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["matches"][0]["path"], "folder\\file.txt");
    assert_eq!(parsed["matches"][0]["line"], 1);
    assert_eq!(
        call("workspace_mkdir", json!({"path":"../escape"}))["isError"],
        true
    );
    assert_eq!(
        call("workspace_search", json!({"query":"needle","path":"../"}))["isError"],
        true
    );
    assert_eq!(
        call(
            "workspace_move",
            json!({"source":"folder/file.txt","destination":".env"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Unlock;
    assert_eq!(
        call(
            "workspace_move",
            json!({"source":"folder/file.txt","destination":"../escape"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Read;
    assert_eq!(
        call("workspace_mkdir", json!({"path":"after-revoke"}))["isError"],
        true
    );
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn workspace_info_write_mcp_permissions() {
    let root = std::env::temp_dir().join(format!("locmcp-mcp-info-write-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "old").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let token = Some(server.token());
    let call = |name: &str, args: Value| {
        request(
            &server,
            token,
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
        .1["result"]
            .clone()
    };
    let (_, list) = request(&server, token, "tools/list", json!({}));
    let names = list["result"]["tools"].as_array().unwrap();
    assert!(names.iter().any(|t| t["name"] == "workspace_info"));
    assert!(names.iter().any(|t| t["name"] == "workspace_write"));
    let result = call("workspace_info", json!({"path":"a.txt"}));
    let info: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["size_bytes"], 3);
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"b.txt","operation":"create","text":"new"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Full;
    let (_, list) = request(&server, token, "tools/list", json!({}));
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "workspace_write")
    );
    for name in ["workspace_info", "workspace_write"] {
        assert_eq!(
            audit_operation(&json!({"method":"tools/call","params":{"name":name}})),
            name
        );
    }
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"a.txt","operation":"append","text":"!","expected":"old","observation_id":call("workspace_read",json!({"path":"a.txt"}))["structuredContent"]["observation_id"]})
        )["content"][0]["text"],
        "File appended"
    );
    assert_eq!(
        call("workspace_read", json!({"path":"a.txt"}))["content"][0]["text"],
        "old!"
    );
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"a.txt","operation":"replace","text":"bad","expected":"old"})
        )["isError"],
        true
    );
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"a.txt","operation":"replace","text":"done","expected":"old!","observation_id":call("workspace_read",json!({"path":"a.txt"}))["structuredContent"]["observation_id"]})
        )["content"][0]["text"],
        "File replaced"
    );
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"b.txt","operation":"create","text":"new"})
        )["content"][0]["text"],
        "File created"
    );
    assert_eq!(
        call("workspace_info", json!({"path":"../"}))["isError"],
        true
    );
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":".env","operation":"create","text":"fixture"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Unlock;
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":".env","operation":"create","text":"fixture"})
        )["content"][0]["text"],
        "File created"
    );
    *mode.lock().unwrap() = Mode::Read;
    assert_eq!(
        call(
            "workspace_write",
            json!({"path":"a.txt","operation":"append","text":"bad","expected":"done"})
        )["isError"],
        true
    );
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "done");
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(windows)]
#[test]
fn unified_file_scope_full_and_unlock() {
    let base = std::env::temp_dir().join(format!("locmcp-scope-{}", uuid::Uuid::new_v4()));
    let root = base.join("workspace");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(root.join("inside.txt"), "inside").unwrap();
    std::fs::write(outside.join(".env"), "synthetic needle").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let token = Some(server.token());
    let call = |name: &str, args: Value| {
        request(
            &server,
            token,
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
        .1["result"]
            .clone()
    };
    let ok = |name: &str, args: Value| {
        let res = call(name, args);
        assert_ne!(res["isError"], true, "{name}: {res}");
        res["content"][0]["text"].as_str().unwrap().to_owned()
    };
    let blocked = |name: &str, args: Value| assert_eq!(call(name, args)["isError"], true, "{name}");
    let secret = outside.join(".env");
    let folder = outside.join("new");
    let file = folder.join("file.txt");
    for m in [Mode::Read, Mode::Write, Mode::Full] {
        *mode.lock().unwrap() = m;
        for n in ["workspace_read", "workspace_info"] {
            blocked(n, json!({"path":secret}));
        }
        blocked("workspace_list", json!({"path":outside}));
        blocked(
            "workspace_search",
            json!({"path":outside,"query":"needle","kind":"content"}),
        );
        blocked("workspace_mkdir", json!({"path":folder}));
        blocked("workspace_create", json!({"path":file,"text":"x"}));
        blocked(
            "workspace_write",
            json!({"path":secret,"operation":"append","text":"x","expected":"synthetic needle"}),
        );
        blocked(
            "workspace_edit",
            json!({"path":secret,"expected":"synthetic needle","replacement":"x"}),
        );
        blocked(
            "workspace_move",
            json!({"source":"inside.txt","destination":outside.join("moved.txt")}),
        );
        assert_eq!(
            ok("workspace_read", json!({"path":root.join("inside.txt")})),
            "inside"
        );
    }
    *mode.lock().unwrap() = Mode::Unlock;
    let (_, list) = request(&server, token, "tools/list", json!({}));
    assert!(
        !list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"].as_str().unwrap().ends_with("_absolute"))
    );
    assert_eq!(
        ok("workspace_read", json!({"path":secret})),
        "synthetic needle"
    );
    assert!(ok("workspace_list", json!({"path":outside})).contains(".env"));
    assert_eq!(
        serde_json::from_str::<Value>(&ok("workspace_info", json!({"path":secret}))).unwrap()["size_bytes"],
        16
    );
    let found: Value = serde_json::from_str(&ok(
        "workspace_search",
        json!({"path":outside,"query":"needle","kind":"content"}),
    ))
    .unwrap();
    assert_eq!(found["matches"][0]["path"], secret.to_str().unwrap());
    assert_eq!(
        ok("workspace_mkdir", json!({"path":folder})),
        "Directory created"
    );
    assert_eq!(
        ok("workspace_create", json!({"path":file,"text":"old"})),
        "File created"
    );
    assert_eq!(
        ok(
            "workspace_edit",
            json!({"path":file,"expected":"old","replacement":"new"})
        ),
        "File edited"
    );
    assert_eq!(
        ok(
            "workspace_write",
            json!({"path":file,"operation":"append","text":"!","expected":"new"})
        ),
        "File appended"
    );
    assert_eq!(
        ok(
            "workspace_move",
            json!({"source":"inside.txt","destination":outside.join("moved.txt")})
        ),
        "File moved"
    );
    assert_eq!(
        ok(
            "workspace_move",
            json!({"source":file,"destination":"returned.txt"})
        ),
        "File moved"
    );
    assert_eq!(ok("workspace_read", json!({"path":"returned.txt"})), "new!");
    *mode.lock().unwrap() = Mode::Full;
    blocked("workspace_read", json!({"path":secret}));
    blocked("workspace_info", json!({"path":outside}));
    drop(server);
    std::fs::remove_dir_all(base).unwrap();
}
#[cfg(windows)]
#[test]
fn stable_catalog_registry_and_shutdown() {
    let base = std::env::temp_dir().join(format!("locmcp-lifecycle-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&base).unwrap();
    std::fs::write(base.join("artifact.zip"), b"fixture").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let mut server = LocalServer::start(Workspace::open(&base).unwrap(), mode.clone()).unwrap();
    let address = server
        .url
        .trim_start_matches("http://")
        .trim_end_matches("/mcp")
        .to_owned();
    {
        let token = Some(server.token());
        let list = || request(&server, token, "tools/list", json!({})).1["result"]["tools"].clone();
        let call = |name: &str, args: Value| {
            request(
                &server,
                token,
                "tools/call",
                json!({"name":name,"arguments":args}),
            )
            .1["result"]
                .clone()
        };
        let ok = |name: &str, args: Value| {
            let v = call(name, args);
            assert_ne!(v["isError"], true, "{name}: {v}");
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let stable = list();
        assert!(
            stable
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "terminal_start")
        );
        assert_eq!(
            call("terminal_start", json!({"command":"echo denied"}))["isError"],
            true
        );
        assert_eq!(
            call(
                "task_manage",
                json!({"operation":"create","title":"denied"})
            )["isError"],
            true
        );
        assert_eq!(ok("policy_status", json!({}))["mode"], "Read");
        *mode.lock().unwrap() = Mode::Write;
        assert_eq!(list(), stable);
        let task = ok(
            "task_manage",
            json!({"operation":"create","title":"Compile fixture"}),
        );
        let updated = ok(
            "task_manage",
            json!({"operation":"update","room_key":task["room_key"],"id":task["id"],"revision":0,"status":"running","note":"build"}),
        );
        assert_eq!(updated["revision"], 1);
        assert_eq!(
            ok("task_manage", json!({"operation":"list"}))["tasks"],
            json!([])
        );
        assert_eq!(
            call("task_manage", json!({"operation":"get","id":task["id"]}))["isError"],
            true
        );
        assert_eq!(
            call(
                "task_manage",
                json!({"operation":"update","room_key":task["room_key"],"id":task["id"],"revision":0,"status":"failed"})
            )["isError"],
            true
        );
        let artifact = ok(
            "artifact_manage",
            json!({"operation":"register","path":"artifact.zip","label":"Fixture ZIP"}),
        );
        assert_eq!(artifact["metadata"]["size_bytes"], 7);
        assert_eq!(
            call(
                "artifact_manage",
                json!({"operation":"register","path":"../escape","label":"denied"})
            )["isError"],
            true
        );
        *mode.lock().unwrap() = Mode::Full;
        server.enable_mode_desktop().unwrap();
        assert_eq!(list(), stable);
        assert_eq!(ok("policy_status", json!({}))["desktop_enabled"], true);
        let mut last = Value::Null;
        let mut first = Value::Null;
        for i in 0..130 {
            last = ok(
                "terminal_start",
                json!({"shell":"cmd","command":"echo lifecycle","temp_mode":"inherit"}),
            )["session_id"]
                .clone();
            if i == 0 {
                first = last.clone();
            }
            let mut done = false;
            for _ in 0..100 {
                let v = ok("terminal_read", json!({"session_id":last}));
                if v["exit_code"] == 0 && v["eof"] == true {
                    done = true;
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(done);
        }
        let sessions = ok("terminal_list", json!({}));
        assert_eq!(sessions["sessions"].as_array().unwrap().len(), 128);
        assert_eq!(
            call("terminal_read", json!({"session_id":first}))["isError"],
            true
        );
        assert!(
            ok("terminal_read", json!({"session_id":last}))["output"]
                .as_str()
                .unwrap()
                .contains("lifecycle")
        );
        *mode.lock().unwrap() = Mode::Unlock;
        assert_eq!(list(), stable);
        *mode.lock().unwrap() = Mode::Read;
        assert_eq!(list(), stable);
        assert_eq!(
            ok(
                "task_manage",
                json!({"operation":"get","room_key":task["room_key"],"id":task["id"]})
            )["status"],
            "running"
        );
        assert_eq!(
            call(
                "artifact_manage",
                json!({"operation":"remove","id":artifact["id"]})
            )["isError"],
            true
        );
        *mode.lock().unwrap() = Mode::Full;
        ok(
            "task_manage",
            json!({"operation":"room_remove","room_key":task["room_key"],"label":task["label"]}),
        );
        ok(
            "artifact_manage",
            json!({"operation":"remove","id":artifact["id"]}),
        );
        let _ = ok("terminal_start", json!({"operation":"echo_input"}));
    }
    server.begin_shutdown();
    let view = server.terminal_view_client();
    assert!(view.snapshot(None).is_err());
    server.shutdown().unwrap();
    assert!(!server.is_running());
    assert!(std::net::TcpStream::connect(address).is_err());
    server.shutdown().unwrap();
    assert!(base.join("artifact.zip").is_file());
    std::fs::remove_dir_all(base).unwrap();
}
#[cfg(windows)]
#[test]
fn persistent_rooms_and_artifact_chunks_mcp() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    let base = std::env::temp_dir().join(format!("locmcp-rooms-{}", uuid::Uuid::new_v4()));
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let bytes: Vec<u8> = (0..300_123).map(|i| (i % 251) as u8).collect();
    std::fs::write(base.join("fixture.bin"), &bytes).unwrap();
    std::fs::write(base.join(".env"), b"synthetic").unwrap();
    let mode = Arc::new(Mutex::new(Mode::Write));
    let make =
        |root: &std::path::Path, m| LocalServer::start(Workspace::open(root).unwrap(), m).unwrap();
    let call = |s: &LocalServer, n: &str, args: Value| {
        request(
            s,
            Some(s.token()),
            "tools/call",
            json!({"name":n,"arguments":args}),
        )
        .1["result"]
            .clone()
    };
    let ok = |s: &LocalServer, n: &str, args: Value| {
        let r = call(s, n, args);
        assert_ne!(r["isError"], true, "{r}");
        serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let mut server = make(&base, mode.clone());
    let room = ok(
        &server,
        "task_manage",
        json!({"operation":"room_create","label":"Fixture"}),
    );
    let key = room["room_key"].as_str().unwrap().to_owned();
    let room2 = ok(
        &server,
        "task_manage",
        json!({"operation":"room_create","label":"Other"}),
    );
    let key2 = room2["room_key"].as_str().unwrap().to_owned();
    let task = ok(
        &server,
        "task_manage",
        json!({"operation":"create","room_key":key,"title":"Compile"}),
    );
    let id = task["id"].clone();
    let checkpoint = ok(
        &server,
        "task_manage",
        json!({"operation":"checkpoint","room_key":key,"id":id,"revision":0,"status":"blocked","summary":"Build complete; verify archive","note":"next test"}),
    );
    assert_eq!(checkpoint["revision"], 1);
    assert_eq!(
        checkpoint["checkpoints"][0]["summary"],
        "Build complete; verify archive"
    );
    assert_eq!(
        ok(
            &server,
            "task_manage",
            json!({"operation":"list","room_key":key2})
        )["tasks"],
        json!([])
    );
    assert_eq!(
        ok(&server, "task_manage", json!({"operation":"list"}))["tasks"],
        json!([])
    );
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"get","room_key":key2,"id":id})
        )["isError"],
        true
    );
    let outside = make(&other, mode.clone());
    assert_eq!(
        call(
            &outside,
            "task_manage",
            json!({"operation":"list","room_key":key})
        )["isError"],
        true
    );
    drop(outside);
    let a = ok(
        &server,
        "artifact_manage",
        json!({"operation":"publish","path":"fixture.bin","label":"Binary","retention_seconds":604800}),
    );
    assert_eq!(a["sha256"], format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(a["size_bytes"], bytes.len());
    assert!(a["expires_unix"].as_u64().unwrap() >= unix_now() + 604790);
    assert_eq!(
        call(
            &server,
            "artifact_manage",
            json!({"operation":"publish","path":".env","label":"denied"})
        )["isError"],
        true
    );
    assert_eq!(
        call(
            &server,
            "artifact_manage",
            json!({"operation":"publish","path":"../outside","label":"denied"})
        )["isError"],
        true
    );
    std::fs::write(base.join("fixture.bin"), b"changed").unwrap();
    let link = ok(
        &server,
        "artifact_manage",
        json!({"operation":"download_link","id":a["id"]}),
    );
    fn get_download(url: &str, host: Option<&str>) -> (String, Vec<u8>) {
        let url = url.strip_prefix("http://").unwrap();
        let (addr, path) = url.split_once('/').unwrap();
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        write!(
            sock,
            "GET /{path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            host.unwrap_or(addr)
        )
        .unwrap();
        let mut data = Vec::new();
        sock.read_to_end(&mut data).unwrap();
        let end = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&data[..end]).into_owned(),
            data[end + 4..].to_vec(),
        )
    }
    let url = link["download_url"].as_str().unwrap();
    assert!(!url.contains(server.token()));
    let (head, data) = get_download(url, None);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(data, bytes);
    assert!(
        get_download(url, Some("untrusted.example"))
            .0
            .starts_with("HTTP/1.1 403")
    );
    let bad = format!("{}x", url);
    assert!(get_download(&bad, None).0.starts_with("HTTP/1.1 403"));
    let mut received = Vec::new();
    for offset in [0, 262144] {
        let c = ok(
            &server,
            "artifact_manage",
            json!({"operation":"read","id":a["id"],"offset":offset,"length":262144}),
        );
        let b = STANDARD.decode(c["data"].as_str().unwrap()).unwrap();
        assert_eq!(c["chunk_sha256"], format!("{:x}", Sha256::digest(&b)));
        received.extend(b);
        assert_eq!(c["next_offset"], received.len());
    }
    assert_eq!(received, bytes);
    assert_eq!(
        call(
            &server,
            "artifact_manage",
            json!({"operation":"read","id":a["id"],"offset":999999})
        )["isError"],
        true
    );
    assert_eq!(
        call(
            &server,
            "artifact_manage",
            json!({"operation":"read","id":a["id"],"length":262145})
        )["isError"],
        true
    );
    server.shutdown().unwrap();
    drop(server);
    let mut server = make(&base, mode.clone());
    assert_eq!(
        ok(
            &server,
            "artifact_manage",
            json!({"operation":"get","id":a["id"]})
        )["sha256"],
        a["sha256"]
    );
    let recovered = ok(
        &server,
        "artifact_manage",
        json!({"operation":"read","id":a["id"],"offset":0,"length":16}),
    );
    assert_eq!(
        STANDARD
            .decode(recovered["data"].as_str().unwrap())
            .unwrap(),
        bytes[..16]
    );
    ok(
        &server,
        "artifact_manage",
        json!({"operation":"remove","id":a["id"]}),
    );
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"room_reattach","room_key":key,"label":"Wrong"})
        )["isError"],
        true
    );
    let attached = ok(
        &server,
        "task_manage",
        json!({"operation":"room_reattach","room_key":key,"label":"Fixture"}),
    );
    assert_eq!(
        attached["tasks"][0]["checkpoints"][0]["summary"],
        "Build complete; verify archive"
    );
    *mode.lock().unwrap() = Mode::Read;
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"resume","room_key":key,"id":id,"revision":1})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Write;
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"resume","room_key":key,"id":id,"revision":0})
        )["isError"],
        true
    );
    let resumed = ok(
        &server,
        "task_manage",
        json!({"operation":"resume","room_key":key,"id":id,"revision":1}),
    );
    assert_eq!(resumed["status"], "running");
    assert_eq!(resumed["revision"], 2);
    let recovered_room = ok(
        &server,
        "task_manage",
        json!({"operation":"context_reattach","task_id":id,"label":"Fixture"}),
    );
    let additional = recovered_room["room_key"].as_str().unwrap();
    assert_ne!(additional, key);
    assert_eq!(
        ok(
            &server,
            "task_manage",
            json!({"operation":"get","id":id,"room_key":additional})
        )["id"],
        id
    );
    let rooms = ok(
        &server,
        "task_manage",
        json!({"operation":"context_discover"}),
    );
    assert_eq!(rooms["rooms"].as_array().unwrap().len(), 2);
    assert!(
        rooms["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["room_key"].is_null())
    );
    let t = ok(
        &server,
        "task_manage",
        json!({"operation":"create","room_key":key,"title":"Verified task","steps":[{"title":"Build"},{"title":"Test"}]}),
    );
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"complete","room_key":key,"id":t["id"],"revision":0})
        )["isError"],
        true
    );
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"update","room_key":key,"id":t["id"],"revision":0,"status":"completed"})
        )["isError"],
        true
    );
    let steps = t["steps"].as_array().unwrap();
    for (i, step) in steps.iter().enumerate() {
        ok(
            &server,
            "task_manage",
            json!({"operation":"step_update","room_key":key,"id":t["id"],"revision":i,"step_id":step["id"],"step_status":"completed","evidence":["fixture verified"]}),
        );
    }
    assert_eq!(
        call(
            &server,
            "task_manage",
            json!({"operation":"final_review","room_key":key,"id":t["id"],"revision":2,"review_status":"pass","summary":"review","evidence":["test"],"open_risks":["unfinished"]})
        )["isError"],
        true
    );
    ok(
        &server,
        "task_manage",
        json!({"operation":"final_review","room_key":key,"id":t["id"],"revision":2,"review_status":"pass","summary":"review","evidence":["tests passed"],"open_risks":[],"missing_checks":[]}),
    );
    assert_eq!(
        ok(
            &server,
            "task_manage",
            json!({"operation":"complete","room_key":key,"id":t["id"],"revision":3})
        )["status"],
        "completed"
    );
    ok(
        &server,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":"Fixture"}),
    );
    ok(
        &server,
        "task_manage",
        json!({"operation":"room_remove","room_key":key2,"label":"Other"}),
    );
    server.shutdown().unwrap();
    std::fs::remove_dir_all(base).unwrap();
}
#[cfg(windows)]
#[test]
fn short_temp_real_process_and_cleanup() {
    let root = std::env::temp_dir().join(format!("locmcp-temp-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let original = std::env::var_os("TEMP");
    let mut server = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Full)),
    )
    .unwrap();
    let call = |name: &str, args: Value| {
        let v = request(
            &server,
            Some(server.token()),
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
        .1["result"]
            .clone();
        assert_ne!(v["isError"], true, "{v}");
        serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let p = call(
        "terminal_start",
        json!({"command":"Write-Output $env:TEMP; Write-Output $env:TMP; [Console]::ReadLine() | Out-Null"}),
    );
    let path = std::path::PathBuf::from(p["temp_directory"].as_str().unwrap());
    assert_eq!(p["temp_mode"], "short");
    assert!(path.is_dir());
    let id = p["session_id"].clone();
    let mut verified = false;
    for _ in 0..200 {
        let v = call("terminal_read", json!({"session_id":id}));
        if v["output"]
            .as_str()
            .unwrap_or("")
            .lines()
            .filter(|l| *l == path.to_str().unwrap())
            .count()
            >= 2
        {
            verified = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        verified,
        "Both TEMP and TMP must reference the owned directory"
    );
    assert_eq!(std::env::var_os("TEMP"), original);
    call("terminal_input", json!({"session_id":id,"text":"finish"}));
    for _ in 0..200 {
        if !path.exists() {
            break;
        }
        let _ = call("terminal_list", json!({}));
        thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        !path.exists(),
        "Completed process short TEMP must be removed"
    );
    let p = call(
        "terminal_start",
        json!({"command":"[Console]::ReadLine() | Out-Null","temp_mode":"short"}),
    );
    let path = std::path::PathBuf::from(p["temp_directory"].as_str().unwrap());
    assert!(path.is_dir());
    server.shutdown().unwrap();
    assert!(
        !path.exists(),
        "Shutdown should remove active owned process short TEMP"
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn authenticated_mcp_mode_enforcement() {
    let root = std::env::temp_dir().join(format!("locmcp-http-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Read));
    let server = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    assert!(server.is_running());
    assert!(
        request(&server, None, "tools/list", json!({}))
            .0
            .contains("401")
    );
    {
        use std::io::{Read, Write};
        let address = server
            .url
            .trim_start_matches("http://")
            .trim_end_matches("/mcp");
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        write!(socket, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: 1\r\nConnection: close\r\n\r\n{{").unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 401"), "{response}");
    }
    assert!(!server.has_successful_rpc());
    let token = Some(server.token());
    assert!(
        request_with_headers(
            &server,
            token,
            "ping",
            json!({}),
            Some("untrusted.example"),
            ""
        )
        .0
        .contains("403")
    );
    assert!(
        request_with_headers(
            &server,
            token,
            "ping",
            json!({}),
            None,
            "Origin: https://untrusted.example\r\n"
        )
        .0
        .contains("403")
    );
    assert!(
        request_with_headers(
            &server,
            token,
            "ping",
            json!({}),
            None,
            "MCP-Protocol-Version: 1900-01-01\r\n"
        )
        .0
        .contains("400")
    );
    assert!(
        request_with_headers(
            &server,
            token,
            "ping",
            json!({}),
            None,
            "MCP-Protocol-Version: 2025-11-25\r\n"
        )
        .0
        .contains("200")
    );
    assert!(server.has_successful_rpc());
    server.reset_rpc_confirmation();
    assert!(!server.has_successful_rpc());
    let (_, failed) = request(
        &server,
        token,
        "tools/call",
        json!({"name":"workspace_read","arguments":{"path":"absent.txt"}}),
    );
    assert_eq!(failed["result"]["isError"], true);
    assert!(!server.has_successful_rpc());
    let (_, init) = request(&server, token, "initialize", json!({}));
    assert!(server.has_successful_rpc());
    assert_eq!(init["result"]["serverInfo"]["name"], "locMCP");
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    let (_, legacy) = request(
        &server,
        token,
        "initialize",
        json!({"protocolVersion":"2025-03-26"}),
    );
    assert_eq!(legacy["result"]["protocolVersion"], "2025-03-26");
    let (_, list) = request(&server, token, "tools/list", json!({}));
    assert_eq!(list["result"]["tools"], json!(catalog()));
    let args = json!({"name":"workspace_create","arguments":{"path":"test.txt","text":"abc"}});
    let (_, denied) = request(&server, token, "tools/call", args.clone());
    assert_eq!(denied["result"]["isError"], true);
    *mode.lock().unwrap() = Mode::Write;
    let (_, created) = request(&server, token, "tools/call", args);
    assert_eq!(created["result"]["content"][0]["text"], "File created");
    let (_, read) = request(
        &server,
        token,
        "tools/call",
        json!({"name":"workspace_read","arguments":{"path":"test.txt"}}),
    );
    assert_eq!(read["result"]["content"][0]["text"], "abc");
    let edit = json!({"name":"workspace_edit","arguments":{"path":"test.txt","expected":"abc","replacement":"new","observation_id":read["result"]["structuredContent"]["observation_id"]}});
    let (_, changed) = request(&server, token, "tools/call", edit.clone());
    assert_eq!(changed["result"]["content"][0]["text"], "File edited");
    let (_, conflict) = request(&server, token, "tools/call", edit.clone());
    assert_eq!(conflict["result"]["isError"], true);
    *mode.lock().unwrap() = Mode::Read;
    let (_, denied) = request(&server, token, "tools/call", edit);
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        std::fs::read_to_string(root.join("test.txt")).unwrap(),
        "new"
    );
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}
