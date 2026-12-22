#[cfg(windows)]
fn main() -> Result<(), String> {
    use locmcp_core::{
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        sync::{Arc, Mutex},
    };
    fn tool(s: &LocalServer, name: &str, args: Value) -> Result<Value, String> {
        let addr = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut socket = std::net::TcpStream::connect(addr).map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(12)))
            .map_err(|e| e.to_string())?;
        let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        write!(socket,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).map_err(|e|e.to_string())?;
        let mut reply = String::new();
        socket
            .read_to_string(&mut reply)
            .map_err(|e| e.to_string())?;
        let r: Value =
            serde_json::from_str(reply.split_once("\r\n\r\n").ok_or("HTTP reply missing")?.1)
                .map_err(|e| e.to_string())?;
        let r = &r["result"];
        let t = r["content"][0]["text"].as_str().ok_or("No result")?;
        if r["isError"] == true {
            return Err(t.into());
        }
        serde_json::from_str(t).map_err(|e| e.to_string())
    }
    let params: Vec<String> = std::env::args().skip(1).collect();
    if !(params.len() == 4 || params.len() == 6 && params[4] == "--minimize-window")
        || params[0] != "--move"
    {
        println!(
            "Usage: desktop_cursor_check --move <exact desktop icon name> <screen x> <screen y> [--minimize-window <exact foreground window title>]"
        );
        return Ok(());
    }
    let target = &params[1];
    let x: i32 = params[2].parse().map_err(|_| "Invalid x")?;
    let y: i32 = params[3].parse().map_err(|_| "Invalid y")?;
    let root = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .join("workspace");
    let mut s = LocalServer::start(Workspace::open(&root)?, Arc::new(Mutex::new(Mode::Full)))?;
    locmcp_core::agent_cursor::set_enabled(true);
    let result = (|| {
        let id = s.add_agent_local("Program Manager".into(), false, true, false)?;
        let info = tool(&s, "agent_window_info", json!({"session_id":id}))?;
        println!("locMCP desktop info: {info}");
        if info["foreground"] != true && params.len() == 6 {
            let foreground = s.add_agent_local(params[5].clone(), false, true, false)?;
            let state = tool(&s, "agent_window_info", json!({"session_id":foreground}))?;
            if state["foreground"] != true {
                return Err(
                    "Selected window not foreground; no other windows will be changed".into(),
                );
            }
            tool(
                &s,
                "agent_window_action",
                json!({"session_id":foreground,"operation":"minimize"}),
            )?;
            s.revoke_agent_session(&foreground);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        if tool(&s, "agent_window_info", json!({"session_id":id}))?["foreground"] != true {
            tool(
                &s,
                "agent_window_action",
                json!({"session_id":id,"operation":"focus"}),
            )?;
            std::thread::sleep(std::time::Duration::from_millis(200));
            let focus = tool(&s, "agent_window_info", json!({"session_id":id}))?;
            println!("locMCP focus after request: {focus}");
            if focus["foreground"] != true {
                return Err("Desktop not foreground".into());
            }
        }
        let tree = tool(&s, "agent_snapshot", json!({"session_id":id}))?;
        let nodes = tree["nodes"].as_array().ok_or("No nodes")?;
        for node in nodes.iter().filter(|n| {
            n["name"].as_str().is_some_and(|v| {
                v.contains("locMCP") || v == "Program Manager" || v == "Рабочий стол"
            })
        }) {
            println!("locMCP node: {node}");
        }
        let source = nodes
            .iter()
            .find(|n| n["name"].as_str() == Some(target.as_str()))
            .ok_or("Desktop folder unavailable to locMCP")?;
        let r = tool(
            &s,
            "agent_action",
            json!({"session_id":id,"reference":source["reference"],"action":"drag_to_point","x":x,"y":y}),
        );
        println!("locMCP requested coordinate drag: {r:?}");
        r?;
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let after = tool(&s, "agent_snapshot", json!({"session_id":id}))?;
        println!(
            "Folder still present: {}",
            after["nodes"].as_array().is_some_and(|v| v
                .iter()
                .any(|n| n["name"].as_str() == Some(target.as_str())))
        );
        Ok::<(), String>(())
    })();
    s.revoke_agent();
    locmcp_core::agent_cursor::set_enabled(false);
    s.shutdown()?;
    result
}
#[cfg(not(windows))]
fn main() {}
