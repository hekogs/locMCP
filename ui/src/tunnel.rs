use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::{SocketAddrV4, TcpStream},
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::*, Threading::*},
};
type Result<T> = std::result::Result<T, String>;
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
fn error(label: &str) -> String {
    format!("{label}: {}", std::io::Error::last_os_error())
}
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn quoted(p: &Path) -> Result<String> {
    let s = p.to_str().ok_or("Invalid path")?;
    if s.contains(['"', '\0']) {
        return Err("Invalid path".into());
    }
    Ok(format!("\"{s}\""))
}
pub fn bundled_client() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe
        .parent()
        .ok_or("Bundled tunnel client is missing. Reinstall locMCP.")?;
    #[cfg(test)]
    let dir = if dir.file_name().is_some_and(|n| n == "deps") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    let base = dir.join("tunnel-client");
    let bundle = base.join(crate::bundle::VERSION);
    for folder in [&base, &bundle] {
        let m = fs::symlink_metadata(folder)
            .map_err(|_| "Bundled tunnel client is missing. Reinstall locMCP.")?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            return Err("Bundled tunnel client integrity check failed. Reinstall locMCP.".into());
        }
    }
    for (name, digest) in crate::bundle::FILES {
        crate::bundle::verify_file(&bundle.join(name), digest)
            .map_err(|_| "Bundled tunnel client integrity check failed. Reinstall locMCP.")?;
    }
    fs::canonicalize(bundle.join("tunnel-client.exe")).map_err(|e| e.to_string())
}
pub fn valid_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("tunnel_") else {
        return false;
    };
    let valid = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    if let Some((ns, tail)) = rest.split_once('_') {
        ns.len() == 4 && valid(ns) && tail.len() == 32 && valid(tail)
    } else {
        rest.len() == 32 && valid(rest)
    }
}
fn loopback_endpoint(url: &str) -> Option<SocketAddrV4> {
    let address = url
        .strip_prefix("http://")?
        .strip_suffix("/mcp")?
        .parse::<SocketAddrV4>()
        .ok()?;
    (address.ip().octets() == [127, 0, 0, 1] && address.port() != 0).then_some(address)
}
fn health_address(url: &str) -> Option<SocketAddrV4> {
    let address = url
        .trim()
        .strip_prefix("http://")?
        .trim_end_matches('/')
        .parse::<SocketAddrV4>()
        .ok()?;
    (address.ip().octets() == [127, 0, 0, 1] && address.port() != 0).then_some(address)
}
fn dir(p: &Path) -> Result<()> {
    match fs::create_dir(p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.to_string()),
    }
    let m = fs::symlink_metadata(p).map_err(|e| e.to_string())?;
    if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
        return Err("Redirected tunnel directory refused".into());
    }
    Ok(())
}
struct RunDir(PathBuf);
impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl RunDir {
    fn new() -> Result<Self> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
                .join("locMCP");
        dir(&base)?;
        let root = base.join("tunnel-runs");
        dir(&root)?;
        let path = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&path).map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
}
fn config(id: &str, url: &str, health: &Path) -> Result<serde_json::Value> {
    if !valid_id(id) || loopback_endpoint(url).is_none() {
        return Err("Invalid tunnel ID or local endpoint".into());
    }
    Ok(serde_json::json!({
        "config_version":1,
        "control_plane":{"base_url":"https://api.openai.com","tunnel_id":id,"api_key":"env:CONTROL_PLANE_API_KEY"},
        "mcp":{"server_urls":[{"channel":"main","url":url}],"extra_headers":{"Authorization":"env:LOCMCP_LOCAL_BEARER"},"discovery_extra_headers":{"Authorization":"env:LOCMCP_LOCAL_BEARER"},"max_concurrent_requests":2},
        "health":{"listen_addr":"127.0.0.1:0","url_file":health.to_str().ok_or("Invalid health path")?},
        "log":{"level":"warn","http_raw_unsafe":false,"file":health.with_file_name("client.log").to_str().ok_or("Invalid log path")?},
        "admin_ui":{"enabled":true,"open_browser":false,"log_buffer_events":2000}
    }))
}
struct OwnedProcess {
    job: Handle,
    process: Handle,
}
unsafe impl Send for OwnedProcess {}
impl OwnedProcess {
    fn launch(exe: &Path, line: &str, cwd: &Path, env: &mut [u16]) -> Result<Self> {
        let mut line = wide(std::ffi::OsStr::new(line));
        let exe = wide(exe.as_os_str());
        let cwd = wide(cwd.as_os_str());
        unsafe {
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(error("CreateJobObject"));
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(error("Set job limits"));
            }
            let mut startup: STARTUPINFOW = std::mem::zeroed();
            startup.cb = std::mem::size_of_val(&startup) as u32;
            startup.dwFlags = STARTF_USESTDHANDLES;
            startup.hStdInput = INVALID_HANDLE_VALUE;
            startup.hStdOutput = INVALID_HANDLE_VALUE;
            startup.hStdError = INVALID_HANDLE_VALUE;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                env.as_ptr().cast(),
                cwd.as_ptr(),
                &startup,
                &mut pi,
            );
            let e = error("Create tunnel process");
            for w in env.iter_mut() {
                std::ptr::write_volatile(w, 0);
            }
            if ok == 0 {
                return Err(e);
            }
            let process = Handle(pi.hProcess);
            let thread = Handle(pi.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let e = error("Assign tunnel job");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
            if ResumeThread(thread.0) == u32::MAX {
                return Err(error("Resume tunnel process"));
            }
            Ok(Self { job, process })
        }
    }
    fn stop(&self) -> Result<()> {
        if unsafe { TerminateJobObject(self.job.0, 0) } == 0 {
            return Err(error("Terminate tunnel job"));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe {
                QueryInformationJobObject(
                    self.job.0,
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(error("Query tunnel job"));
            }
            if info.ActiveProcesses == 0
                && unsafe { WaitForSingleObject(self.process.0, 0) } == WAIT_OBJECT_0
            {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err("Tunnel process shutdown not confirmed".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT }
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.0, 0);
            WaitForSingleObject(self.process.0, 1000);
        }
    }
}
fn environment(key: &[u8], token: &str) -> Result<Vec<u16>> {
    let key = std::str::from_utf8(key).map_err(|_| "Invalid runtime key encoding")?;
    if key.is_empty()
        || key.len() > 4096
        || !key.bytes().all(|b| b.is_ascii_graphic())
        || token.len() != 64
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid runtime credentials".into());
    }
    let mut values = BTreeMap::<String, String>::new();
    for name in [
        "SYSTEMROOT",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "COMPUTERNAME",
        "USERNAME",
        "SYSTEMDRIVE",
    ] {
        if let Ok(v) = std::env::var(name)
            && !v.contains('\0')
        {
            values.insert(name.to_owned(), v);
        }
    }
    let mut out = Vec::new();
    for (name, value) in &values {
        out.extend(name.encode_utf16());
        out.push(b'=' as u16);
        out.extend(value.encode_utf16());
        out.push(0);
    }
    let mut parts = out
        .split(|v| *v == 0)
        .filter(|v| !v.is_empty())
        .map(|v| v.to_vec())
        .collect::<Vec<_>>();
    parts.push(
        format!("CONTROL_PLANE_API_KEY={key}")
            .encode_utf16()
            .collect(),
    );
    parts.push(
        format!("LOCMCP_LOCAL_BEARER=Bearer {token}")
            .encode_utf16()
            .collect(),
    );
    parts.sort();
    let mut block = Vec::new();
    for mut p in parts {
        block.extend_from_slice(&p);
        block.push(0);
        for w in &mut p {
            unsafe {
                std::ptr::write_volatile(w, 0);
            }
        }
    }
    block.push(0);
    Ok(block)
}
pub struct Tunnel {
    process: OwnedProcess,
    _dir: RunDir,
    health: PathBuf,
}
impl Tunnel {
    pub fn start(exe: &Path, id: &str, url: &str, token: &str, key: &[u8]) -> Result<Self> {
        if !exe.is_absolute()
            || !exe
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("tunnel-client.exe"))
        {
            return Err("Choose the official tunnel-client.exe release binary".into());
        }
        let exe = fs::canonicalize(exe).map_err(|e| e.to_string())?;
        if !exe.is_file() {
            return Err("Tunnel client is missing".into());
        }
        let run = RunDir::new()?;
        let cfg = config(id, url, &run.0.join("health.url"))?;
        Self::launch_config(&exe, run, cfg, token, key)
    }
    fn launch_config(
        exe: &Path,
        run: RunDir,
        cfg: serde_json::Value,
        token: &str,
        key: &[u8],
    ) -> Result<Self> {
        let health = run.0.join("health.url");
        let path = run.0.join("runtime.yaml");
        let data = serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .and_then(|mut f| f.write_all(&data))
            .map_err(|e| e.to_string())?;
        let line = format!(
            "{} run --config {} --admin-ui.enabled --allow-remote-ui=false --harpoon.capture-payloads=false --log.http-raw-unsafe=false",
            quoted(exe)?,
            quoted(&path)?
        );
        let mut env = environment(key, token)?;
        let process = OwnedProcess::launch(exe, &line, &run.0, &mut env)?;
        Ok(Self {
            process,
            _dir: run,
            health,
        })
    }
    pub fn stop(&self) -> Result<()> {
        self.process.stop()
    }
    pub fn running(&self) -> bool {
        self.process.running()
    }
    pub fn health_path(&self) -> &Path {
        &self.health
    }
    pub fn ui_url(&self) -> Result<String> {
        if !self.running() {
            return Err("Tunnel client exited".into());
        }
        let address = read_health_address(&self.health)?
            .ok_or("Tunnel UI is starting. Try again shortly.")?;
        Ok(format!("http://{address}/ui"))
    }
    #[cfg(test)]
    pub fn check(&self) -> Result<bool> {
        if !self.running() {
            return Err("Tunnel client exited".into());
        }
        probe_ready(&self.health)
    }
}
fn read_health_address(health: &Path) -> Result<Option<SocketAddrV4>> {
    let meta = match fs::symlink_metadata(health) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() > 256 {
        return Err("Invalid tunnel health file".into());
    }
    let url = fs::read_to_string(health).map_err(|e| e.to_string())?;
    Ok(Some(
        health_address(&url).ok_or("Invalid loopback health address")?,
    ))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Unauthorized,
    Forbidden,
    Limited,
    Lost,
}
impl Problem {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unauthorized => "Tunnel authentication failed (401). Check the API key.",
            Self::Forbidden => "Tunnel access denied (403). Check permissions.",
            Self::Limited => "Tunnel rate limit reached (429). Try again later.",
            Self::Lost => "Tunnel connection lost.",
        }
    }
}

