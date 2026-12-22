#[cfg(windows)]
mod win {
    use locmcp_core::{
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{Read, Write},
        os::windows::process::CommandExt,
        process::{Child, Command},
        ptr::{null, null_mut},
        sync::{
            Arc, Mutex,
            atomic::{AtomicIsize, Ordering},
        },
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

    const FIRST: &str = "ALPHA BRAVO";
    const SECOND: &str = "DELTA ECHO";
    const RUSSIAN: &str = "ПРОВЕРКА ОКНА";
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
    static CLAMP_PLACEMENT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    unsafe fn paint(hwnd: HWND, dc: HDC) {
        unsafe {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            FillRect(dc, &rc, GetStockObject(WHITE_BRUSH) as _);
            let face = wide("Segoe UI");
            let font = CreateFontW(-36, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr());
            let prev = SelectObject(dc, font as _);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, 0);
            for (y, label) in [(12, FIRST), (86, SECOND), (158, RUSSIAN)] {
                let text = wide(label);
                TextOutW(dc, 20, y, text.as_ptr(), (text.len() - 1) as i32);
            }
            if !font.is_null() {
                SelectObject(dc, prev);
                DeleteObject(font as _);
            }
        }
    }

    unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    paint(hwnd, dc);
                    EndPaint(hwnd, &ps);
                    0
                }
                WM_PRINT | WM_PRINTCLIENT => {
                    paint(hwnd, w as HDC);
                    0
                }
                WM_WINDOWPOSCHANGING if CLAMP_PLACEMENT.load(Ordering::Acquire) && l != 0 => {
                    let position = &mut *(l as *mut WINDOWPOS);
                    if position.flags & SWP_NOSIZE == 0 && position.cx == 777 {
                        position.cx = 540;
                    }
                    DefWindowProcW(hwnd, msg, w, l)
                }
                WM_TIMER if w == 2 => {
                    if let Ok(title) = fs::read_to_string("wait-rename") {
                        let _ = fs::remove_file("wait-rename");
                        SetWindowTextW(hwnd, wide(&title).as_ptr());
                    }
                    if fs::remove_file("wait-change").is_ok() {
                        let label = GetDlgItem(hwnd, 112);
                        SetWindowTextW(label, wide("Result arrived").as_ptr());
                        SendMessageW(GetDlgItem(hwnd, 110), BM_SETCHECK, 0, 0);
                    }
                    if fs::remove_file("wait-hide").is_ok() {
                        ShowWindow(hwnd, SW_HIDE);
                    }
                    if fs::remove_file("wait-close").is_ok() {
                        DestroyWindow(hwnd);
                    }
                    0
                }
                WM_TIMER | WM_CLOSE => {
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    0
                }
                _ => {
                    let old = ORIGINAL.load(Ordering::Acquire);
                    if old == 0 {
                        return DefWindowProcW(hwnd, msg, w, l);
                    }
                    CallWindowProcW(
                        Some(std::mem::transmute::<
                            isize,
                            unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                        >(old)),
                        hwnd,
                        msg,
                        w,
                        l,
                    )
                }
            }
        }
    }
    fn fixture(title: &str, width: i32, ready: &str, controls: bool, scheduled: bool) {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                wide("STATIC").as_ptr(),
                wide(title).as_ptr(),
                WS_POPUP,
                0,
                0,
                width,
                220,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null(), "fixture window creation");
            let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, window as *const () as isize);
            assert_ne!(old, 0);
            ORIGINAL.store(old, Ordering::Release);
            if controls {
                let add = |class: &str, text: &str, style: u32, y: i32, id: usize| {
                    let handle = CreateWindowExW(
                        0,
                        wide(class).as_ptr(),
                        wide(text).as_ptr(),
                        WS_CHILD | WS_VISIBLE | style,
                        12,
                        y,
                        280,
                        28,
                        hwnd,
                        id as _,
                        null_mut(),
                        null(),
                    );
                    assert!(!handle.is_null(), "failed to create fixture child");
                    handle
                };
                let check = add(
                    "BUTTON",
                    "Enable updates",
                    BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                    4,
                    110,
                );
                SendMessageW(check, BM_SETCHECK, 1, 0);
                add("BUTTON", "Send report", WS_DISABLED, 36, 111);
                add("STATIC", "Read-only status", 0, 68, 112);
                add("EDIT", "plain input", WS_BORDER | WS_TABSTOP, 100, 113);
                add(
                    "EDIT",
                    "synthetic-secret-fixture",
                    WS_BORDER | WS_TABSTOP | ES_PASSWORD as u32,
                    132,
                    114,
                );
            }
            assert_ne!(
                SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    width,
                    220,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE
                ),
                0
            );
            UpdateWindow(hwnd);
            SetTimer(hwnd, 1, 120_000, None);
            if scheduled {
                SetTimer(hwnd, 2, 50, None);
            }
            fs::write(ready, b"ok").unwrap();
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn rpc(s: &LocalServer, method: &str, params: Value) -> Value {
        let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut sock = std::net::TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(40)))
            .unwrap();
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
        write!(sock, "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}", s.token(),body.len(),body).unwrap();
        let mut reply = String::new();
        sock.read_to_string(&mut reply).unwrap();
        serde_json::from_str(reply.split_once("\r\n\r\n").unwrap().1).unwrap()
    }
    fn tool(s: &LocalServer, name: &str, args: Value) -> Value {
        rpc(s, "tools/call", json!({"name":name, "arguments":args}))["result"].clone()
    }
    fn data(result: Value) -> Value {
        assert_ne!(result["isError"], true, "fixture call failed: {result}");
        serde_json::from_str(result["content"][0]["text"].as_str().expect("tool content")).unwrap()
    }
    fn denied(s: &LocalServer, args: Value) {
        let result = tool(s, "agent_ocr", args);
        assert_eq!(result["isError"], true, "expected OCR denial");
    }
    fn normalized(v: &Value) -> String {
        v["text"]
            .as_str()
            .expect("OCR text")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase()
    }
    fn run(russian: bool) {
        let root = std::env::current_dir().unwrap();
        assert!(
            !root.join("Logs").exists(),
            "fresh isolated executable directory required"
        );
        let title = format!("locMCP pixel fixture {}", uuid::Uuid::new_v4());
        let mut child = Owned(
            Command::new(std::env::current_exe().unwrap())
                .args(["--paint", &title])
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(8);
        while !root.join("ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "fixture did not become ready"
            );
            std::thread::sleep(Duration::from_millis(40));
        }
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut s = LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        let catalog = rpc(&s, "tools/list", json!({}));
        assert!(
            catalog["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "agent_ocr")
        );
        let plain = s
            .add_agent_local(title.clone(), false, false, false)
            .unwrap();
        denied(&s, json!({"session_id":plain}));
        s.revoke_agent_session(&plain);
        let id = s.add_agent_local(title, true, false, false).unwrap();
        denied(&s, json!({}));
        denied(&s, json!({"session_id":"not-a-fixture-session"}));
        let tree = data(tool(&s, "agent_snapshot", json!({"session_id":id})))
            .to_string()
            .to_uppercase();
        assert!(
            !tree.contains(FIRST) && !tree.contains(SECOND) && !tree.contains(RUSSIAN),
            "fixture accidentally exposes labels as UIA nodes"
        );
        let full = normalized(&data(tool(
            &s,
            "agent_ocr",
            json!({"session_id":id,"language":"en-US"}),
        )));
        assert!(
            full.contains(FIRST) && full.contains(SECOND),
            "unrecognized fixture words: {full}"
        );
        let crop = normalized(&data(tool(
            &s,
            "agent_ocr",
            json!({"session_id":id,"language":"en-US","region":{"x":4,"y":2,"width":438,"height":68}}),
        )));
        assert!(
            crop.contains(FIRST) && !crop.contains(SECOND) && !crop.contains(RUSSIAN),
            "crop leaked or missed words: {crop}"
        );
        if russian {
            let ru = normalized(&data(tool(
                &s,
                "agent_ocr",
                json!({"session_id":id,"language":"ru","region":{"x":4,"y":150,"width":450,"height":64}}),
            )));
            assert!(
                ru.contains(RUSSIAN) && !ru.contains(FIRST),
                "Russian recognition: {ru}"
            );
        }
        denied(
            &s,
            json!({"session_id":id,"region":{"x":600,"y":0,"width":300,"height":80}}),
        );
        denied(
            &s,
            json!({"session_id":id,"region":{"x":0,"y":0,"width":0,"height":80}}),
        );
        denied(&s, json!({"session_id":id,"language":"zz-ZZ"}));
        let trace = data(tool(&s, "agent_trace", json!({"session_id":id})))
            .to_string()
            .to_uppercase();
        assert!(!trace.contains(FIRST) && !trace.contains(SECOND) && !trace.contains(RUSSIAN));
        *mode.lock().unwrap() = Mode::Read;
        denied(&s, json!({"session_id":id}));
        s.revoke_agent_session(&id);
        *mode.lock().unwrap() = Mode::Full;
        denied(&s, json!({"session_id":id}));
        s.shutdown().unwrap();
        for name in ["audit.jsonl", "control-panel-error.log"] {
            let log = fs::read_to_string(root.join("Logs").join(name))
                .unwrap()
                .to_uppercase();
            assert!(!log.contains(FIRST) && !log.contains(SECOND) && !log.contains(RUSSIAN));
        }
        println!(
            "PASS: painted text absent from UIA, full and cropped offline English OCR, Russian requested={russian}, policy/session/language/bounds denials, no recognized words in trace or portable journals."
        );
    }
    fn run_window_id() {
        let root = std::env::current_dir().unwrap();
        let title = format!("locMCP duplicate window fixture {}", uuid::Uuid::new_v4());
        let spawn = |width: &str, ready: &str| {
            let mut child = Owned(
                Command::new(std::env::current_exe().unwrap())
                    .args(["--paint", &title, width, ready])
                    .creation_flags(0x08000000)
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(8);
            while !root.join(ready).is_file() {
                assert!(child.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(40));
            }
            child
        };
        let mut first = spawn("520", "first-ready");
        let second = spawn("620", "second-ready");
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut server =
            LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        server.enable_mode_desktop().unwrap();
        let list = |s: &LocalServer| {
            data(tool(s, "agent_windows", json!({})))["windows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["title"] == title)
                .map(|v| v["window_id"].as_str().unwrap().to_owned())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let deny = |s: &LocalServer, args: Value, code: &str| {
            let result = tool(s, "agent_open", args);
            assert_eq!(result["isError"], true, "{result}");
            assert!(
                result["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains(code),
                "{result}"
            );
        };
        let ids = list(&server);
        assert_eq!(ids.len(), 2);
        assert_eq!(list(&server), ids, "IDs must survive a fresh enumeration");
        deny(&server, json!({"title":title}), "AMBIGUOUS_TARGET");
        deny(&server, json!({}), "exactly one");
        let mut other =
            LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        other.enable_mode_desktop().unwrap();
        let other_ids = list(&other);
        assert!(ids.is_disjoint(&other_ids));
        let mut per_width = std::collections::BTreeMap::new();
        for id in &ids {
            deny(
                &server,
                json!({"title":title,"window_id":id}),
                "exactly one",
            );
            deny(&other, json!({"window_id":id}), "STALE_WINDOW_ID");
            let session = data(tool(&server, "agent_open", json!({"window_id":id})));
            assert_eq!(session["window_id"], *id);
            let sid = session["session_id"].as_str().unwrap();
            let width = data(tool(
                &server,
                "agent_window_info",
                json!({"session_id":sid}),
            ))["width"]
                .as_i64()
                .unwrap();
            per_width.insert(width, (id.as_str(), sid.to_owned()));
            assert_eq!(
                data(tool(&server, "agent_open", json!({"window_id":id})))["session_id"],
                sid
            );
        }
        let (dead, dead_session) = per_width.remove(&520).unwrap();
        let (live, live_session) = per_width.remove(&620).unwrap();
        assert!(per_width.is_empty());
        assert_ne!(dead_session, live_session);
        first.0.kill().unwrap();
        first.0.wait().unwrap();
        deny(&server, json!({"window_id":dead}), "STALE_WINDOW_ID");
        let refreshed = list(&server);
        assert_eq!(refreshed.len(), 1);
        assert!(refreshed.contains(live));
        assert_eq!(
            data(tool(&server, "agent_open", json!({"title":title})))["session_id"],
            live_session
        );
        *mode.lock().unwrap() = Mode::Read;
        deny(&server, json!({"window_id":live}), "Full or Unlock");
        server.revoke_agent();
        *mode.lock().unwrap() = Mode::Full;
        server.enable_mode_desktop().unwrap();
        deny(&server, json!({"window_id":live}), "STALE_WINDOW_ID");
        other.shutdown().unwrap();
        server.shutdown().unwrap();
        drop(second);
        println!(
            "PASS: two same-title windows select distinct verified widths; stable IDs, title compatibility, stale/foreign IDs and access revocation."
        );
    }

    fn run_inspection() {
        let root = std::env::current_dir().unwrap();
        let title = format!("locMCP inspection {}", uuid::Uuid::new_v4());
        let mut child = Owned(
            Command::new(std::env::current_exe().unwrap())
                .args(["--paint", &title, "620", "inspection-ready", "controls"])
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(8);
        while !root.join("inspection-ready").is_file() {
            assert!(child.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(40));
        }
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut s = LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        let sid = s.add_agent_local(title, false, false, false).unwrap();
        let run = |name: &str, mut args: Value| {
            args["session_id"] = json!(sid);
            tool(&s, name, args)
        };
        let list = rpc(&s, "tools/list", json!({}));
        for name in ["agent_snapshot", "agent_find", "agent_get", "agent_is"] {
            assert!(
                list["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["name"] == name)
            );
        }
        let ref_of = |tree: &Value, name: &str| -> String {
            tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["name"] == name)
                .expect("fixture element")["reference"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let snap = data(run("agent_snapshot", json!({})));
        assert!(!snap.to_string().contains("synthetic-secret-fixture"));
        let status = ref_of(&snap, "Read-only status");
        assert_eq!(
            data(run(
                "agent_get",
                json!({"reference":status,"property":"text"})
            ))["value"],
            "Read-only status"
        );
        let disabled = ref_of(&snap, "Send report");
        assert_eq!(
            data(run(
                "agent_is",
                json!({"reference":disabled,"property":"enabled"})
            ))["value"],
            false
        );
        let unsupported = data(run(
            "agent_is",
            json!({"reference":disabled,"property":"checked"}),
        ));
        assert!(unsupported["value"].is_null());
        assert_eq!(unsupported["supported"], false);
        let found = data(run(
            "agent_find",
            json!({"role":"check-box","name":"ENABLE Updates","exact":true}),
        ));
        assert_eq!(found["nodes"].as_array().unwrap().len(), 1, "{found}");
        let check = ref_of(&found, "Enable updates");
        let current = |property| {
            data(run(
                "agent_is",
                json!({"reference":check,"property":property}),
            ))
        };
        assert_eq!(current("checked")["value"], true);
        assert_eq!(current("visible")["value"], true);
        assert!(current("focused")["value"].is_boolean());
        let info = data(run(
            "agent_get",
            json!({"reference":check,"property":"states"}),
        ));
        assert_eq!(info["value"]["checked"], true);
        assert_eq!(
            data(run(
                "agent_get",
                json!({"reference":check,"property":"role"})
            ))["value"],
            "checkbox"
        );
        assert_eq!(
            data(run(
                "agent_get",
                json!({"reference":check,"property":"bounds"})
            ))["value"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            run("agent_get", json!({"reference":status}))["isError"],
            true
        );
        assert_ne!(
            run(
                "agent_action",
                json!({"reference":check,"action":"check","state":false})
            )["isError"],
            true
        );
        assert_eq!(
            run("agent_is", json!({"reference":check,"property":"checked"}))["isError"],
            true
        );
        let fresh = data(run("agent_find", json!({"query":"enable updates"})));
        let check = ref_of(&fresh, "Enable updates");
        assert_eq!(
            data(run(
                "agent_is",
                json!({"reference":check,"property":"checked"})
            ))["value"],
            false
        );
        let edits = data(run("agent_find", json!({"role":"Edit"})));
        assert_eq!(edits["nodes"].as_array().unwrap().len(), 1, "{edits}");
        let edit = &edits["nodes"][0];
        let reference = edit["reference"].as_str().unwrap();
        assert_eq!(
            data(run(
                "agent_get",
                json!({"reference":reference,"property":"value"})
            ))["value"],
            "plain input"
        );
        let id = data(run(
            "agent_get",
            json!({"reference":reference,"property":"automation_id"}),
        ))["value"]
            .as_str()
            .unwrap()
            .to_owned();
        let by_id = data(run("agent_find", json!({"automation_id":id})));
        assert_eq!(by_id["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(by_id["nodes"][0]["role"], "textfield");
        let visible = data(run(
            "agent_snapshot",
            json!({"interactive_only":true,"max_depth":4}),
        ));
        assert!(
            visible["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|n| !n["actions"].as_array().unwrap().is_empty())
        );
        let root_only = data(run("agent_snapshot", json!({"max_depth":0})));
        assert_eq!(root_only["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(
            run("agent_find", json!({"role":"not-a-role"}))["isError"],
            true
        );
        *mode.lock().unwrap() = Mode::Read;
        assert_eq!(
            run("agent_get", json!({"reference":reference}))["isError"],
            true
        );
        s.shutdown().unwrap();
        for log in ["audit.jsonl", "control-panel-error.log"] {
            let content = fs::read_to_string(root.join("Logs").join(log)).unwrap();
            assert!(
                !content.contains("plain input") && !content.contains("synthetic-secret-fixture")
            );
        }
        println!(
            "PASS: UIA roles, exact names, automation IDs, read-only refs and properties, checkbox true/false, unsupported state, protection and stale refs."
        );
    }

    fn run_wait() {
        let root = std::env::current_dir().unwrap();
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut server =
            LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        server.enable_mode_desktop().unwrap();
        let title = format!("locMCP wait fixture {}", uuid::Uuid::new_v4());
        let mut child = Owned(
            Command::new(std::env::current_exe().unwrap())
                .args(["--paint", &title, "620", "wait-ready", "scheduled"])
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );

        let wait = |args| data(tool(&server, "agent_wait", args));
        let opened = wait(
            json!({"condition":"event","event":"window_opened","title":title,"exact":true,"timeout_ms":3500}),
        );
        assert_eq!(opened["matched"], true, "{opened}");
        assert_eq!(opened["details"]["event"], "window_opened");
        let id = opened["details"]["window_id"].as_str().unwrap();
        let visible = wait(json!({"condition":"window","window_id":id,"timeout_ms":800}));
        assert_eq!(visible["matched"], true, "{visible}");
        let session = data(tool(&server, "agent_open", json!({"window_id":id})));
        let sid = session["session_id"].as_str().unwrap();
        let rename = format!("{title} renamed");
        std::thread::scope(|scope| {
            let rename = rename.clone();
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(550));
                fs::write("wait-rename", rename).unwrap();
            });
            let changed = wait(
                json!({"condition":"event","event":"window_title_changed","window_id":id,"timeout_ms":2500}),
            );
            assert_eq!(
                changed["details"]["event"], "window_title_changed",
                "{changed}"
            );
            assert!(
                changed["details"]["windows"][0]["title"]
                    .as_str()
                    .unwrap()
                    .ends_with(" renamed")
            );
        });
        let snap = data(tool(&server, "agent_snapshot", json!({"session_id":sid})));
        let checkbox = snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["role"] == "checkbox")
            .unwrap();
        let reference = checkbox["reference"].as_str().unwrap();
        let absent = wait(
            json!({"condition":"text","session_id":sid,"text":"nonexistent fixture string","timeout_ms":250}),
        );
        assert_eq!(absent["code"], "WAIT_TIMEOUT", "{absent}");
        assert_eq!(absent["matched"], false);
        let no_menu =
            wait(json!({"condition":"menu","session_id":sid,"expected":false,"timeout_ms":1000}));
        assert_eq!(no_menu["matched"], true, "{no_menu}");

        std::thread::scope(|scope| {
            let pending = scope.spawn(|| wait(json!({"condition":"text","session_id":sid,"text":"Result arrived","exact":true,"timeout_ms":2500})));
            std::thread::sleep(Duration::from_millis(240));
            let other = tool(&server, "agent_window_info", json!({"session_id":sid}));
            assert_ne!(other["isError"], true, "{other}");
            fs::write("wait-change", []).unwrap();
            let done = pending.join().unwrap();
            assert_eq!(done["matched"], true, "{done}");
            assert_eq!(done["details"]["count"], 1);
        });
        let checked = wait(
            json!({"condition":"element","session_id":sid,"reference":reference,"property":"checked","expected":false,"timeout_ms":1000}),
        );
        assert_eq!(checked["matched"], true, "{checked}");
        let by_role = wait(
            json!({"condition":"element","session_id":sid,"role":"checkbox","name":"Enable updates","property":"checked","expected":false,"timeout_ms":1000}),
        );
        assert_eq!(by_role["matched"], true, "{by_role}");
        let reject = tool(
            &server,
            "agent_wait",
            json!({"condition":"text","text":"Result arrived","timeout_ms":100}),
        );
        assert_eq!(reject["isError"], true);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                *mode.lock().unwrap() = Mode::Read;
            });
            let denied = tool(
                &server,
                "agent_wait",
                json!({"condition":"text","session_id":sid,"text":"never appears","timeout_ms":2200}),
            );
            assert_eq!(denied["isError"], true, "{denied}");
        });
        *mode.lock().unwrap() = Mode::Full;

        let new_id = wait(
            json!({"condition":"window","title":rename,"exact":true,"timeout_ms":800}),
        )["details"]["window_id"]
            .as_str()
            .unwrap()
            .to_owned();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(330));
                fs::write("wait-hide", []).unwrap();
            });
            let hidden = wait(
                json!({"condition":"event","event":"window_closed","window_id":new_id,"timeout_ms":800}),
            );
            assert_eq!(hidden["code"], "WAIT_TIMEOUT", "{hidden}");
        });
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(330));
                fs::write("wait-close", []).unwrap();
            });
            let closed = wait(
                json!({"condition":"event","event":"window_closed","window_id":new_id,"timeout_ms":2500}),
            );
            assert_eq!(closed["details"]["event"], "window_closed", "{closed}");
        });
        child.0.wait().unwrap();
        server.shutdown().unwrap();
        println!(
            "PASS: Windows wait on title/id, opened/renamed/closed events, hidden not closed, delayed UI text, element refs/roles, menu absent, timeout, mode downgrade, and an independent call during wait."
        );
    }

    fn run_window_control() {
        let root = std::env::current_dir().unwrap();
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mode = Arc::new(Mutex::new(Mode::Full));
        let mut server =
            LocalServer::start(Workspace::open(&workspace).unwrap(), mode.clone()).unwrap();
        server.enable_mode_desktop().unwrap();
        let title = format!("locMCP placement fixture {}", uuid::Uuid::new_v4());
        let mut child = Owned(
            Command::new(std::env::current_exe().unwrap())
                .args(["--paint", &title, "620", "placement-ready", "placement"])
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(8);
        while !root.join("placement-ready").exists() {
            assert!(child.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(40));
        }
        let list = data(tool(&server, "agent_windows", json!({})));
        let id = list["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["title"] == title)
            .unwrap()["window_id"]
            .as_str()
            .unwrap();
        let action = |mut args: Value| {
            args["window_id"] = json!(id);
            tool(&server, "agent_window_action", args)
        };
        let layout =
            json!({"operation":"set_bounds","x":37,"y":61,"width":500,"height":240,"headed":false});
        assert_eq!(
            action(layout.clone())["isError"],
            true,
            "window_id must not open a new grant"
        );
        let opened = data(tool(&server, "agent_open", json!({"window_id":id})));
        let sid = opened["session_id"].as_str().unwrap();
        let before = data(tool(
            &server,
            "agent_window_info",
            json!({"session_id":sid}),
        ));
        assert_eq!(before["visible"], true);
        assert_eq!(before["foreground"], false);
        assert_eq!(before["resizable"], true);
        assert_eq!(
            action(json!({"operation":"focus","headed":false}))["isError"],
            true
        );
        assert_eq!(
            action(json!({"operation":"close","headed":false}))["isError"],
            true
        );
        assert_eq!(
            action(json!({"operation":"resize","width":500,"height":240,"session_id":sid}))["isError"],
            true
        );

        let placed = data(action(layout.clone()));
        assert_eq!(
            placed["disposition"]["delivery"], "delivered_verified",
            "{placed}"
        );
        assert_eq!(placed["observed"]["x"], 37);
        assert_eq!(placed["observed"]["y"], 61);
        assert_eq!(placed["observed"]["width"], 500);
        assert_eq!(placed["observed"]["height"], 240);
        assert_eq!(placed["observed"]["foreground"], false);
        assert_eq!(placed["foreground_unchanged"], true);
        let unchanged = data(action(layout));
        assert_eq!(unchanged["requested"], false);
        assert_eq!(unchanged["verified"], true);
        assert_eq!(unchanged["reason"], "already_satisfied");
        let moved = data(tool(
            &server,
            "agent_window_action",
            json!({"operation":"move","session_id":sid,"x":54,"y":72}),
        ));
        assert_eq!(
            moved["disposition"]["delivery"], "delivered_verified",
            "{moved}"
        );
        assert_eq!(moved["observed"]["x"], 54);

        let clamped = data(action(
            json!({"operation":"resize","width":777,"height":260,"headed":false,"verify_ms":250}),
        ));
        assert_eq!(
            clamped["disposition"]["delivery"], "delivered_unverified",
            "{clamped}"
        );
        assert_eq!(clamped["disposition"]["retry"], "unsafe");
        assert_eq!(clamped["observed"]["width"], 540, "{clamped}");
        assert_eq!(clamped["observed"]["foreground"], false);

        let minimized = data(action(json!({"operation":"minimize","headed":false})));
        assert_eq!(minimized["verified"], true, "{minimized}");
        assert_eq!(minimized["observed"]["minimized"], true, "{minimized}");
        assert_eq!(minimized["foreground_unchanged"], true);
        assert_eq!(
            action(json!({"operation":"restore","headed":false}))["isError"],
            true
        );
        assert_eq!(
            action(
                json!({"operation":"set_bounds","x":37,"y":61,"width":500,"height":240,"headed":false})
            )["isError"],
            true
        );
        *mode.lock().unwrap() = Mode::Read;
        assert_eq!(
            action(json!({"operation":"minimize","headed":false}))["isError"],
            true
        );
        server.shutdown().unwrap();
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        println!(
            "PASS: MCP verified geometry without foreground changes, explicit window ID routing and grants, no-op, app-clamped resize readback, quiet minimize, headed/refusal and mode checks."
        );
    }

    pub fn main() {
        let args: Vec<_> = std::env::args().skip(1).collect();
        if args.first().is_some_and(|a| a == "--paint") {
            let width = args.get(2).map(|arg| arg.parse().unwrap()).unwrap_or(620);
            let ready = args.get(3).map(String::as_str).unwrap_or("ready");
            let scheduled = args.get(4).is_some_and(|v| v == "scheduled");
            CLAMP_PLACEMENT.store(
                args.get(4).is_some_and(|v| v == "placement"),
                Ordering::Release,
            );
            if scheduled {
                std::thread::sleep(Duration::from_millis(650));
            }
            fixture(
                &args[1],
                width,
                ready,
                scheduled || args.get(4).is_some_and(|v| v == "controls"),
                scheduled,
            );
            return;
        }
        let russian = args.iter().any(|a| a == "--russian");
        let window_id = args.iter().any(|a| a == "--window-id");
        let inspect = args.iter().any(|a| a == "--inspect-ui");
        let wait = args.iter().any(|a| a == "--wait-ui");
        let placement = args.iter().any(|a| a == "--window-control");
        if args.first().is_some_and(|a| a == "--isolated") {
            if window_id {
                run_window_id();
            } else if inspect {
                run_inspection();
            } else if wait {
                run_wait();
            } else if placement {
                run_window_control();
            } else {
                run(russian);
            }
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let root = exe
            .parent()
            .unwrap()
            .join(format!("ocr-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let copied = root.join("ocr-smoke.exe");
        let result = (|| -> std::io::Result<_> {
            fs::copy(&exe, &copied)?;
            let profile = root.join("profile");
            fs::create_dir(&profile)?;
            let mut cmd = Command::new(&copied);
            cmd.current_dir(&root)
                .env("LOCALAPPDATA", &profile)
                .arg("--isolated");
            if russian {
                cmd.arg("--russian");
            }
            if window_id {
                cmd.arg("--window-id");
            }
            if inspect {
                cmd.arg("--inspect-ui");
            }
            if wait {
                cmd.arg("--wait-ui");
            }
            if placement {
                cmd.arg("--window-control");
            }
            cmd.status()
        })();
        fs::remove_dir_all(&root).expect("clean up owned disposable test run");
        assert!(
            result.unwrap().success(),
            "isolated window/OCR smoke failed"
        );
    }
}
#[cfg(windows)]
fn main() {
    win::main();
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows-only OCR smoke; not run.");
}
