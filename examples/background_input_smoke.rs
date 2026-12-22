#![cfg_attr(windows, windows_subsystem = "console")]
#[cfg(windows)]
mod test {
    use locmcp_core::{
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        ptr::null_mut,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    static OLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if m == WM_COMMAND && (w & 0xffff) == 101 && l != 0 {
                SetWindowTextW(l as HWND, wide("Fixture clicked").as_ptr());
                return 0;
            }
            if m == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
            let old = OLD.load(std::sync::atomic::Ordering::Acquire);
            CallWindowProcW(
                Some(std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(old)),
                h,
                m,
                w,
                l,
            )
        }
    }
    fn fixture(title: &str) {
        unsafe {
            let h = CreateWindowExW(
                WS_EX_NOACTIVATE,
                wide("STATIC").as_ptr(),
                wide(title).as_ptr(),
                WS_OVERLAPPEDWINDOW,
                10,
                10,
                430,
                370,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            assert!(!h.is_null());
            OLD.store(
                SetWindowLongPtrW(h, GWLP_WNDPROC, proc as *const () as isize),
                std::sync::atomic::Ordering::Release,
            );
            let child = |class: &str, title: &str, style: u32, x, y, w, height, id| {
                CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    wide(title).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    w,
                    height,
                    h,
                    id as usize as HMENU,
                    null_mut(),
                    null_mut(),
                )
            };
            assert!(!child("BUTTON", "Fixture button", WS_TABSTOP, 10, 10, 160, 30, 101).is_null());
            let edit = child(
                "EDIT",
                "abcDEFghi",
                WS_BORDER | WS_TABSTOP,
                10,
                50,
                300,
                30,
                102,
            );
            assert!(!edit.is_null());
            SendMessageW(edit, 0x00b1, 3, 6);
            let secret = child(
                "EDIT",
                "test-password",
                WS_BORDER | 0x20,
                10,
                85,
                250,
                24,
                103,
            );
            assert!(!secret.is_null());
            let list = child(
                "LISTBOX",
                "",
                WS_BORDER | WS_VSCROLL | WS_HSCROLL | 0x0001,
                10,
                120,
                340,
                150,
                104,
            );
            assert!(!list.is_null());
            for i in 0..60 {
                SendMessageW(
                    list,
                    0x0180,
                    0,
                    wide(&format!(
                        "Fixture row {i:02} -- long text for horizontal scroll"
                    ))
                    .as_ptr() as isize,
                );
            }
            SendMessageW(list, 0x0194, 1500, 0);
            ShowWindow(h, SW_SHOWNOACTIVATE);
            SetWindowPos(
                h,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn tool(s: &LocalServer, name: &str, args: Value) -> Value {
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
        let v = tool(s, name, args);
        assert_ne!(v["isError"], true, "{name}: {v}");
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn state() -> (usize, i32, i32) {
        unsafe {
            let mut p: POINT = std::mem::zeroed();
            assert_ne!(GetCursorPos(&mut p), 0);
            (GetForegroundWindow() as usize, p.x, p.y)
        }
    }
    pub fn run() {
        let args: Vec<_> = std::env::args().collect();
        if args.get(1).map(String::as_str) == Some("--fixture") {
            fixture(&args[2]);
            return;
        }
        let title = format!(
            "locMCP background fixture {}",
            uuid::Uuid::new_v4().simple()
        );
        let child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--fixture", &title])
                .spawn()
                .unwrap(),
        );
        let mut h = null_mut();
        for _ in 0..60 {
            h = unsafe { FindWindowW(null_mut(), wide(&title).as_ptr()) };
            if !h.is_null() && unsafe { IsWindowVisible(h) } != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!h.is_null());
        assert_ne!(
            unsafe { GetForegroundWindow() },
            h,
            "Fixture must not be foreground"
        );
        let root = std::env::temp_dir().join(format!("locmcp-bg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let mut s = LocalServer::start(
            Workspace::open(&root).unwrap(),
            Arc::new(Mutex::new(Mode::Full)),
        )
        .unwrap();
        let id = s
            .add_agent_local(title.clone(), false, false, false)
            .unwrap();
        let mut sibling = LocalServer::start(
            Workspace::open(&root).unwrap(),
            Arc::new(Mutex::new(Mode::Full)),
        )
        .unwrap();
        let sibling_id = sibling.add_agent_local(title, false, false, false).unwrap();
        let snap = || ok(&s, "agent_snapshot", json!({"session_id":id}));
        let find = |tree: &Value, kind: i64, action: &str| {
            tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| {
                    n["control_type"] == kind
                        && n["actions"].as_array().unwrap().iter().any(|a| a == action)
                })
                .unwrap_or_else(|| panic!("No {kind}/{action}: {tree}"))
                .clone()
        };
        let action = |reference: &Value, op: &str, delta: Option<i32>, value: Option<&str>| {
            let before = state();
            assert_ne!(before.0, h as usize);
            let v = ok(
                &s,
                "agent_action",
                json!({"session_id":id,"reference":reference,"action":op,"delta":delta,"value":value}),
            );
            assert_eq!(state(), before, "Foreground/cursor changed for {op}");
            v
        };
        let sibling_tree = ok(&sibling, "agent_snapshot", json!({"session_id":sibling_id}));
        let sibling_ref = find(&sibling_tree, 50000, "click")["reference"].clone();
        let t = snap();
        assert!(!t.to_string().contains("test-password"));
        let button = find(&t, 50000, "click");
        let x = (button["bounds"][0].as_i64().unwrap() + button["bounds"][2].as_i64().unwrap()) / 2
            - t["window_bounds"][0].as_i64().unwrap();
        let y = (button["bounds"][1].as_i64().unwrap() + button["bounds"][3].as_i64().unwrap()) / 2
            - t["window_bounds"][1].as_i64().unwrap();
        let before = state();
        let v = ok(
            &s,
            "agent_action",
            json!({"session_id":id,"reference":t["id"],"action":"click_at","x":x,"y":y}),
        );
        assert_eq!(v["transport"], "uia_invoke");
        assert_eq!(state(), before);
        let stale = tool(
            &sibling,
            "agent_action",
            json!({"session_id":sibling_id,"reference":sibling_ref,"action":"click"}),
        );
        assert_eq!(stale["isError"], true);
        assert!(stale.to_string().contains("STALE_REF"), "{stale}");
        assert_eq!(state(), before);
        sibling.revoke_agent();
        sibling.shutdown().unwrap();
        println!("Coordinate click and cross-endpoint stale observation rejection passed.");
        std::thread::sleep(Duration::from_millis(100));
        let t = snap();
        assert!(
            t["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["name"] == "Fixture clicked")
        );
        let edit = find(&t, 50004, "type_text");
        assert_eq!(
            action(&edit["reference"], "type_text", None, Some("XYZ"))["transport"],
            "native_edit"
        );
        let t = snap();
        let edit = find(&t, 50004, "set_value");
        assert_eq!(
            action(&edit["reference"], "set_value", None, Some("replacement"))["transport"],
            "uia_value"
        );
        let t = snap();
        let list = find(&t, 50008, "scroll");
        let before = list["scroll_position"]["vertical_percent"]
            .as_f64()
            .unwrap();
        assert_eq!(
            action(&list["reference"], "wheel", Some(-240), None)["transport"],
            "uia_scroll"
        );
        let t = snap();
        let list = find(&t, 50008, "scroll");
        let after = list["scroll_position"]["vertical_percent"]
            .as_f64()
            .unwrap();
        assert!(after > before, "Vertical scroll did not change");
        assert_eq!(
            action(&list["reference"], "scroll", Some(120), None)["transport"],
            "uia_scroll"
        );
        let t = snap();
        let list = find(&t, 50008, "scroll_horizontal");
        let before = list["scroll_position"]["horizontal_percent"]
            .as_f64()
            .unwrap();
        assert_eq!(
            action(&list["reference"], "scroll_horizontal", Some(-120), None)["transport"],
            "uia_scroll"
        );
        let t = snap();
        let list = find(&t, 50008, "scroll_horizontal");
        assert!(
            list["scroll_position"]["horizontal_percent"]
                .as_f64()
                .unwrap()
                > before
        );
        let before = state();
        let denied = tool(
            &s,
            "agent_action",
            json!({"session_id":id,"reference":list["reference"],"action":"double_click"}),
        );
        assert_eq!(denied["isError"], true);
        assert_eq!(state(), before);
        s.revoke_agent();
        s.shutdown().unwrap();
        drop(child);
        std::fs::remove_dir_all(root).unwrap();
        println!(
            "Background click, selection-aware native edit, value replacement, vertical wheel/scroll, horizontal scroll, physical grant denial: foreground and hardware pointer unchanged."
        );
    }
}
#[cfg(windows)]
fn main() {
    test::run();
}
#[cfg(not(windows))]
fn main() {}