fn reported_problem(line: &str) -> Option<Problem> {
    let lower = line.to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        match word {
            "invalid_api_key" | "unauthorized" => return Some(Problem::Unauthorized),
            "forbidden" => return Some(Problem::Forbidden),
            "rate_limit_exceeded" | "rate_limited" => return Some(Problem::Limited),
            "status" | "status_code" | "statuscode" | "http_status" | "http" | "code" => {
                match words.peek() {
                    Some(&"401") => return Some(Problem::Unauthorized),
                    Some(&"403") => return Some(Problem::Forbidden),
                    Some(&"429") => return Some(Problem::Limited),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    None
}

pub fn recent_problem(health: &Path) -> Option<Problem> {
    use std::io::{Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(health.with_file_name("client.log"))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & 0x400 != 0
        || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(30)
    {
        return None;
    }
    file.seek(SeekFrom::Start(meta.len().saturating_sub(8192)))
        .ok()?;
    let mut tail = [0; 8192];
    let n = file.read(&mut tail).ok()?;
    String::from_utf8_lossy(&tail[..n])
        .lines()
        .rev()
        .find_map(reported_problem)
}

pub fn probe(health: &Path) -> (bool, Option<Problem>) {
    match probe_ready(health) {
        Ok(true) => (true, None),
        Ok(false) => (false, recent_problem(health)),
        Err(_) => (false, recent_problem(health).or(Some(Problem::Lost))),
    }
}

pub fn probe_ready(health: &Path) -> Result<bool> {
    let Some(address) = read_health_address(health)? else {
        return Ok(false);
    };
    let timeout = Duration::from_millis(350);
    let mut socket = TcpStream::connect_timeout(&address.into(), timeout)
        .map_err(|_| "Tunnel health endpoint unavailable")?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    write!(
        socket,
        "GET /readyz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|_| "Health request failed")?;
    let mut buf = [0u8; 256];
    let n = socket
        .read(&mut buf)
        .map_err(|_| "Health response unavailable")?;
    Ok(buf[..n].starts_with(b"HTTP/1.1 200 ") || buf[..n].starts_with(b"HTTP/1.0 200 "))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_diagnostics_use_only_known_reasons() {
        assert_eq!(
            reported_problem(r#"{"status_code":401}"#),
            Some(Problem::Unauthorized)
        );
        assert_eq!(reported_problem("HTTP 403"), Some(Problem::Forbidden));
        assert_eq!(reported_problem("status=429"), Some(Problem::Limited));
        assert_eq!(reported_problem("duration_ms=4290 port=401"), None);
    }
    #[test]
    fn packaged_client_exists() {
        let path = bundled_client().unwrap();
        assert!(path.is_file());
        assert!(path.parent().unwrap().join("cloudflared.exe").is_file());
    }
    #[test]
    fn id_and_endpoint() {
        let id = "tunnel_0123456789abcdef0123456789abcdef";
        assert!(valid_id(id));
        assert!(valid_id("tunnel_ab12_0123456789abcdef0123456789abcdef"));
        assert!(!valid_id("tunnel_bad"));
        assert!(loopback_endpoint("http://127.0.0.1:1234/mcp").is_some());
        assert!(loopback_endpoint("http://127.0.0.1:1234/mcp?x=1").is_none());
        assert!(health_address("http://8.8.8.8:1234").is_none());
        for unsafe_url in [
            "https://127.0.0.1:1234",
            "http://localhost:1234",
            "http://127.0.0.1:0",
            "http://127.0.0.1:1234/ui",
            "http://127.0.0.1:1234?token=x",
            "http://127.0.0.1:1234@evil.example",
            "http://127.0.0.1:1234/#x",
        ] {
            assert!(health_address(unsafe_url).is_none(), "{unsafe_url}");
        }
        assert_eq!(
            health_address("http://127.0.0.1:1234/\n").unwrap().port(),
            1234
        );
        let c = config(id, "http://127.0.0.1:1234/mcp", Path::new("health.url")).unwrap();
        assert_eq!(
            c["mcp"]["extra_headers"]["Authorization"],
            "env:LOCMCP_LOCAL_BEARER"
        );
        assert_eq!(c["control_plane"]["api_key"], "env:CONTROL_PLANE_API_KEY");
        assert_eq!(c["admin_ui"]["enabled"], true);
        assert_eq!(c["admin_ui"]["open_browser"], false);
    }
    #[test]
    fn owned_process_fixture() {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("cmd.exe");
        let run = RunDir::new().unwrap();
        let mut env = environment(b"fixture-only", &"a".repeat(64)).unwrap();
        let p = OwnedProcess::launch(
            &exe,
            &format!("{} /D /C exit /b 0", quoted(&exe).unwrap()),
            &run.0,
            &mut env,
        )
        .unwrap();
        assert!(env.iter().all(|v| *v == 0));
        assert_eq!(
            unsafe { WaitForSingleObject(p.process.0, 3000) },
            WAIT_OBJECT_0
        );
    }
    #[test]
    #[ignore = "Requires the pinned official Windows client in vendor; uses only local fixtures"]
    fn official_client_loopback() {
        use locmcp_core::{
            policy::{Mode, Workspace},
            server::LocalServer,
        };
        use std::{
            net::TcpListener,
            sync::{
                Arc, Mutex,
                atomic::{AtomicBool, Ordering},
                mpsc,
            },
            time::Instant,
        };
        let id = "tunnel_0123456789abcdef0123456789abcdef";
        let exe = bundled_client().expect("Pinned packaged client available");
        let fixture = RunDir(
            std::env::temp_dir().join(format!("locmcp-tunnel-fixture-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir(&fixture.0).unwrap();
        fs::write(fixture.0.join("fixture.txt"), "local tunnel fixture 583").unwrap();
        let server = LocalServer::start(
            Workspace::open(&fixture.0).unwrap(),
            Arc::new(Mutex::new(Mode::Read)),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<serde_json::Value>();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let mock = std::thread::spawn(move || {
            let mut sent = false;
            let mut received = false;
            while !flag.load(Ordering::Acquire) {
                let (mut sock, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                let mut bytes = Vec::new();
                let mut buf = [0u8; 4096];
                let mut end = None;
                let mut len = 0;
                while bytes.len() < 65536 {
                    let n = match sock.read(&mut buf) {
                        Ok(n) if n > 0 => n,
                        _ => break,
                    };
                    bytes.extend_from_slice(&buf[..n]);
                    if end.is_none()
                        && let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        end = Some(i + 4);
                        let header = String::from_utf8_lossy(&bytes[..i]);
                        len = header
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.eq_ignore_ascii_case("Content-Length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                    }
                    if end.is_some_and(|i| bytes.len() >= i + len) {
                        break;
                    }
                }
                let Some(end) = end else {
                    continue;
                };
                let header = String::from_utf8_lossy(&bytes[..end]);
                let request = header.lines().next().unwrap_or("");
                if !sent || request.contains("/response") {
                    println!("Mock request: {request}");
                }
                let auth = header.lines().any(|l| {
                    l.split_once(':').is_some_and(|(k, v)| {
                        k.eq_ignore_ascii_case("Authorization")
                            && v.trim() == "Bearer fixture-control-plane-key"
                    })
                });
                let (status, body) = if !auth {
                    ("401 Unauthorized", String::new())
                } else if request.starts_with("GET ") && request.contains("/poll") {
                    if !sent {
                        sent = true;
                        ("200 OK",serde_json::json!({"commands":[{"request_id":"fixture-read","shard_token":"fixture-shard","command_type":"jsonrpc","channel":"main","created_at":"2026-12-15T00:00:00Z","response_timeout":"30s","headers":{},"jsonrpc":{"jsonrpc":"2.0","id":"read-583","method":"tools/call","params":{"name":"workspace_read","arguments":{"path":"fixture.txt"}}}}]}).to_string())
                    } else {
                        std::thread::sleep(Duration::from_millis(100));
                        ("204 No Content", String::new())
                    }
                } else if request.starts_with("POST ") && request.contains("/response") {
                    if !received
                        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes[end..])
                    {
                        received = true;
                        let _ = tx.send(v);
                    }
                    ("200 OK", "{\"status\":\"ok\"}".into())
                } else {
                    (
                        "404 Not Found",
                        "{\"error\":\"fixture metadata unavailable\"}".into(),
                    )
                };
                let _ = write!(
                    sock,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let run = RunDir::new().unwrap();
        let mut cfg = config(id, &server.url, &run.0.join("health.url")).unwrap();
        cfg["control_plane"]["base_url"] = serde_json::json!(format!("http://{address}"));
        let log = run.0.join("client.log");
        let tunnel =
            Tunnel::launch_config(&exe, run, cfg, server.token(), b"fixture-control-plane-key")
                .unwrap();
        let result = rx.recv_timeout(Duration::from_secs(20));
        let until = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < until {
            if tunnel.check() == Ok(true) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if result.is_err() {
            println!(
                "Client running: {}, health exists: {}, fixture log: {}",
                tunnel.running(),
                tunnel.health.exists(),
                fs::read_to_string(&log)
                    .unwrap_or_default()
                    .chars()
                    .take(6000)
                    .collect::<String>()
            );
        }
        fn get(addr: SocketAddrV4, path: &str, host: &str) -> String {
            let mut sock =
                TcpStream::connect_timeout(&addr.into(), Duration::from_secs(2)).unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            sock.set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(
                sock,
                "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = Vec::new();
            sock.take(2 * 1024 * 1024)
                .read_to_end(&mut response)
                .unwrap();
            String::from_utf8_lossy(&response).into_owned()
        }
        let ui_url = tunnel.ui_url().expect("Embedded UI address");
        let ui_addr = read_health_address(tunnel.health_path()).unwrap().unwrap();
        assert_eq!(ui_url, format!("http://{ui_addr}/ui"));
        let host = ui_addr.to_string();
        let entry = get(ui_addr, "/ui", &host);
        let direct = entry.starts_with("HTTP/1.1 200 ");
        let page = if direct {
            entry
        } else {
            assert!(
                entry.starts_with("HTTP/1.1 30"),
                "Expected local UI redirect: {}",
                entry.lines().next().unwrap_or("")
            );
            get(ui_addr, "/ui/", &host)
        };
        assert!(page.starts_with("HTTP/1.1 200 "));
        assert!(page.to_ascii_lowercase().contains("<html"));
        assert!(!page.contains("fixture-control-plane-key") && !page.contains(server.token()));
        println!(
            "UI shell: {}",
            page.split_once("\r\n\r\n")
                .map(|(_, body)| body.chars().take(1800).collect::<String>())
                .unwrap_or_default()
        );
        let mut scripts = String::new();
        for tag in page.split("<script").skip(1) {
            let Some((tag, _)) = tag.split_once('>') else {
                continue;
            };
            let Some((_, src)) = tag.split_once("src=\"") else {
                continue;
            };
            let Some((src, _)) = src.split_once('"') else {
                continue;
            };
            let asset = if src.starts_with("/ui/") {
                src.to_owned()
            } else if let Some(relative) = src.strip_prefix("./") {
                if direct {
                    format!("/{relative}")
                } else {
                    format!("/ui/{relative}")
                }
            } else {
                continue;
            };
            assert!(!asset.contains("..") && !asset.contains('?') && !asset.contains('#'));
            let js = get(ui_addr, &asset, &host);
            assert!(
                js.starts_with("HTTP/1.1 200 "),
                "UI script missing: {asset} / {}",
                js.lines().next().unwrap_or("")
            );
            scripts.push_str(&js);
            println!("Embedded local asset: {asset}");
        }
        assert!(!scripts.is_empty(), "Embedded UI must serve its script");
        assert!(
            !scripts.contains("fixture-control-plane-key") && !scripts.contains(server.token())
        );
        for label in [
            "Overview",
            "Metrics",
            "Auth",
            "Harpoon",
            "System",
            "Sessions",
            "Logs",
            "Control Plane",
            "Channels",
            "Raw Status",
        ] {
            println!(
                "Embedded UI asset marker {label}: {}",
                scripts.to_lowercase().contains(&label.to_lowercase())
            );
        }
        let metrics = get(ui_addr, "/metrics", &host);
        assert!(metrics.starts_with("HTTP/1.1 200 "));
        assert!(
            !metrics.contains("fixture-control-plane-key") && !metrics.contains(server.token())
        );
        let foreign = get(ui_addr, "/ui", "untrusted.example");
        assert!(
            !foreign.starts_with("HTTP/1.1 200 "),
            "Foreign Host must not access the UI"
        );
        println!(
            "Official embedded UI: HTTP 200, metrics HTTP 200, foreign Host denied; fixture credentials absent from HTML/metrics."
        );
        tunnel.stop().expect("Owned tunnel job must stop");
        assert!(!tunnel.running());
        assert!(tunnel.ui_url().is_err());
        assert!(TcpStream::connect_timeout(&ui_addr.into(), Duration::from_millis(300)).is_err());
        drop(tunnel);
        stop.store(true, Ordering::Release);
        mock.join().unwrap();
        let v = result.expect("Official client must forward read and post result");
        assert_eq!(v["request_id"], "fixture-read", "{v}");
        assert_eq!(v["resp_code"], 200, "{v}");
        assert_eq!(
            v["resp_json"]["result"]["content"][0]["text"], "local tunnel fixture 583",
            "{v}"
        );
        println!(
            "Official client forwarded authenticated MCP read and returned its response; local readiness={ready}."
        );
    }
}
