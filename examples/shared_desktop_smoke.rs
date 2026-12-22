#[cfg(windows)]
fn main() {
    use locmcp_core::{
        browser,
        policy::{Mode, Workspace},
        server::LocalServer,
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
    let root = std::env::temp_dir().join(format!("locmcp-manager-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mode = Arc::new(Mutex::new(Mode::Full));
    let mut s = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let mut second = LocalServer::start(Workspace::open(&root).unwrap(), mode.clone()).unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("private_desktop_fixture.exe");
    let edge = browser::discover()
        .into_iter()
        .find(|b| {
            b.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .eq_ignore_ascii_case("msedge.exe")
        })
        .expect("Edge installed");
    s.approve_app_local(&exe).unwrap();
    s.approve_browser_local(&edge.path).unwrap();
    let target = if std::env::args().any(|a| a == "--explorer") {
        let inventory = locmcp_core::virtual_desktops::discover().unwrap();
        Some(
            inventory
                .into_iter()
                .find(|d| d.number == 2)
                .expect("Desktop 2 required")
                .id,
        )
    } else {
        None
    };
    if let Some(id) = &target {
        s.set_bound_desktops(std::slice::from_ref(id)).unwrap();
        second.set_bound_desktops(std::slice::from_ref(id)).unwrap();
        assert_eq!(
            ok(&s, "agent_desktop_bindings", json!({}))["bindings"][0]["state"],
            "free"
        );
    }
    let start = || {
        if target.is_some() {
            let pool = ok(&s, "agent_desktop_manage", json!({"operation":"status"}));
            assert!(
                pool["available_desktops"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(2))
            );
            ok(
                &s,
                "agent_desktop_manage",
                json!({"operation":"start","desktop_number":2}),
            )
        } else {
            ok(&s, "agent_desktop_manage", json!({"operation":"create"}))
        }
    };
    assert_eq!(
        tool(&s, "agent_desktop_manage", json!({"operation":"start"}))["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_desktop_manage",
            json!({"operation":"start","desktop_number":1})
        )["isError"],
        true
    );
    let a = start();
    assert_eq!(a["task_owned"], false);
    assert_eq!(a["remaining_seconds"], Value::Null);
    assert_eq!(a["kind"], "shared");
    let aid = &a["lease_id"];
    let status = || {
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"status","lease_id":aid}),
        )
    };
    assert_eq!(status()["resource_count"], 0);
    assert_eq!(
        tool(
            &second,
            "agent_desktop_manage",
            json!({"operation":"status","lease_id":aid})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_desktop_manage",
            json!({"operation":"create","room_key":"invalid"})
        )["isError"],
        true
    );
    if target.is_some() {
        assert_eq!(
            ok(&second, "agent_desktop_bindings", json!({}))["bindings"][0]["state"],
            "occupied"
        );
        assert_eq!(
            tool(
                &second,
                "agent_desktop_manage",
                json!({"operation":"create","desktop_id":target})
            )["isError"],
            true
        );
    }
    let launch = || {
        ok(
            &s,
            "agent_app",
            json!({"operation":"start_background","lease_id":aid}),
        )
    };
    let app = launch();
    let app2 = launch();
    assert_ne!(app["session_id"], app2["session_id"]);
    let browser = ok(
        &s,
        "browser_session",
        json!({"operation":"start","headless":false,"lease_id":aid}),
    );
    assert_eq!(browser["task_owned"], false);
    let browser_id = &browser["session_id"];
    if target.is_some() {
        s.enable_mode_desktop().unwrap();
        ok(
            &s,
            "browser_navigate",
            json!({"session_id":browser_id,"url":"about:blank"}),
        );
        let before = ok(&s, "browser_snapshot", json!({"session_id":browser_id}));
        let link = ok(
            &s,
            "browser_session",
            json!({"operation":"window_link","session_id":browser_id}),
        );
        assert!(
            link["window_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("w-")),
            "{link}"
        );
        assert!(link["page_id"].is_string() && link.get("_owned_window").is_none());
        let pause = ok(
            &s,
            "browser_session",
            json!({"operation":"pause_for_human","session_id":browser_id}),
        );
        assert_eq!(pause["paused"], true);
        let blocked = ok(
            &s,
            "browser_navigate",
            json!({"session_id":browser_id,"url":"about:blank"}),
        );
        assert_eq!(blocked["code"], "HUMAN_HANDOFF_ACTIVE");
        let resumed = ok(
            &s,
            "browser_session",
            json!({"operation":"resume","session_id":browser_id}),
        );
        assert_eq!(resumed["paused"], false);
        assert_eq!(
            tool(
                &s,
                "browser_action",
                json!({"session_id":browser_id,"observation_id":before["observation_id"],"reference":"old","action":"click"})
            )["isError"],
            true
        );
        assert!(
            ok(&s, "browser_snapshot", json!({"session_id":browser_id}))["observation_id"]
                .is_string()
        );
        println!("Explorer browser window_id and explicit human handoff passed.");
    } else {
        assert_eq!(
            ok(
                &s,
                "browser_session",
                json!({"operation":"window_link","session_id":browser_id})
            )["window_id"],
            Value::Null
        );
        assert_eq!(
            tool(
                &s,
                "browser_session",
                json!({"operation":"pause_for_human","session_id":browser_id})
            )["isError"],
            true
        );
    }
    let terminal = ok(
        &s,
        "terminal_start",
        json!({"shell":"powershell","command":"Write-Output 'shared-terminal'; Start-Sleep -Seconds 120","lease_id":aid}),
    );
    assert_eq!(terminal["lease_id"], *aid);
    assert_eq!(status()["resource_count"], 4);
    let snapshot = |app: &Value| {
        ok(
            &s,
            "agent_app",
            json!({"operation":"snapshot","session_id":app["session_id"],"window_title":"locMCP private desktop fixture"}),
        )
    };
    let until = Instant::now() + Duration::from_secs(5);
    for a in [&app, &app2] {
        loop {
            let w = ok(
                &s,
                "agent_app",
                json!({"operation":"windows","session_id":a["session_id"]}),
            );
            if w["windows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["title"] == "locMCP private desktop fixture")
            {
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if target.is_some() {
        let stale = snapshot(&app);
        let stale_ref = stale["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "Fixture invoke")
            .unwrap()["reference"]
            .clone();
        let stopped = ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"stop","lease_id":aid}),
        );
        assert_eq!(stopped["state"], "released");
        assert_eq!(stopped["control_active"], false);
        assert_eq!(stopped["resources_independent"], true);
        assert_eq!(stopped["resource_count"], 4);
        assert_eq!(stopped["hud_ready"], false);
        assert_eq!(stopped["hud_visible"], false);
        assert_eq!(
            tool(
                &s,
                "agent_app",
                json!({"operation":"start_background","lease_id":aid})
            )["isError"],
            true
        );
        assert_eq!(
            ok(&s, "agent_app", json!({"operation":"list"}))["sessions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            ok(&s, "browser_session", json!({"operation":"list"}))["sessions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            ok(
                &s,
                "agent_app",
                json!({"operation":"status","session_id":app["session_id"]})
            )["active_processes"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert!(
            ok(
                &s,
                "browser_session",
                json!({"operation":"status","session_id":browser["session_id"]})
            )["active_processes"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(
            ok(
                &s,
                "terminal_read",
                json!({"session_id":terminal["session_id"]})
            )["exit_code"],
            Value::Null
        );
        assert_eq!(status()["state"], "released");
        assert_eq!(
            tool(
                &second,
                "agent_desktop_manage",
                json!({"operation":"stop","lease_id":aid})
            )["isError"],
            true
        );
        assert_eq!(
            ok(
                &second,
                "agent_desktop_manage",
                json!({"operation":"status"})
            )["desktops"][0]["status"],
            "free"
        );
        assert_eq!(
            tool(
                &s,
                "agent_app",
                json!({"operation":"action","session_id":app["session_id"],"reference":stale_ref,"action":"invoke"})
            )["isError"],
            true
        );
        ok(
            &s,
            "browser_pages",
            json!({"session_id":browser["session_id"]}),
        );
        let _ = snapshot(&app);
        assert_eq!(status()["state"], "released");
        assert_eq!(status()["hud_ready"], false);
        assert_eq!(
            ok(
                &second,
                "agent_desktop_manage",
                json!({"operation":"status"})
            )["desktops"][0]["status"],
            "free"
        );
        let next = ok(
            &second,
            "agent_desktop_manage",
            json!({"operation":"start","desktop_number":2}),
        );
        assert_ne!(next["lease_id"], *aid);
        assert_eq!(next["hud_ready"], true);
        assert_eq!(
            tool(
                &s,
                "agent_desktop_manage",
                json!({"operation":"start","desktop_number":2})
            )["isError"],
            true
        );
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"stop","lease_id":aid}),
        );
        assert_eq!(
            ok(
                &second,
                "agent_desktop_manage",
                json!({"operation":"status","lease_id":next["lease_id"]})
            )["control_active"],
            true
        );
        ok(
            &second,
            "agent_desktop_manage",
            json!({"operation":"stop","lease_id":next["lease_id"]}),
        );
    }
    let snap = snapshot(&app);
    let button = snap["snapshot"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture invoke")
        .unwrap();
    ok(
        &s,
        "agent_app",
        json!({"operation":"action","session_id":app["session_id"],"reference":button["reference"],"action":"invoke"}),
    );
    assert!(
        snapshot(&app)["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoked")
    );
    assert!(
        snapshot(&app2)["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture invoke")
    );
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let o = ok(
            &s,
            "terminal_read",
            json!({"session_id":terminal["session_id"]}),
        );
        if o["output"]
            .as_str()
            .is_some_and(|s| s.contains("shared-terminal"))
        {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(100));
    }
    ok(
        &s,
        "browser_session",
        json!({"operation":"stop","session_id":browser["session_id"]}),
    );
    assert_eq!(status()["resource_count"], 3);
    assert!(
        ok(
            &s,
            "agent_app",
            json!({"operation":"status","session_id":app["session_id"]})
        )["active_processes"]
            .as_u64()
            .unwrap()
            > 0
    );
    ok(
        &s,
        "terminal_close",
        json!({"session_id":terminal["session_id"]}),
    );
    for a in [&app, &app2] {
        ok(
            &s,
            "agent_app",
            json!({"operation":"stop","session_id":a["session_id"]}),
        );
    }
    assert_eq!(
        status()["state"],
        if target.is_some() {
            "released"
        } else {
            "reserved"
        }
    );
    assert_eq!(status()["resource_count"], 0);
    let next = if target.is_some() { start() } else { a.clone() };
    let nid = &next["lease_id"];
    if target.is_some() {
        assert_ne!(nid, aid);
    }
    let reopened = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":nid}),
    );
    ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"stop","lease_id":nid}),
    );
    let until = Instant::now() + Duration::from_secs(12);
    while ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"status","lease_id":nid}),
    )["state"]
        != "released"
    {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(100));
    }
    if target.is_some() {
        assert!(
            ok(
                &s,
                "agent_app",
                json!({"operation":"status","session_id":reopened["session_id"]})
            )["active_processes"]
                .as_u64()
                .unwrap()
                > 0
        );
        ok(
            &s,
            "agent_app",
            json!({"operation":"stop","session_id":reopened["session_id"]}),
        );
    } else {
        assert_eq!(
            tool(
                &s,
                "agent_app",
                json!({"operation":"status","session_id":reopened["session_id"]})
            )["isError"],
            true
        );
    }
    if target.is_some() {
        assert_eq!(
            ok(&second, "agent_desktop_bindings", json!({}))["bindings"][0]["state"],
            "free"
        );
    }
    println!(
        "Shared lease: Win32 apps, headed browser, running terminal, explicit control stop/start, independent Explorer sessions, cross-endpoint exclusion, stale UIA rejection and cleanup passed."
    );
    let task = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"Shared linked desktop"}),
    );
    let key = task["room_key"].as_str().unwrap();
    let tid = task["id"].as_str().unwrap();
    let b = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"create","desktop_id":target,"room_key":key,"task_id":tid}),
    );
    let bid = &b["lease_id"];
    assert_eq!(b["task_owned"], true);
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"start_background","lease_id":bid})
        )["isError"],
        true
    );
    let app = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":bid,"room_key":key}),
    );
    let terminal = ok(
        &s,
        "terminal_start",
        json!({"shell":"cmd","pty":true,"interactive":true,"lease_id":bid,"room_key":key}),
    );
    let linked_browser = ok(
        &s,
        "browser_session",
        json!({"operation":"start","headless":false,"lease_id":bid,"room_key":key}),
    );
    assert_eq!(linked_browser["task_owned"], true);
    assert_eq!(
        tool(
            &s,
            "terminal_read",
            json!({"session_id":terminal["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_app",
            json!({"operation":"status","session_id":app["session_id"]})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "agent_desktop_manage",
            json!({"operation":"stop","lease_id":bid})
        )["isError"],
        true
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"final_review","room_key":key,"id":tid,"revision":0,"review_status":"pass","summary":"Fixture verified","evidence":["Shared desktop"]}),
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"complete","room_key":key,"id":tid,"revision":1}),
    );
    released(&s, key, bid);
    assert_eq!(
        tool(
            &s,
            "browser_session",
            json!({"operation":"status","session_id":linked_browser["session_id"],"room_key":key})
        )["isError"],
        true
    );
    assert_eq!(
        tool(
            &s,
            "terminal_read",
            json!({"session_id":terminal["session_id"],"room_key":key})
        )["isError"],
        true
    );
    assert_eq!(
        ok(&s, "terminal_list", json!({"room_key":key}))["sessions"],
        json!([])
    );
    ok(
        &s,
        "task_manage",
        json!({"operation":"room_remove","room_key":key,"label":task["label"]}),
    );
    let c = ok(
        &s,
        "agent_desktop_manage",
        json!({"operation":"create","desktop_id":target}),
    );
    let cid = &c["lease_id"];
    let _ = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","lease_id":cid}),
    );
    if target.is_some() {
        assert_eq!(
            ok(
                &s,
                "agent_desktop_manage",
                json!({"operation":"stop","lease_id":cid})
            )["state"],
            "released"
        );
    }
    *mode.lock().unwrap() = Mode::Read;
    std::thread::sleep(Duration::from_secs(2));
    *mode.lock().unwrap() = Mode::Full;
    assert_eq!(
        ok(
            &s,
            "agent_desktop_manage",
            json!({"operation":"status","lease_id":cid})
        )["state"],
        "released"
    );
    second.shutdown().unwrap();
    s.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    println!("Optional Task Room, task completion and exact mode revocation passed.");
}
#[cfg(not(windows))]
fn main() {}
