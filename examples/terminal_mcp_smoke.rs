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
    let root = std::env::temp_dir().join(format!("locmcp-terminal-smoke-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let ws = root.join("workspace");
    std::fs::create_dir(&ws).unwrap();
    std::fs::write(ws.join("terminal-fixture.txt"), "inside").unwrap();
    let outside = root.join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    let outside = outside.to_str().unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let s = LocalServer::start(Workspace::open(&ws).unwrap(), mode.clone()).unwrap();
    for invalid in [
        json!(-1),
        json!(30001),
        json!(1.5),
        json!("100"),
        Value::Null,
    ] {
        assert_eq!(
            tool(
                &s,
                "terminal_start",
                json!({"shell":"cmd","command":"echo invalid","wait_ms":invalid})
            )["isError"],
            true
        );
    }
    assert!(
        ok(&s, "terminal_list", json!({}))["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for ms in [None, Some(0)] {
        let mut args = json!({"shell":"cmd","command":"echo legacy"});
        if let Some(v) = ms {
            args["wait_ms"] = json!(v);
        }
        let started = ok(&s, "terminal_start", args);
        assert!(started.get("output").is_none());
        let id = &started["session_id"];
        let legacy = wait(&s, id.clone());
        assert_eq!(
            ok(&s, "terminal_read", json!({"session_id":id,"wait_ms":0})),
            legacy
        );
        ok(&s, "terminal_close", json!({"session_id":id}));
    }
    let quick = ok(
        &s,
        "terminal_start",
        json!({"shell":"cmd","command":"echo quick & exit /b 7","wait_ms":5000}),
    );
    assert_eq!(quick["exit_code"], 7, "{quick}");
    assert_eq!(quick["eof"], true);
    assert!(quick["output"].as_str().unwrap().contains("quick"));
    let id = &quick["session_id"];
    assert_eq!(
        ok(
            &s,
            "terminal_read",
            json!({"session_id":id,"offset":quick["next_offset"],"wait_ms":5000})
        )["output"],
        ""
    );
    ok(&s, "terminal_close", json!({"session_id":id}));
    let pending = ok(
        &s,
        "terminal_start",
        json!({"operation":"echo_input","wait_ms":100}),
    );
    assert!(pending["exit_code"].is_null());
    assert_eq!(pending["eof"], false);
    let id = &pending["session_id"];
    assert_eq!(
        tool(&s, "terminal_read", json!({"session_id":id,"wait_ms":-1}))["isError"],
        true
    );
    let before = std::time::Instant::now();
    let empty = ok(&s, "terminal_read", json!({"session_id":id,"wait_ms":120}));
    assert!(before.elapsed() >= Duration::from_millis(110));
    assert_eq!(empty["output"], "");
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            ok(
                &s,
                "terminal_read",
                json!({"session_id":id,"offset":empty["next_offset"],"wait_ms":5000}),
            )
        });
        std::thread::sleep(Duration::from_millis(150));
        ok(
            &s,
            "terminal_input",
            json!({"session_id":id,"text":"resume","newline":true}),
        );
        let out = reader.join().unwrap();
        assert!(out["output"].as_str().unwrap().contains("resume"), "{out}");
    });
    ok(&s, "terminal_close", json!({"session_id":id}));
    println!(
        "Optional terminal waits, legacy responses, timeout, exit code and concurrent input passed."
    );
    assert_eq!(
        tool(
            &s,
            "terminal_start",
            json!({"command":"Write-Output 'denied'","cwd":root.to_str().unwrap()})
        )["isError"],
        true
    );
    assert_eq!(
        tool(&s, "workspace_read", json!({"path":outside}))["isError"],
        true
    );
    let full = ok(
        &s,
        "terminal_start",
        json!({"command":"Write-Output 'full fixture'"}),
    )["session_id"]
        .clone();
    let result = wait(&s, full.clone());
    assert_eq!(result["exit_code"], 0);
    assert!(result["output"].as_str().unwrap().contains("full fixture"));
    ok(&s, "terminal_close", json!({"session_id":full}));
    std::fs::create_dir(ws.join("project")).unwrap();
    std::fs::write(
        ws.join("project/main.rs"),
        "fn main() { println!(\"compiled fixture\"); }",
    )
    .unwrap();
    let ps_build = ok(&s,"terminal_start",json!({"cwd":"project","command":"rustc main.rs -o fixture.exe; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; .\\fixture.exe; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; Compress-Archive -LiteralPath fixture.exe -DestinationPath fixture.zip; Get-Content -LiteralPath ..\\..\\outside.txt"}))["session_id"].clone();
    let output = wait(&s, ps_build.clone());
    assert_eq!(output["exit_code"], 0, "{output}");
    assert!(
        output["output"]
            .as_str()
            .unwrap()
            .contains("compiled fixture"),
        "{output}"
    );
    assert!(
        output["output"].as_str().unwrap().contains("outside"),
        "{output}"
    );
    assert!(ws.join("project/fixture.zip").is_file());
    ok(&s, "terminal_close", json!({"session_id":ps_build}));
    let cmd_full = ok(&s,"terminal_start",json!({"shell":"cmd","cwd":ws.join("project"),"command":"echo full-cmd>cmd.txt & type cmd.txt"}))["session_id"].clone();
    let output = wait(&s, cmd_full.clone());
    assert_eq!(output["exit_code"], 0, "{output}");
    assert!(
        output["output"].as_str().unwrap().contains("full-cmd"),
        "{output}"
    );
    assert!(ws.join("project/cmd.txt").is_file());
    ok(&s, "terminal_close", json!({"session_id":cmd_full}));
    assert_eq!(
        tool(&s, "workspace_read", json!({"path":outside}))["isError"],
        true
    );
    println!(
        "Full arbitrary PowerShell build, program execution, archive, CMD, scoped cwd and unconfined shell verified."
    );
    let cmd = ok(
        &s,
        "terminal_start",
        json!({"shell":"cmd","operation":"list_workspace"}),
    )["session_id"]
        .clone();
    let ps = ok(&s, "terminal_start", json!({"operation":"echo_input"}))["session_id"].clone();
    assert_eq!(
        ok(&s, "terminal_list", json!({}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    ok(
        &s,
        "terminal_input",
        json!({"session_id":ps,"text":"terminal fixture echo"}),
    );
    fn wait(s: &LocalServer, id: Value) -> Value {
        for _ in 0..300 {
            let r = ok(s, "terminal_read", json!({"session_id":id}));
            if r["eof"] == true && !r["exit_code"].is_null() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("terminal not completed");
    }
    let a = wait(&s, cmd.clone());
    assert_eq!(a["exit_code"], 0, "{a}");
    assert!(
        a["output"]
            .as_str()
            .unwrap()
            .contains("terminal-fixture.txt"),
        "{a}"
    );
    let b = wait(&s, ps.clone());
    assert_eq!(b["exit_code"], 0, "{b}");
    assert!(
        b["output"]
            .as_str()
            .unwrap()
            .contains("terminal fixture echo"),
        "{b}"
    );
    ok(&s, "terminal_close", json!({"session_id":cmd}));
    ok(&s, "terminal_close", json!({"session_id":ps}));
    let pending = ok(&s, "terminal_start", json!({"operation":"echo_input"}))["session_id"].clone();
    ok(&s, "terminal_stop", json!({"session_id":pending}));
    assert!(!ok(&s, "terminal_read", json!({"session_id":pending}))["exit_code"].is_null());
    assert_eq!(
        tool(
            &s,
            "terminal_elevation_request",
            json!({"command":"Write-Output 'fixture'"})
        )["isError"],
        true
    );
    *mode.lock().unwrap() = Mode::Unlock;
    let read = tool(&s, "workspace_read", json!({"path":outside}));
    assert_eq!(read["content"][0]["text"], "outside", "{read}");
    let edit = tool(
        &s,
        "workspace_edit",
        json!({"path":outside,"expected":"outside","replacement":"changed"}),
    );
    assert_ne!(edit["isError"], true, "{edit}");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "changed");
    let run = ok(
        &s,
        "terminal_start",
        json!({"command":"Write-Output 'unlock fixture'"}),
    )["session_id"]
        .clone();
    let result = wait(&s, run);
    assert_eq!(result["exit_code"], 0, "{result}");
    assert!(
        result["output"]
            .as_str()
            .unwrap()
            .contains("unlock fixture")
    );
    let pty = ok(
        &s,
        "terminal_start",
        json!({"shell":"cmd","pty":true,"interactive":true,"cols":100,"rows":30}),
    );
    assert_eq!(pty["pty"], true);
    let id = pty["session_id"].clone();
    ok(
        &s,
        "terminal_resize",
        json!({"session_id":id,"cols":120,"rows":35}),
    );
    ok(
        &s,
        "terminal_input",
        json!({"session_id":id,"text":"set /a 17*23"}),
    );
    let mut verified = false;
    for _ in 0..100 {
        let r = ok(&s, "terminal_read", json!({"session_id":id}));
        if r["output"].as_str().unwrap().contains("391") {
            verified = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(verified, "ConPTY calculation output missing");
    let observer = s.terminal_view_client();
    let mut detail = None;
    for _ in 0..100 {
        let (sessions, snapshot) = observer.snapshot(id.as_str()).unwrap();
        assert!(sessions.iter().any(|v| v["session_id"] == id));
        detail = snapshot;
        if detail
            .as_ref()
            .is_some_and(|v| v["transcript"].as_str().is_some_and(|t| t.contains("391")))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        detail
            .as_ref()
            .is_some_and(|v| v["transcript"].as_str().is_some_and(|t| t.contains("391"))),
        "Local transcript: {detail:?}"
    );
    let transcript = s
        .terminal_control_local("terminal_transcript_local", json!({"session_id":id}))
        .unwrap();
    assert!(
        transcript["transcript"].as_str().unwrap().contains("391"),
        "{transcript}"
    );
    assert!(!transcript["transcript"].as_str().unwrap().contains('\x1b'));
    s.terminal_control_local(
        "terminal_input",
        json!({"session_id":id,"text":"set /a 20*23"}),
    )
    .unwrap();
    for _ in 0..100 {
        if s.terminal_control_local("terminal_transcript_local", json!({"session_id":id}))
            .unwrap()["transcript"]
            .as_str()
            .unwrap()
            .contains("460")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        s.terminal_control_local("terminal_transcript_local", json!({"session_id":id}))
            .unwrap()["transcript"]
            .as_str()
            .unwrap()
            .contains("460")
    );
    println!("Local ConPTY transcript and local input, same remote session verified.");
    ok(&s, "terminal_input", json!({"session_id":id,"text":"exit"}));
    for _ in 0..100 {
        let r = ok(&s, "terminal_read", json!({"session_id":id}));
        if r["exit_code"] == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        ok(&s, "terminal_read", json!({"session_id":id}))["exit_code"],
        0
    );
    ok(&s, "terminal_close", json!({"session_id":id}));
    println!("ConPTY interactive CMD, resize, real computation, exit and close passed.");
    let visible = ok(
        &s,
        "terminal_start",
        json!({"shell":"cmd","visible":true,"command":"exit /b 23"}),
    );
    assert_eq!(visible["hidden"], false);
    let id = visible["session_id"].clone();
    for _ in 0..100 {
        if !ok(&s, "terminal_read", json!({"session_id":id}))["exit_code"].is_null() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let v = ok(&s, "terminal_read", json!({"session_id":id}));
    assert_eq!(v["capture"], false);
    assert_eq!(v["exit_code"], 23, "{v}");
    ok(&s, "terminal_close", json!({"session_id":id}));
    println!("Local visible native console exit status and close verified.");
    s.enable_mode_desktop().unwrap();
    assert_eq!(
        tool(
            &s,
            "terminal_elevation_request",
            json!({"command":"Write-Output 'removed'"})
        )["isError"],
        true
    );
    assert_eq!(
        tool(&s, "terminal_elevated_start", json!({"command":""}))["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "terminal_elevated_status",
            json!({"request_id":"unknown"})
        )["isError"],
        true
    );
    println!(
        "Legacy elevation request removed; direct elevation invalid command denied without UAC."
    );
    *mode.lock().unwrap() = Mode::Read;
    assert_eq!(tool(&s, "terminal_list", json!({}))["isError"], true);
    assert!(
        s.terminal_control_local("terminal_list", json!({}))
            .is_err()
    );
    assert_eq!(
        tool(&s, "workspace_read", json!({"path":outside}))["isError"],
        true
    );
    assert!(observer.snapshot(None).is_err());
    drop(s);
    assert!(observer.snapshot(None).is_err());
    drop(observer);
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "Full PowerShell/CMD build, archive, cwd validation and unsandboxed shell behavior; owned sessions, Unlock absolute file access, interactive input and stop passed."
    );
}
#[cfg(not(windows))]
fn main() {}
