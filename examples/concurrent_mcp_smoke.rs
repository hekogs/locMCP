#[cfg(windows)]
fn main() {
    use locmcp_core::{
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        sync::{Arc, Barrier, Mutex},
        time::Duration,
    };
    fn call(s: &LocalServer, name: &str, args: Value) -> Value {
        let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        write!(sock,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
        let mut response = String::new();
        sock.read_to_string(&mut response).unwrap();
        serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap()["result"]
            .clone()
    }
    fn ok(s: &LocalServer, name: &str, args: Value) -> Value {
        let r = call(s, name, args);
        assert_ne!(r["isError"], true, "{name}: {r}");
        serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    let root = std::env::temp_dir().join(format!("locmcp-concurrency-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mut a = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Write)),
    )
    .unwrap();
    let mut b = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Write)),
    )
    .unwrap();
    for i in 0..12 {
        let path = format!("fixture-{i}.txt");
        std::fs::write(root.join(&path), "old").unwrap();
        let oa =
            call(&a, "workspace_read", json!({"path":path}))["structuredContent"]["observation_id"]
                .clone();
        let ob =
            call(&b, "workspace_read", json!({"path":path}))["structuredContent"]["observation_id"]
                .clone();
        assert!(oa.is_string() && ob.is_string());
        let gate = Barrier::new(2);
        let (ra, rb) = std::thread::scope(|scope| {
            let first=scope.spawn(||{gate.wait();call(&a,"workspace_write",json!({"path":path,"operation":"replace","expected":"old","text":"A","observation_id":oa}))});
            gate.wait();
            let rb = call(
                &b,
                "workspace_write",
                json!({"path":path,"operation":"replace","expected":"old","text":"B","observation_id":ob}),
            );
            (first.join().unwrap(), rb)
        });
        let won_a = ra["isError"] != true;
        let won_b = rb["isError"] != true;
        assert_ne!(won_a, won_b, "Exactly one writer must succeed: {ra} {rb}");
        assert_eq!(
            std::fs::read_to_string(root.join(&path)).unwrap(),
            if won_a { "A" } else { "B" }
        );
    }
    let task = ok(
        &a,
        "task_manage",
        json!({"operation":"create","title":"Concurrent revision fixture"}),
    );
    let key = &task["room_key"];
    let id = &task["id"];
    assert_eq!(
        ok(&b, "task_manage", json!({"operation":"list"}))["tasks"],
        json!([])
    );
    let gate = Barrier::new(2);
    let (ra, rb) = std::thread::scope(|scope| {
        let first=scope.spawn(||{gate.wait();call(&a,"task_manage",json!({"operation":"update","room_key":key,"id":id,"revision":0,"status":"running","note":"A"}))});
        gate.wait();
        let rb = call(
            &b,
            "task_manage",
            json!({"operation":"update","room_key":key,"id":id,"revision":0,"status":"running","note":"B"}),
        );
        (first.join().unwrap(), rb)
    });
    assert_ne!(
        ra["isError"] != true,
        rb["isError"] != true,
        "Exactly one revision commit must succeed"
    );
    assert_eq!(
        ok(
            &b,
            "task_manage",
            json!({"operation":"get","room_key":key,"id":id})
        )["revision"],
        1
    );
    ok(
        &a,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":task["label"]}),
    );
    let artifact = ok(
        &a,
        "artifact_manage",
        json!({"operation":"publish","path":"fixture-0.txt","label":"Concurrency transfer"}),
    );
    let manifest = ok(
        &b,
        "artifact_manage",
        json!({"operation":"transfer","id":artifact["id"]}),
    );
    assert_eq!(manifest["transport"], "authenticated_mcp");
    assert_eq!(manifest["sha256"], artifact["sha256"]);
    let chunk = ok(
        &b,
        "artifact_manage",
        json!({"operation":"read","id":artifact["id"],"offset":0,"length":65536}),
    );
    assert_eq!(chunk["eof"], true);
    assert_eq!(chunk["chunk_sha256"], artifact["sha256"]);
    ok(
        &a,
        "artifact_manage",
        json!({"operation":"remove","id":artifact["id"]}),
    );
    a.shutdown().unwrap();
    b.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "12 simultaneous write races, isolated task list, concurrent revision conflict, cross-endpoint artifact manifest and chunk verification passed."
    );
}
#[cfg(not(windows))]
fn main() {}
