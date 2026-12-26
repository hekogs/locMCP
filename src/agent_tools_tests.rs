use super::*;
#[test]
fn windows_catalog_and_permission_matrix() {
    use sha2::{Digest, Sha256};
    assert_eq!(catalog().len(), 128);
    for name in ["terminal_start", "terminal_read"] {
        let schema = &catalog().iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
        let wait = &schema["properties"]["wait_ms"];
        assert_eq!(wait["default"], 0);
        assert_eq!(wait["maximum"], 30_000);
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("wait_ms"))
        );
    }
    let catalog_hash = server_capabilities()["catalog_sha256"].as_str().unwrap();
    let mut matrix = Vec::new();
    for mode in [Mode::Read, Mode::Write, Mode::Full, Mode::Unlock] {
        for mask in 0..128u32 {
            let b = |bit: u32| mask & (1 << bit) != 0;
            let grants = Grants {
                agent: b(0),
                screenshots: b(1),
                input: b(2),
                clipboard: b(3),
                app: b(4),
                browser: b(5),
                desktop: b(6),
            };
            let allowed = grants.available(mode);
            for op in [
                "workspace_copy",
                "workspace_replace_all",
                "workspace_sync",
                "workspace_delete",
            ] {
                assert_eq!(allowed.contains(&json!(op)), mode.can_write());
            }
            for op in [
                "workspace_metadata",
                "workspace_compare",
                "workspace_find_duplicates",
                "tool_search",
                "tool_catalog",
                "tool_inspect",
                "connector_diagnostics",
            ] {
                assert!(allowed.contains(&json!(op)));
            }
            for op in ["agent_note", "agent_overlay_clear"] {
                assert_eq!(
                    allowed.contains(&json!(op)),
                    matches!(mode, Mode::Full | Mode::Unlock)
                );
            }
            for n in [
                "agent_key_hold",
                "agent_mouse_relative",
                "agent_input_sequence",
                "agent_mouse_hold",
                "agent_mouse_drag_relative",
                "agent_mouse_path",
                "agent_input_state",
                "agent_input_cancel",
                "agent_input_test",
            ] {
                assert_eq!(
                    allowed.contains(&json!(n)),
                    mode == Mode::Unlock && grants.desktop
                );
            }
            matrix.push(allowed);
        }
    }
    let digest = Sha256::digest(serde_json::to_vec(&matrix).unwrap());
    assert_eq!(
        (catalog_hash, format!("{digest:x}").as_str()),
        (
            "9e98636176dd0af3865f4811edebdebe37473873d6cd1ecf89062371d2fd9936",
            "13903057d9d79f157a1dfdd0fd2fe501bafdd98547898bea717fc078bbf6539c"
        )
    );
}

