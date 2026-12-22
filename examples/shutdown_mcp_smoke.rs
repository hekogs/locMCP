#[cfg(windows)]
fn main() {
    use locmcp_core::{
        policy::{Mode, Workspace},
        server::LocalServer,
    };
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        sync::{Arc, Mutex},
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    fn call(s: &LocalServer, name: &str, args: Value) -> Value {
        let address = s.url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        write!(socket,"POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",s.token(),body.len(),body).unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        let v: Value = serde_json::from_str(reply.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_ne!(v["result"]["isError"], true, "{v}");
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn start(s: &LocalServer) -> u32 {
        let id = call(
            s,
            "terminal_start",
            json!({"command":"Write-Output $PID; [Console]::ReadLine()"}),
        )["session_id"]
            .clone();
        for _ in 0..200 {
            let v = call(s, "terminal_read", json!({"session_id":id}));
            if let Some(pid) = v["output"]
                .as_str()
                .unwrap_or("")
                .lines()
                .find_map(|l| l.trim().parse::<u32>().ok())
            {
                return pid;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("No owned fixture process PID");
    }
    struct Handle(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    fn open(pid: u32) -> Handle {
        let h = unsafe { OpenProcess(0x00100000, 0, pid) };
        assert!(!h.is_null());
        let h = Handle(h);
        assert_eq!(unsafe { WaitForSingleObject(h.0, 0) }, WAIT_TIMEOUT);
        h
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|v| v == "--owned-crash-fixture") {
        let root = std::path::PathBuf::from(&args[2]);
        let server = LocalServer::start(
            Workspace::open(root).unwrap(),
            Arc::new(Mutex::new(Mode::Full)),
        )
        .unwrap();
        println!("{} {}", start(&server), server.url);
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    let root =
        std::env::temp_dir().join(format!("locmcp-shutdown-fixture-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let mut server = LocalServer::start(
        Workspace::open(&root).unwrap(),
        Arc::new(Mutex::new(Mode::Full)),
    )
    .unwrap();
    let h = open(start(&server));
    server.shutdown().unwrap();
    assert_eq!(unsafe { WaitForSingleObject(h.0, 3000) }, WAIT_OBJECT_0);
    assert!(!server.is_running());
    assert!(
        std::net::TcpStream::connect(
            server
                .url
                .trim_start_matches("http://")
                .trim_end_matches("/mcp")
        )
        .is_err()
    );
    server.shutdown().unwrap();
    println!("Graceful shutdown: owned terminal ended, listener closed, repeated shutdown safe.");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--owned-crash-fixture")
        .arg(&root)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let (pid, url) = line
        .trim()
        .split_once(' ')
        .expect("fixture PID and endpoint");
    let h = open(pid.parse().unwrap());
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(unsafe { WaitForSingleObject(h.0, 5000) }, WAIT_OBJECT_0);
    assert!(
        std::net::TcpStream::connect(url.trim_start_matches("http://").trim_end_matches("/mcp"))
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
    println!(
        "Forced process termination: owned terminal job ended and MCP listener closed without Rust Drop."
    );
}
#[cfg(not(windows))]
fn main() {}