fn call(s: &LocalServer, name: &str, args: Value) -> Value {
    request(
        s,
        Some(s.token()),
        "tools/call",
        json!({"name":name,"arguments":args}),
    )
    .1["result"]
        .clone()
}
fn ok(s: &LocalServer, name: &str, args: Value) -> Value {
    let result = call(s, name, args);
    assert_ne!(result["isError"], true, "{name}: {result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn fixture(mode: Mode) -> (std::path::PathBuf, LocalServer) {
    let root = std::env::temp_dir().join(format!("locmcp-p0-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let s =
        LocalServer::start(Workspace::open(&root).unwrap(), Arc::new(Mutex::new(mode))).unwrap();
    (root, s)
}

#[test]
fn compact_responses_preserve_permissions_and_tasks() {
    let (root, s) = fixture(Mode::Full);
    for name in ["agent_step", "agent_macro"] {
        let observe = &catalog().iter().find(|t| t["name"] == name).unwrap()["inputSchema"]["properties"]
            ["observe_after"];
        assert_eq!(observe["default"], "tree");
        assert!(
            observe["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("on_failure"))
        );
    }
    let search = ok(&s, "tool_search", json!({"query":"agent"}));
    let hits = search["matches"].as_array().unwrap();
    assert!(hits.iter().any(|v| v["name"] == "agent_step"));
    assert!(!hits.iter().any(|v| v["name"] == "workspace_read"));
    assert_eq!(
        ok(&s, "tool_search", json!({"query":"AGENT_STEP"}))["matches"][0]["name"],
        "agent_step"
    );
    assert!(
        !ok(&s, "tool_search", json!({"query":"agent_session_id"}))["matches"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let full = ok(&s, "tool_catalog", json!({}));
    let short = ok(&s, "tool_catalog", json!({"compact":true}));
    assert_eq!(full["total"], short["total"]);
    for (g, items) in full["groups"].as_object().unwrap() {
        for (i, item) in items.as_array().unwrap().iter().enumerate() {
            let name = &short["groups"][g][i];
            assert_eq!(name, &item["name"]);
            for (flag, exceptions) in [("allowed", "denied"), ("listed", "unlisted")] {
                assert_eq!(
                    item[flag],
                    !short[exceptions].as_array().unwrap().contains(name)
                );
            }
        }
    }
    let size = |name, args| serde_json::to_vec(&call(&s, name, args)).unwrap().len();
    let large = size("tool_catalog", json!({}));
    let small = size("tool_catalog", json!({"compact":true}));
    println!(
        "catalog {large} -> {small}, search agent {}",
        size("tool_search", json!({"query":"agent"}))
    );
    assert!(small < large);
    let t = ok(
        &s,
        "task_manage",
        json!({"operation":"create","title":"demo","compact":true}),
    );
    let mut a = json!({"id":t["id"],"room_key":t["room_key"],"operation":"update","status":"running","revision":0,"note":"keep","compact":true});
    let ack = ok(&s, "task_manage", a.clone());
    assert_eq!(ack["revision"], 1);
    assert!(ack.get("note").is_none());
    assert_eq!(call(&s, "task_manage", a.clone())["isError"], true);
    a["operation"] = json!("get");
    let task = ok(
        &s,
        "task_manage",
        json!({"id":a["id"],"room_key":a["room_key"],"operation":"get"}),
    );
    assert_eq!(task["note"], "keep");
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_advertised_tool_reaches_a_handler() {
    let (root, server) = fixture(Mode::Read);
    let list = request(&server, Some(server.token()), "tools/list", json!({})).1;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 128);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let result = call(&server, name, json!({}));
        let content = result["content"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {result}"));
        assert!(!content.is_empty(), "{name}");
        assert_ne!(content[0]["text"], "Unknown or unavailable tool", "{name}");
    }
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cursor_is_local_to_the_endpoint() {
    let (root, s) = fixture(Mode::Write);
    let (other_root, other) = fixture(Mode::Unlock);
    let status = || ok(&s, "agent_cursor", json!({"operation":"status"}));
    let local = other.cursor_enabled();
    assert_eq!(
        call(&s, "agent_cursor", json!({"operation":"enable"}))["isError"],
        true
    );
    *s.shared.mode.lock().unwrap() = Mode::Full;
    assert_eq!(status()["overridden"], false);
    let schema = catalog()
        .iter()
        .find(|t| t["name"] == "agent_cursor")
        .unwrap();
    assert!(
        schema["inputSchema"]["properties"]
            .get("session_id")
            .is_none()
    );
    assert_eq!(
        schema["inputSchema"]["properties"]["operation"]["enum"],
        json!(["enable", "disable", "status"])
    );
    assert!(
        ok(&s, "policy_status", json!({}))["available_tools"]
            .as_array()
            .unwrap()
            .contains(&json!("agent_cursor"))
    );
    let windows = s.shared.cursor.clone();
    for active in [true, true, false, false, !local] {
        let op = if active { "enable" } else { "disable" };
        let result = ok(&s, "agent_cursor", json!({"operation":op}));
        assert_eq!(result, status());
        assert_eq!(result["enabled"], active);
        assert_eq!(result["local_enabled"], local);
        assert_eq!(result["overridden"], true);
        assert_eq!(windows.enabled(), active);
        assert_eq!(other.cursor_enabled(), local);
    }
    for args in [
        json!({}),
        json!({"operation":"bad"}),
        json!({"operation":"enable","session_id":"x"}),
    ] {
        assert_eq!(call(&s, "agent_cursor", args)["isError"], true);
    }
    assert_eq!(s.cursor_enabled(), !local);
    s.revoke_agent();
    assert_eq!(status()["overridden"], false);
    assert_eq!(windows.enabled(), local);
    ok(&other, "agent_cursor", json!({"operation":"disable"}));
    other.reset_cursor_override();
    assert_eq!(other.cursor_enabled(), local);
    drop((s, other));
    for path in [root, other_root] {
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn stable_status_and_schema() {
    let (root, s) = fixture(Mode::Read);
    let status = ok(&s, "policy_status", json!({}));
    let tools = catalog();
    let list = request(&s, Some(s.token()), "tools/list", json!({})).1;
    assert_eq!(list["result"]["tools"], json!(tools));
    for name in [
        "agent_session",
        "agent_trace",
        "skill_manage",
        "agent_clipboard_read",
        "agent_clipboard_write",
        "agent_clipboard_clear",
    ] {
        let schema = &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
        assert_eq!(schema["properties"]["agent_session_id"]["type"], "string");
        if name == "agent_session" {
            assert!(schema["properties"].get("session_id").is_none());
        }
    }
    assert_eq!(status["server"]["tool_count"], tools.len());
    assert_eq!(status["server"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        status["server"]["catalog_sha256"].as_str().unwrap().len(),
        64
    );
    assert!(status["system_permissions"]["input_desktop_readable"].is_boolean());
    for name in [
        "agent_surfaces",
        "agent_cursor",
        "terminal_interact",
        "agent_apps",
        "agent_surface_open",
        "agent_clipboard_clear",
        "agent_session",
    ] {
        assert!(tools.iter().any(|t| t["name"] == name));
        assert!(
            !status["available_tools"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
        assert_eq!(call(&s, name, json!({}))["isError"], true);
    }
    for name in ["agent_action", "agent_action_batch"] {
        let props = &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"]["properties"];
        assert!(
            props["observe_after"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("both"))
        );
        assert!(props["expect"]["properties"].get("reference").is_none());
        assert_eq!(props["expect"]["required"], json!(["condition"]));
    }
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn shared_session_end_to_end() {
    let (root, s) = fixture(Mode::Full);
    let a = ok(
        &s,
        "agent_session",
        json!({"operation":"start","label":"private label"}),
    );
    let key = &a["agent_session_id"];
    let b = ok(&s, "agent_session", json!({"operation":"start"}));
    let second = &b["agent_session_id"];
    assert_ne!(key, second);
    assert_ne!(
        call(&s, "workspace_list", json!({"agent_session_id":key}))["isError"],
        true
    );
    ok(
        &s,
        "skill_manage",
        json!({"operation":"get","name":"windows-agent","agent_session_id":key}),
    );
    assert_eq!(
        call(
            &s,
            "workspace_read",
            json!({"path":"missing-confidential.txt","agent_session_id":key})
        )["isError"],
        true
    );
    let list = ok(&s, "agent_session", json!({"operation":"list"}));
    assert_eq!(list["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(
        ok(&s, "agent_trace", json!({"agent_session_id":second}))["entries"],
        json!([])
    );
    let stopped = ok(
        &s,
        "agent_session",
        json!({"operation":"stop","agent_session_id":key}),
    );
    assert_eq!(stopped["completed"], 3);
    assert_eq!(stopped["failed"], 1);
    assert_eq!(
        call(&s, "workspace_list", json!({"agent_session_id":key}))["isError"],
        true
    );
    assert_eq!(
        call(
            &s,
            "agent_trace",
            json!({"agent_session_id":key,"session_id":"window"})
        )["isError"],
        true
    );
    for format in ["json", "jsonl", "html"] {
        let export = ok(
            &s,
            "agent_trace",
            json!({"agent_session_id":key,"operation":"export","format":format}),
        );
        assert_eq!(export["count"], 3);
        let id = &export["artifact"]["id"];
        let file = ok(
            &s,
            "artifact_manage",
            json!({"operation":"read","id":id,"encoding":"utf8"}),
        );
        let body = file["data"].as_str().unwrap();
        assert!(
            !body.contains("private label")
                && !body.contains("confidential")
                && !body.contains("windows-agent")
        );
        if format == "html" {
            assert_eq!(export["artifact"]["metadata"]["mime_type"], "text/html");
            assert!(body.starts_with("<!doctype html>"));
            assert!(body.contains("workspace_list") && body.contains("application/json"));
        } else if format == "json" {
            let page: Value = serde_json::from_str(body).unwrap();
            assert_eq!(page["entries"][0]["tool"], "workspace_list");
        } else {
            let lines: Vec<Value> = body
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(lines.len(), 3);
            assert_eq!(lines[2]["success"], false);
        }
        ok(&s, "artifact_manage", json!({"operation":"remove","id":id}));
    }
    assert_eq!(
        call(
            &s,
            "agent_session",
            json!({"operation":"cleanup","agent_session_id":second})
        )["isError"],
        true
    );
    assert_eq!(
        ok(&s, "agent_session", json!({"operation":"cleanup"}))["removed"],
        1
    );
    assert_eq!(
        call(&s, "agent_trace", json!({"agent_session_id":key}))["isError"],
        true
    );
    s.revoke_agent();
    assert_eq!(
        ok(&s, "agent_session", json!({"operation":"list"}))["sessions"],
        json!([])
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn skill_package_versions_and_workspace_isolation() {
    let (root, s) = fixture(Mode::Read);
    let name = "fixture-help";
    let install = json!({"operation":"install","name":name,"content":"first","version":"1.0"});
    let current = ok(&s, "skill_manage", json!({"operation":"list"}));
    assert!(current["skills"].as_array().unwrap().len() >= 4);
    assert!(
        ok(
            &s,
            "skill_manage",
            json!({"operation":"get","name":"workspace"})
        )["content"]
            .is_string()
    );
    assert_eq!(call(&s, "skill_manage", install.clone())["isError"], true);
    *s.shared.mode.lock().unwrap() = Mode::Write;
    let manage = |v: Value| ok(&s, "skill_manage", v);
    let invalid = |v: Value| assert_eq!(call(&s, "skill_manage", v)["isError"], true);
    invalid(json!({"operation":"install","name":"workspace","version":"1","content":"override"}));
    invalid(json!({"operation":"install","name":"../escape","version":"1","content":"x"}));
    invalid(json!({"operation":"install","name":name,"version":"1","path":"../bad.md"}));
    invalid(json!({"operation":"install","name":name,"version":"1","content":"x".repeat(65537)}));
    assert!(manage(install.clone())["active_version"].is_null());
    invalid(install);
    invalid(json!({"operation":"get","name":name}));
    manage(json!({"operation":"activate","name":name,"version":"1.0"}));
    std::fs::write(root.join("guide.md"), "second 🦀").unwrap();
    manage(
        json!({"operation":"install","name":name,"version":"2.0","path":"guide.md","activate":true}),
    );
    assert_eq!(
        manage(json!({"operation":"get","name":name}))["content"],
        "second 🦀"
    );
    assert!(manage(json!({"operation":"path","name":name}))["registry"].is_string());
    invalid(json!({"operation":"remove","name":name,"version":"2.0"}));
    assert_eq!(
        manage(json!({"operation":"rollback","name":name}))["active_version"],
        "1.0"
    );
    let (other_root, other) = fixture(Mode::Read);
    assert_eq!(
        call(
            &other,
            "skill_manage",
            json!({"operation":"get","name":name})
        )["isError"],
        true
    );
    drop(other);
    std::fs::remove_dir_all(other_root).unwrap();
    drop(s);
    let reopened = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Write)),
    )
    .unwrap();
    let manage = |v: Value| ok(&reopened, "skill_manage", v);
    assert_eq!(
        manage(json!({"operation":"get","name":name}))["content"],
        "first"
    );
    manage(json!({"operation":"deactivate","name":name}));
    manage(json!({"operation":"remove","name":name,"version":"1.0"}));
    assert_eq!(
        manage(json!({"operation":"remove","name":name,"version":"2.0"}))["removed"],
        true
    );
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn desktop_profile_permissions_follow_mode_and_revoke() {
    let (root, s) = fixture(Mode::Read);
    let status = || ok(&s, "policy_status", json!({}));
    let assert_profile = |active: bool, unlock: bool| {
        let v = status();
        let has = |name| {
            v["available_tools"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        };
        assert_eq!(v["monitor_capture_allowed"], active);
        assert_eq!(v["system_surfaces_allowed"], unlock);
        assert_eq!(v["clipboard_allowed"], unlock);
        assert_eq!(
            v["desktop_permissions"],
            json!({
                "global_pointer": active,
                "extended_shortcuts": unlock,
                "cross_window_drag": unlock,
                "external_close": unlock,
                "desktop_surfaces": unlock
            })
        );
        for name in [
            "agent_clipboard_read",
            "agent_clipboard_write",
            "agent_clipboard_clear",
            "agent_surface_open",
        ] {
            assert_eq!(has(name), unlock, "{name}");
        }
    };
    for mode in [Mode::Read, Mode::Write] {
        *s.shared.mode.lock().unwrap() = mode;
        assert!(s.enable_mode_desktop().is_err());
        assert_profile(false, false);
    }

    let (other_root, other) = fixture(Mode::Read);
    for mode in [Mode::Full, Mode::Unlock, Mode::Full] {
        *s.shared.mode.lock().unwrap() = mode;
        s.enable_mode_desktop().unwrap();
        let unlock = mode == Mode::Unlock;
        assert_profile(true, unlock);
        assert!(s.cursor_enabled());
        assert_eq!(
            ok(&s, "agent_cursor", json!({"operation":"status"}))["local_enabled"],
            true
        );
        assert!(!other.clipboard_access());
        assert!(
            !other
                .shared
                .extras
                .ticket(crate::DesktopPermission::Pointer)
                .active()
        );
        if !unlock {
            for (tool, args) in [
                ("agent_surface_open", json!({"surface":"start"})),
                (
                    "agent_action",
                    json!({"action":"drag_to","scope":"desktop","coordinate_space":"screen","from_x":0,"from_y":0,"x":1,"y":1}),
                ),
                ("agent_surfaces", json!({"scope":"desktop"})),
                (
                    "agent_app",
                    json!({"operation":"close","pid":12345,"window_id":"invalid"}),
                ),
                (
                    "agent_window_action",
                    json!({"operation":"close","session_id":"unknown"}),
                ),
            ] {
                assert_eq!(call(&s, tool, args)["isError"], true);
            }
        }
        // Deliberately invalid arguments exercise routing without sending input or taking screenshots.
        for (tool, args) in [
            ("agent_screenshot", json!({"monitor_id":"unknown"})),
            (
                "agent_action",
                json!({"scope":"desktop","action":"point_click","coordinate_space":"window","x":0,"y":0}),
            ),
            ("agent_surface_open", json!({"surface":"unsupported"})),
            ("agent_clipboard_read", json!({"session_id":"unknown"})),
        ] {
            assert_eq!(call(&s, tool, args)["isError"], true);
        }
        let pointer = s.shared.extras.ticket(crate::DesktopPermission::Pointer);
        assert!(pointer.active());
        s.revoke_agent();
        assert!(!pointer.active());
        assert_profile(false, false);
        assert_eq!(s.cursor_enabled(), crate::agent_cursor::enabled());
    }
    s.begin_shutdown();
    assert!(
        !s.shared
            .extras
            .ticket(crate::DesktopPermission::Pointer)
            .active()
    );
    drop((s, other));
    for path in [root, other_root] {
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
#[ignore = "build the private_desktop_fixture example first"]
fn launch_with_arguments_and_request_close() {
    let (root, s) = fixture(Mode::Unlock);
    let exe = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/private_desktop_fixture.exe");
    assert!(exe.is_file());
    s.approve_app_local(&exe).unwrap();
    assert_eq!(
        call(
            &s,
            "agent_app",
            json!({"operation":"start_background","args":["unexpected"]})
        )["isError"],
        true
    );
    s.enable_mode_desktop().unwrap();
    let started = ok(
        &s,
        "agent_app",
        json!({"operation":"start_background","path":exe,"args":["test","a b","Привет"]}),
    );
    let id = &started["session_id"];
    let mut found = false;
    for _ in 0..50 {
        let windows = ok(
            &s,
            "agent_app",
            json!({"operation":"windows","session_id":id}),
        );
        if windows["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "locMCP private desktop fixture")
        {
            found = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    assert!(found, "Private fixture window did not appear");
    let close = ok(
        &s,
        "agent_app",
        json!({"operation":"close","session_id":id}),
    );
    assert_eq!(close["requested_windows"], 1);
    for _ in 0..50 {
        let list = ok(&s, "agent_app", json!({"operation":"list"}));
        if list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["active_processes"] == 0)
        {
            drop(s);
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    panic!("WM_CLOSE did not close the fixture");
}

#[test]
fn incremental_read_tracks_prefix_rotation_and_reset() {
    let (root, s) = fixture(Mode::Read);
    let file = root.join("log.txt");
    std::fs::write(&file, "a\nб").unwrap();
    let read = |a: Value| call(&s, "workspace_read", a);
    let first = read(json!({"path":"log.txt","incremental":true,"tail_lines":1}));
    assert_eq!(first["content"][0]["text"], "б");
    let args = |r: &Value| json!({"path":"log.txt","cursor":r["structuredContent"]["next_cursor"]});
    let idle = read(args(&first));
    assert_eq!(idle["structuredContent"]["status"], "unchanged");
    assert_eq!(idle["content"][0]["text"], "");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all("🙂\r\n".as_bytes())
        .unwrap();
    let more = read(args(&idle));
    assert_eq!(more["content"][0]["text"], "🙂\r\n");
    assert_eq!(more["structuredContent"]["status"], "appended");
    assert_eq!(more["structuredContent"]["next_offset"], 10);
    std::fs::write(&file, "new content longer than before").unwrap();
    let reset = read(args(&more));
    assert_eq!(reset["structuredContent"]["status"], "reset");
    assert_eq!(
        reset["content"][0]["text"],
        "new content longer than before"
    );
    std::fs::rename(&file, root.join("old.txt")).unwrap();
    std::fs::write(&file, "new content longer than before!").unwrap();
    let rotated = read(args(&reset));
    assert_eq!(rotated["structuredContent"]["status"], "reset");
    std::fs::write(&file, "").unwrap();
    assert_eq!(read(args(&rotated))["structuredContent"]["status"], "reset");
    let mut bad = args(&first);
    bad["path"] = json!("old.txt");
    assert_eq!(read(bad)["isError"], true);
    assert_eq!(
        read(json!({"path":"log.txt","incremental":true,"end_line":2}))["isError"],
        true
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn smart_search_groups_and_counts() {
    let (root, s) = fixture(Mode::Read);
    std::fs::write(
        root.join("a.TXT"),
        "before\nhit HIT\nmiddle\nHit\nafter\nx\ny\nhit\n",
    )
    .unwrap();
    std::fs::write(root.join("b.rs"), "hit\n").unwrap();
    let search = |mut a: Value| {
        a["kind"] = json!("content");
        a["query"] = json!("hit");
        ok(&s, "workspace_search", a)
    };
    let r = search(json!({"extensions":[".txt"],"context_lines":1}));
    assert_eq!(r["matches"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(r["matches"][0]["match_lines"], json!([2, 4]));
    assert_eq!(
        r["matches"][0]["preview"],
        "before\nhit HIT\nmiddle\nHit\nafter"
    );
    assert_eq!(r["matches"][1]["preview"], "y\nhit");
    let r = search(json!({"output":"count","extensions":["txt"],"limit":1}));
    assert_eq!(r["count"], 4);
    assert_eq!(r["matching_lines"], 3);
    assert_eq!(r["matched_files"], 1);
    assert!(r.get("matches").is_none());
    assert_eq!(search(json!({"output":"count","regex":true}))["count"], 5);
    let r = search(json!({"output":"files"}));
    assert_eq!(r["matches"].as_array().unwrap().len(), 2);
    assert!(r["matches"][0].get("preview").is_none());
    assert_eq!(search(json!({}))["matches"].as_array().unwrap().len(), 4);
    assert_eq!(
        call(
            &s,
            "workspace_search",
            json!({"kind":"content","query":"hit","context_lines":11})
        )["isError"],
        true
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn line_edits_use_one_original_version() {
    let (root, s) = fixture(Mode::Write);
    let path = root.join("a.txt");
    let initial = "\u{feff}one\r\ntwo\r\nthree\r\nfour\r\nfive";
    std::fs::write(&path, initial).unwrap();
    let prepare = |edits: Value| {
        let r = call(&s, "workspace_read", json!({"path":"a.txt","end_line":1}));
        json!({"path":"a.txt","observation_id":r["structuredContent"]["observation_id"],"edits":edits})
    };
    let bad = prepare(
        json!([{"op":"delete","start_line":1,"end_line":3},{"op":"replace","start_line":3,"text":"x"}]),
    );
    assert_eq!(call(&s, "workspace_edit", bad)["isError"], true);
    let invalid = prepare(json!([{"op":"delete","start_line":1},{"op":"delete","start_line":42}]));
    assert_eq!(call(&s, "workspace_edit", invalid)["isError"], true);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    let edits = prepare(json!([
        {"op":"delete","start_line":4},
        {"op":"insert_after","start_line":1,"text":"вставка"},
        {"op":"replace","start_line":2,"end_line":3,"text":"new"}
    ]));
    assert_eq!(
        call(&s, "workspace_edit", edits.clone())["content"][0]["text"],
        "File edited"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "\u{feff}one\r\nвставка\r\nnew\r\nfive"
    );
    assert_eq!(call(&s, "workspace_edit", edits)["isError"], true);
    let stale = prepare(json!([{"op":"delete","start_line":1}]));
    std::fs::write(&path, "changed").unwrap();
    assert_eq!(call(&s, "workspace_edit", stale)["isError"], true);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed");
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn partial_read_ranges_and_legacy_response() {
    let (root, s) = fixture(Mode::Read);
    let path = root.join("data.txt");
    let original = "Я🙂A\r\n\r\nthird\nend";
    std::fs::write(&path, original).unwrap();
    let read = |mut a: Value| {
        a["path"] = json!("data.txt");
        call(&s, "workspace_read", a)
    };
    let full = read(json!({}));
    assert_eq!(full["content"][0]["text"], original);
    assert!(full["structuredContent"].get("range").is_none());
    for (args, expected) in [
        (json!({"end_line":1}), "Я🙂A\r\n"),
        (json!({"start_line":2,"end_line":3}), "\r\nthird\n"),
        (json!({"start_line":4}), "end"),
        (json!({"start_line":5}), ""),
        (json!({"tail_lines":2}), "third\nend"),
        (json!({"tail_lines":99}), original),
        (json!({"start_char":2,"end_char":3}), "🙂A"),
        (json!({"end_char":2}), "Я🙂"),
        (json!({"start_char":14,"end_char":90}), "end"),
        (json!({"start_char":99}), ""),
    ] {
        let r = read(args.clone());
        assert_eq!(r["content"][0]["text"], expected, "{args} {r}");
        assert_eq!(
            serde_json::from_str::<Value>(r["content"][1]["text"].as_str().unwrap()).unwrap(),
            r["structuredContent"]
        );
        assert!(r["structuredContent"]["observation_id"].is_string());
    }
    for args in [
        json!({"start_line":0}),
        json!({"end_line":-1}),
        json!({"tail_lines":null}),
        json!({"tail_lines":1,"start_line":1}),
        json!({"start_char":1,"end_line":3}),
        json!({"start_line":3,"end_line":2}),
        json!({"end_char":1.5}),
        json!({"start_char":"2"}),
    ] {
        assert_eq!(read(args)["isError"], true);
    }
    std::fs::write(&path, "").unwrap();
    assert_eq!(
        read(json!({"tail_lines":2}))["structuredContent"]["range"],
        json!({"unit":"line","start":null,"end":null,"total":0})
    );
    std::fs::write(&path, "one\ntwo\n").unwrap();
    assert_eq!(read(json!({"tail_lines":1}))["content"][0]["text"], "two\n");
    std::fs::write(&path, [0xff]).unwrap();
    assert_eq!(read(json!({"end_line":1}))["isError"], true);
    std::fs::write(&path, "x".repeat(1024 * 1024 + 1)).unwrap();
    assert_eq!(read(json!({"end_char":1}))["isError"], true);
    std::fs::write(&path, "123456789\n".repeat(10_000)).unwrap();
    let r = read(json!({"start_line":100,"end_line":129}));
    assert_eq!(r["content"][0]["text"], "123456789\n".repeat(30));
    assert_eq!(
        r["structuredContent"]["range"],
        json!({"unit":"line","start":100,"end":129,"total":10000})
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn partial_read_guard_covers_unseen_text() {
    let (root, s) = fixture(Mode::Write);
    let path = root.join("data.txt");
    std::fs::write(&path, "first\nsecond\n").unwrap();
    let edit = || {
        let r = call(
            &s,
            "workspace_read",
            json!({"path":"data.txt","tail_lines":1}),
        );
        json!({"path":"data.txt","expected":r["content"][0]["text"],"replacement":"done\n",
            "scope":"fragment","observation_id":r["structuredContent"]["observation_id"]})
    };
    let stale = edit();
    std::fs::write(&path, "changed\nsecond\n").unwrap();
    assert_eq!(call(&s, "workspace_edit", stale)["isError"], true);
    let current = edit();
    assert_eq!(
        call(&s, "workspace_edit", current.clone())["content"][0]["text"],
        "File edited"
    );
    assert_eq!(call(&s, "workspace_edit", current)["isError"], true);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed\ndone\n");
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exact_fragment_edits_preserve_bytes_and_consumption() {
    let (root, s) = fixture(Mode::Write);
    let path = root.join("sample.txt");
    let before = "\u{feff}строка\r\nнастройка=42\r\nяяя\r\n";
    std::fs::write(&path, before).unwrap();
    let prepare = |old: &str, new: &str| {
        let id=call(&s,"workspace_read",json!({"path":"sample.txt"}))["structuredContent"]["observation_id"].clone();
        json!({"scope":"fragment","path":"sample.txt","expected":old,"replacement":new,"observation_id":id})
    };
    for value in ["", "яя", "нет совпадения", "\r\n"] {
        assert_eq!(
            call(&s, "workspace_edit", prepare(value, "err"))["isError"],
            true
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }
    let edit = prepare("настройка=42", "настройка=5");
    assert_eq!(
        call(&s, "workspace_edit", edit.clone())["content"][0]["text"],
        "File edited"
    );
    assert_eq!(call(&s, "workspace_edit", edit)["isError"], true);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        before.replace("42", "5")
    );
    let stale = prepare("строка", "новая");
    std::fs::write(&path, before).unwrap();
    assert_eq!(call(&s, "workspace_edit", stale)["isError"], true);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn interactive_input_matches_new_output_and_does_not_replay() {
    let (root, s) = fixture(Mode::Full);
    let p = ok(
        &s,
        "terminal_start",
        json!({"command":"1..3 | ForEach-Object { $line=[Console]::ReadLine(); [Console]::WriteLine(('reply{0}-{1}' -f $_,$line)) }","temp_mode":"inherit"}),
    );
    let id = &p["session_id"];
    let interact = |text: &str, pattern: &str, ms: u64| json!({"session_id":id,"text":text,"wait_for_prompt":pattern,"timeout_ms":ms});
    assert_eq!(
        call(&s, "terminal_interact", interact("invalid", "", 500))["isError"],
        true
    );
    let first = ok(&s, "terminal_interact", interact("one", "reply1-one", 3500));
    assert_eq!(first["status"], "prompt", "{first}");
    let second = ok(&s, "terminal_interact", interact("two", "reply1-one", 300));
    assert_eq!(second["status"], "timeout", "{second}");
    assert_eq!(second["queued"], true);
    assert!(!second["output"].as_str().unwrap().contains("reply1-one"));
    let third = ok(
        &s,
        "terminal_interact",
        interact("three", "reply3-three", 1500),
    );
    assert_eq!(third["status"], "prompt", "{third}");
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires the dedicated examples/agent_fixture.ps1 window"]
fn windows_feedback_and_mixed_batch() {
    let (root, s) = fixture(Mode::Full);
    let title = std::env::var("LOCMCP_TEST_WINDOW").unwrap();
    assert!(title.starts_with("locMCP-p0-fixture-"));
    let id = s
        .add_agent_local(title.clone(), false, false, false)
        .unwrap();
    let snap = ok(&s, "agent_snapshot", json!({"session_id":id}));
    let reference = |v: &Value| {
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "Fixture edit")
            .unwrap()["reference"]
            .clone()
    };
    let edit = reference(&snap);
    let views = ok(&s, "agent_surfaces", json!({"session_id":id}));
    assert!(views["surfaces"].is_array());
    let failed = call(
        &s,
        "agent_action",
        json!({"reference":edit,"action":"set_value","value":"bad","observe_after":"both"}),
    );
    assert_eq!(failed["isError"], true);
    let v = ok(
        &s,
        "agent_action",
        json!({"reference":edit,"action":"set_value","value":"changed",
        "expect":{"condition":"text","text":"Fixture text: changed","timeout_ms":2000},"observe_after":"tree"}),
    );
    assert_eq!(v["verified"], true);
    let fresh = reference(&v["snapshot"]);
    assert_ne!(fresh, edit);
    let batch = ok(
        &s,
        "agent_action_batch",
        json!({"steps":[
        {"reference":fresh,"action":"get","property":"value"},
        {"reference":fresh,"action":"set_value","value":"next"},
        {"reference":fresh,"action":"get","property":"value"},
        {"reference":fresh,"action":"is","property":"enabled"}],
        "expect":{"condition":"element","name":"Fixture edit","property":"enabled"},"observe_after":"tree"}),
    );
    assert_eq!(batch["completed"], 4);
    assert_eq!(batch["results"][0]["value"], "changed");
    assert_eq!(batch["results"][2]["value"], "next");
    assert_eq!(batch["results"][3]["value"], true);
    let next = reference(&batch["snapshot"]);
    let timed = call(
        &s,
        "agent_action",
        json!({"reference":next,"action":"set_value","value":"last",
        "expect":{"condition":"text","text":"never matched","timeout_ms":150},"observe_after":"tree"}),
    );
    assert_eq!(timed["isError"], true);
    let timed: Value = serde_json::from_str(timed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(timed["delivery"], "delivered_unverified");
    assert_eq!(
        ok(
            &s,
            "agent_get",
            json!({"reference":reference(&timed["snapshot"]),"property":"value"})
        )["value"],
        "last"
    );
    let rejected = call(
        &s,
        "agent_action",
        json!({
            "reference":reference(&timed["snapshot"]), "action":"focus"
        }),
    );
    assert_eq!(rejected["isError"], true);
    s.revoke_agent_session(&id);
    let id = s
        .add_agent_local(title.clone(), true, false, false)
        .unwrap();
    let snap = ok(&s, "agent_snapshot", json!({"session_id":id}));
    let both = call(
        &s,
        "agent_action",
        json!({
            "session_id":id, "reference":reference(&snap), "action":"set_value",
            "value":"with image", "observe_after":"both"
        }),
    );
    assert_eq!(both["isError"], false);
    assert_eq!(both["content"][1]["mimeType"], "image/png");
    let observed: Value =
        serde_json::from_str(both["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_ne!(reference(&observed["snapshot"]), reference(&snap));
    let tree = &observed["snapshot"];
    let check = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "Fixture check")
        .unwrap()["reference"]
        .clone();
    let edit = reference(tree);
    let mixed = ok(
        &s,
        "agent_action_batch",
        json!({"steps":[
        {"action":"clear","reference":edit},
        {"action":"get","property":"value","reference":edit},
        {"action":"toggle","reference":check}
    ],"observe_after":"tree"}),
    );
    assert_eq!(mixed["completed"], 3);
    assert_eq!(mixed["results"][1]["value"], "");
    assert!(
        mixed["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Fixture checked")
    );
    let trace = ok(
        &s,
        "agent_trace",
        json!({"after_seq":0,"tool":"agent_action_batch"}),
    );
    assert_eq!(trace["entries"].as_array().unwrap().len(), 1);
    assert!(!trace.to_string().contains("Fixture"));
    let export = ok(
        &s,
        "agent_trace",
        json!({"operation":"export","session_id":id}),
    );
    assert_eq!(export["artifact"]["metadata"]["source"], "agent_trace");
    assert!(export["count"].as_u64().unwrap() > 0);
    ok(
        &s,
        "artifact_manage",
        json!({"operation":"remove","id":export["artifact"]["id"]}),
    );
    for op in [
        "agent_clipboard_read",
        "agent_clipboard_write",
        "agent_clipboard_clear",
    ] {
        let denied = call(&s, op, json!({"session_id":id}));
        assert_eq!(denied["isError"], true);
        assert!(
            denied["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not approved")
        );
    }
    s.enable_mode_desktop().unwrap();
    let apps = ok(&s, "agent_apps", json!({}));
    let found = apps["apps"].as_array().unwrap().iter().any(|a| {
        a["windows"].as_array().unwrap().iter().any(|w| {
            w["title"] == std::env::var("LOCMCP_TEST_WINDOW").unwrap() && w["window_id"].is_string()
        })
    });
    assert!(found);
    let result = ok(
        &s,
        "agent_action_batch",
        json!({"session_id":id,"sequence":[
        {"tool":"agent_window_info","arguments":{}},
        {"tool":"agent_find","arguments":{"name":"Fixture edit","exact":true}},
        {"tool":"agent_action","arguments":{"action":"set_value","reference":"$match","value":"sequence"}},
        {"tool":"agent_wait","arguments":{"condition":"text","text":"Fixture text: sequence","timeout_ms":2000}},
        {"tool":"agent_snapshot","arguments":{"limit":20}},
        {"tool":"agent_surfaces","arguments":{}}
    ],"observe_after":"tree"}),
    );
    assert_eq!(result["completed"], 6);
    assert!(result["snapshot"]["nodes"].is_array());
    let failed = call(
        &s,
        "agent_action_batch",
        json!({"session_id":id,"sequence":[
            {"tool":"agent_find","arguments":{"name":"missing","exact":true}},
            {"tool":"agent_action","arguments":{"action":"invoke","reference":"$match"}},
            {"tool":"agent_snapshot","arguments":{}}
        ]}),
    );
    assert_eq!(failed["isError"], true);
    let fail: Value = serde_json::from_str(failed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(fail["stopped_at"], 1);
    if let Ok(pid) = std::env::var("LOCMCP_TEST_PID") {
        let pid = pid.parse::<u32>().unwrap();
        s.revoke_agent();
        *s.shared.mode.lock().unwrap() = Mode::Unlock;
        s.enable_mode_desktop().unwrap();
        let apps = ok(&s, "agent_apps", json!({}));
        let app = apps["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["pid"] == pid)
            .unwrap();
        let windows = app["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0]["title"], title);
        let window = &windows[0]["window_id"];
        assert!(ok(&s, "agent_surfaces", json!({"scope":"desktop"}))["surfaces"].is_array());
        assert_eq!(
            call(
                &s,
                "agent_app",
                json!({"operation":"close","pid":pid+1,"window_id":window})
            )["isError"],
            true
        );
        let result = ok(
            &s,
            "agent_app",
            json!({"operation":"close","pid":pid,"window_id":window}),
        );
        assert_eq!(result["requested_windows"], 1);
    }
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn extension_file_cycle_and_permissions() {
    let (root, s) = fixture(Mode::Write);
    std::fs::write(root.join("item.txt"), "alpha").unwrap();
    let names: Vec<_> = catalog()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().collect::<std::collections::HashSet<_>>().len(),
        names.len()
    );
    let response = ok(&s, "policy_status", json!({"client_tools":names}));
    assert_eq!(response["connector_comparison"]["missing"], json!([]));
    for name in [
        "agent_step",
        "audio_capture",
        "audio_devices",
        "agent_interrupt",
        "agent_file_dialog",
        "process_monitor",
    ] {
        assert_eq!(call(&s, name, json!({}))["isError"], true);
    }
    let c = ok(&s, "workspace_checkpoint", json!({"paths":["item.txt"]}));
    let path = json!({"path":"item.txt"});
    let id = || ok(&s, "workspace_observe", path.clone())["observation_id"].clone();
    let mut edit = json!({"edits":[{"path":"item.txt","expected":"alpha","text":"beta","observation_id":id()}]});
    assert_eq!(ok(&s, "workspace_patch", edit.clone())["applied"], false);
    edit["apply"] = json!(true);
    assert_eq!(ok(&s, "workspace_patch", edit.clone())["applied"], true);
    assert_eq!(call(&s, "workspace_patch", edit)["isError"], true);
    assert_eq!(
        ok(
            &s,
            "workspace_diff",
            json!({"path":"item.txt","checkpoint_id":c["checkpoint_id"]})
        )["changed_lines"],
        1
    );
    ok(
        &s,
        "workspace_restore",
        json!({"files":[{"path":"item.txt","observation_id":id()}],"checkpoint_id":c["checkpoint_id"],"apply":true}),
    );
    assert_eq!(
        std::fs::read_to_string(root.join("item.txt")).unwrap(),
        "alpha"
    );
    assert_eq!(
        ok(&s, "workspace_hash", path)["sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    ok(
        &s,
        "workspace_archive",
        json!({"operation":"create","path":"one.zip","paths":["item.txt"]}),
    );
    ok(
        &s,
        "workspace_archive",
        json!({"operation":"extract","path":"one.zip","destination":"copy"}),
    );
    assert_eq!(
        std::fs::read_to_string(root.join("copy/item.txt")).unwrap(),
        "alpha"
    );
    assert_eq!(
        call(
            &s,
            "workspace_archive",
            json!({"operation":"extract","path":"one.zip","destination":"copy"})
        )["isError"],
        true
    );
    assert_eq!(
        ok(&s, "workspace_tree", json!({}))["entries"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn smart_wait_file_changes_and_visibility() {
    let (root, s) = fixture(Mode::Full);
    let path = root.join("watch.txt");
    std::fs::write(&path, "a").unwrap();
    let conditions = json!([
        {"kind":"file_updated","path":"watch.txt"},
        {"kind":"file_stable","path":"new.txt","stable_ms":300},
        {"kind":"exists","path":"new.txt"}
    ]);
    let first = ok(
        &s,
        "agent_watch",
        json!({"conditions":conditions,"timeout_ms":0}),
    );
    assert_eq!(first["conditions"], json!([false, false, false]));
    let other = root.join("new.txt");
    let writer = std::thread::spawn(move || {
        for i in 1..=4 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            std::fs::write(&path, vec![b'x'; i + 1]).unwrap();
            std::fs::write(&other, vec![b'y'; i]).unwrap();
        }
        std::time::Instant::now()
    });
    let result = ok(
        &s,
        "agent_watch",
        json!({"conditions":conditions,"timeout_ms":3500}),
    );
    let written = writer.join().unwrap();
    assert_eq!(result["conditions"], json!([true, true, true]));
    assert!(written.elapsed() >= std::time::Duration::from_millis(290));
    assert_eq!(
        ok(
            &s,
            "agent_watch",
            json!({"match":"any","conditions":conditions,"timeout_ms":0})
        )["matched"],
        true
    );
    assert_eq!(
        call(
            &s,
            "agent_watch",
            json!({"conditions":[{"kind":"file_stable","path":"watch.txt","stable_ms":10001}]})
        )["isError"],
        true
    );
    s.enable_mode_desktop().unwrap();
    let title = uuid::Uuid::new_v4().to_string();
    let absent = ok(
        &s,
        "agent_wait",
        json!({"condition":"window","title":title,"expected":false,"timeout_ms":1500}),
    );
    assert_eq!(absent["matched"], true, "{absent}");
    assert_eq!(absent["details"]["visible"], false);
    let legacy = ok(
        &s,
        "agent_wait",
        json!({"condition":"window","title":title,"timeout_ms":150}),
    );
    assert_eq!(legacy["matched"], false);
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn extension_watch_and_macro() {
    let (root, s) = fixture(Mode::Full);
    std::fs::write(root.join("one"), "test").unwrap();
    assert_eq!(
        ok(
            &s,
            "agent_watch",
            json!({"conditions":[{"kind":"exists","path":"one"}],"timeout_ms":0})
        )["matched"],
        true
    );
    assert_eq!(
        ok(
            &s,
            "agent_watch",
            json!({"conditions":[{"kind":"exists","path":"two"}],"timeout_ms":0})
        )["matched"],
        false
    );
    assert_eq!(
        ok(
            &s,
            "agent_macro",
            json!({"operation":"save","name":"inspect","sequence":[{"tool":"agent_window_info","arguments":{}}]})
        )["saved"],
        "inspect"
    );
    assert_eq!(
        ok(
            &s,
            "agent_macro",
            json!({"operation":"remove","name":"inspect"})
        )["removed"],
        true
    );
    for name in ["audio_route", "audio_capture", "agent_file_dialog"] {
        assert_eq!(call(&s, name, json!({}))["isError"], true);
    }
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn complete_catalog_and_scoped_endpoints() {
    let (root, mut s) = fixture(Mode::Read);
    let url = s.url.clone();
    let names = |s: &LocalServer| {
        let list = request(s, Some(s.token()), "tools/list", json!({})).1;
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                let props = &t["inputSchema"]["properties"];
                assert_eq!(props["activity_label"]["maxLength"], 96);
                assert_eq!(
                    props["activity_progress"]["required"],
                    json!(["current", "total"])
                );
                t["name"].as_str().unwrap().to_owned()
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let all = names(&s);
    assert_eq!(all.len(), 128);
    let diag = ok(
        &s,
        "connector_diagnostics",
        json!({"client_tools":all,"catalog_sha256":server_capabilities()["catalog_sha256"]}),
    );
    assert_eq!(diag["comparison"]["missing"], json!([]));
    assert_eq!(diag["full_catalog_matches"], true);
    assert!(ok(&s, "connector_diagnostics", json!({}))["comparison"].is_null());
    let found = ok(
        &s,
        "tool_search",
        json!({"query":"подсказка","category":"vision"}),
    );
    assert!(
        found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "agent_note" && v["allowed"] == false)
    );
    let schema = ok(
        &s,
        "tool_inspect",
        json!({"name":"agent_note","activity_label":"Checking","activity_progress":{"current":3,"total":5}}),
    );
    assert_eq!(schema["example_arguments"]["text"], "Example");
    assert_eq!(schema["tool"]["name"], "agent_note");
    assert_eq!(ok(&s, "tool_catalog", json!({}))["total"], 128);
    for n in [
        "workspace_copy",
        "workspace_delete",
        "workspace_sync",
        "workspace_replace_all",
    ] {
        let result = call(&s, n, json!({}));
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("access mode")
        );
    }
    for name in [
        "agent_key_hold",
        "agent_mouse_relative",
        "agent_input_sequence",
        "agent_mouse_hold",
        "agent_mouse_drag_relative",
        "agent_mouse_path",
        "agent_input_state",
        "agent_input_cancel",
        "agent_input_test",
    ] {
        let schema = ok(&s, "tool_inspect", json!({"name":name}));
        assert_eq!(schema["status"]["category"], "desktop");
        assert_eq!(schema["status"]["allowed"], false);
        assert_eq!(
            schema["tool"]["annotations"]["readOnlyHint"],
            name == "agent_input_state"
        );
        assert!(schema["example_arguments"]["session_id"].is_string());
        assert_eq!(
            call(&s, name, schema["example_arguments"].clone())["isError"],
            true
        );
    }
    assert_eq!(
        ok(&s, "tool_inspect", json!({"name":"agent_frame_sequence"}))["status"]["category"],
        "vision"
    );
    let mut union = std::collections::BTreeSet::new();
    for group in discovery::GROUPS {
        s.url = format!("{url}/{group}");
        let set = names(&s);
        println!("{group}: {}", set.len());
        assert!(set.len() <= 56 && set.contains("connector_diagnostics"));
        let d = ok(
            &s,
            "connector_diagnostics",
            json!({"client_tools":["policy_status"]}),
        );
        assert_eq!(d["expected_count"], set.len());
        assert_eq!(
            d["comparison"]["missing"].as_array().unwrap().len(),
            set.len() - 1
        );
        union.extend(set);
    }
    assert_eq!(all, union);
    s.url = format!("{url}/audio");
    assert_eq!(call(&s, "workspace_list", json!({}))["isError"], true);
    assert!(request(&s, None, "tools/list", json!({})).0.contains("401"));
    s.url = url;
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn bulk_workspace_roundtrip_and_conflicts() {
    use std::fs;
    let (root, s) = fixture(Mode::Write);
    fs::create_dir_all(root.join("a/nested")).unwrap();
    fs::write(root.join("a/item.txt"), "x x\r\n").unwrap();
    fs::write(root.join("a/nested/b.bin"), [0, 1, 2]).unwrap();
    let copy = json!({"source":"a","destination":"b"});
    ok(&s, "workspace_copy", copy.clone());
    assert_eq!(call(&s, "workspace_copy", copy)["isError"], true);
    assert_eq!(
        ok(&s, "workspace_compare", json!({"left":"a","right":"b"}))["differences"],
        json!([])
    );
    assert_eq!(
        ok(&s, "workspace_find_duplicates", json!({"path":"."}))["groups"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        ok(&s, "workspace_metadata", json!({"path":"a/item.txt"}))["line_endings"]["crlf"],
        1
    );
    let mut change =
        json!({"files":[{"path":"a/item.txt"},{"path":"b/item.txt"}],"find":"x","replace":"y"});
    let preview = ok(&s, "workspace_replace_all", change.clone());
    assert_eq!(preview["files"][0]["matches"], 2);
    assert_eq!(
        fs::read_to_string(root.join("a/item.txt")).unwrap(),
        "x x\r\n"
    );
    for i in 0..2 {
        change["files"][i]["observation_id"] = preview["files"][i]["observation_id"].clone();
    }
    change["apply"] = json!(true);
    ok(&s, "workspace_replace_all", change.clone());
    assert_eq!(preview["apply_args"], change);
    assert_eq!(
        fs::read_to_string(root.join("b/item.txt")).unwrap(),
        "y y\r\n"
    );
    fs::write(root.join("a/item.txt"), "x").unwrap();
    assert_eq!(call(&s, "workspace_replace_all", change)["isError"], true);
    fs::write(root.join("a/nested/b.bin"), [5, 0, 4]).unwrap();
    let mut sync = json!({"files":[{"source":"a/nested/b.bin","destination":"b/nested/b.bin"},{"source":"a/item.txt","destination":"other.txt"}]});
    let preview = ok(&s, "workspace_sync", sync.clone());
    assert!(!root.join("other.txt").exists());
    assert_eq!(preview["files"][0]["action"], "update");
    sync["apply"] = json!(true);
    for i in 0..2 {
        sync["files"][i]["source_sha256"] = preview["files"][i]["source_sha256"].clone();
    }
    sync["files"][0]["observation_id"] = preview["files"][0]["observation_id"].clone();
    assert_eq!(sync, preview["apply_args"]);
    ok(&s, "workspace_sync", sync);
    let retry = ok(
        &s,
        "workspace_sync",
        json!({"files":[{"source":"a/item.txt","destination":"b/item.txt"}]}),
    );
    fs::write(root.join("b/item.txt"), "manual").unwrap();
    assert_eq!(
        call(&s, "workspace_sync", retry["apply_args"].clone())["isError"],
        true
    );
    assert_eq!(fs::read(root.join("b/item.txt")).unwrap(), b"manual");
    assert_eq!(
        fs::read(root.join("b/nested/b.bin")).unwrap(),
        vec![5, 0, 4]
    );
    assert_eq!(fs::read(root.join("other.txt")).unwrap(), b"x");
    let obs = ok(&s, "workspace_observe", json!({"path":"other.txt"}));
    assert_eq!(
        call(
            &s,
            "workspace_delete",
            json!({"path":"other.txt","confirm":true,"observation_id":obs["observation_id"]})
        )["isError"],
        true
    );
    assert!(root.join("other.txt").exists());
    for (n, a) in [
        (
            "workspace_copy",
            json!({"source":"a","destination":"../escape"}),
        ),
        ("workspace_find_duplicates", json!({"path":".."})),
        ("workspace_delete", json!({"path":"other.txt"})),
        ("workspace_metadata", json!({"path":"../outside"})),
    ] {
        assert_eq!(call(&s, n, a)["isError"], true);
    }
    drop(s);
    fs::remove_dir_all(root).unwrap();
}
