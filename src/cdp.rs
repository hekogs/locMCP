#![cfg(windows)]
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    path::Path,
    ptr,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::SECURITY_ATTRIBUTES,
    System::{JobObjects::*, Pipes::CreatePipe, Threading::*},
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
impl Handle {
    fn into_file(mut self) -> File {
        let h = self.0;
        self.0 = ptr::null_mut();
        unsafe { File::from_raw_handle(h) }
    }
}
struct Attributes {
    data: Vec<usize>,
    ready: bool,
}
impl Drop for Attributes {
    fn drop(&mut self) {
        if self.ready {
            unsafe {
                DeleteProcThreadAttributeList(self.data.as_mut_ptr().cast());
            }
        }
    }
}
fn fail(label: &str) -> String {
    format!("{label}: {}", std::io::Error::last_os_error())
}
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn quoted(path: &Path) -> Result<String> {
    let s = path.to_str().ok_or("Invalid path")?;
    if s.contains(['"', '\0']) {
        return Err("Invalid path".into());
    }
    Ok(format!("\"{s}\""))
}
fn origin_only(url: &str) -> Option<String> {
    let uri = url.parse::<axum::http::Uri>().ok()?;
    let scheme = uri.scheme_str()?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let authority = uri.authority()?;
    if authority.as_str().contains('@') {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}
fn safe_http_method(v: &Value) -> &'static str {
    match v.as_str() {
        Some("GET") => "GET",
        Some("POST") => "POST",
        Some("PUT") => "PUT",
        Some("PATCH") => "PATCH",
        Some("DELETE") => "DELETE",
        Some("HEAD") => "HEAD",
        Some("OPTIONS") => "OPTIONS",
        _ => "[redacted]",
    }
}
fn safe_request_id(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    })
}
fn safe_mime(v: &Value) -> &'static str {
    match v.as_str().unwrap_or("").split(';').next().unwrap_or("") {
        "text/html" => "text/html",
        "text/plain" => "text/plain",
        "text/css" => "text/css",
        "application/json" => "application/json",
        "application/javascript" => "application/javascript",
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/svg+xml" => "image/svg+xml",
        _ => "[other]",
    }
}
fn safe_event(v: &Value, detail: bool) -> Option<Value> {
    let session = v["sessionId"].as_str().unwrap_or("");
    let p = &v["params"];
    let method = v["method"].as_str()?;
    let mut data = match method {
        "Browser.downloadWillBegin" => {
            json!({"guid":p["guid"],"frame_id":p["frameId"],"name":p["suggestedFilename"].as_str().unwrap_or("").chars().take(256).collect::<String>()})
        }
        "Browser.downloadProgress" => {
            json!({"guid":p["guid"],"state":p["state"],"received_bytes":p["receivedBytes"],"total_bytes":p["totalBytes"]})
        }
        "Runtime.consoleAPICalled" => {
            json!({"type":p["type"],"argument_count":p["args"].as_array().map(|a|a.len()).unwrap_or(0)})
        }
        "Runtime.exceptionThrown" => json!({"type":"exception"}),
        "Network.responseReceived" => {
            json!({"status":p["response"]["status"],"resource_type":p["type"],"mime_type":safe_mime(&p["response"]["mimeType"])})
        }
        "Network.requestWillBeSent" => {
            if !detail {
                return None;
            }
            json!({"request_id":safe_request_id(&p["requestId"]),"method":safe_http_method(&p["request"]["method"]),"origin":origin_only(p["request"]["url"].as_str().unwrap_or("")),"resource_type":p["type"]})
        }
        "Network.loadingFinished" if detail => {
            json!({"request_id":safe_request_id(&p["requestId"]),"encoded_bytes":p["encodedDataLength"].as_f64().filter(|v|v.is_finite()&&*v>=0.0)})
        }
        "Network.loadingFailed" => {
            json!({"resource_type":p["type"],"failed":true,"canceled":p["canceled"]})
        }
        "Page.windowOpen" => json!({"user_gesture":p["userGesture"].as_bool()==Some(true)}),
        "Page.fileChooserOpened" => json!({"kind":"file_chooser"}),
        "DeviceAccess.deviceRequestPrompted" => json!({"kind":"device_permission"}),
        "Page.javascriptDialogOpening" => json!({"type":p["type"],"open":true}),
        "Page.javascriptDialogClosed" => json!({"open":false}),
        _ => return None,
    };
    if detail {
        if let Some(t) = p["timestamp"]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            data["timestamp"] = json!(t);
        }
        match method {
            "Runtime.consoleAPICalled" => {
                data["arguments_redacted"] = json!(true);
            }
            "Network.responseReceived" => {
                data["request_id"] = json!(safe_request_id(&p["requestId"]));
                data["origin"] = json!(origin_only(p["response"]["url"].as_str().unwrap_or("")));
                data["from_cache"] = json!(
                    p["response"]["fromDiskCache"] == true
                        || p["response"]["fromPrefetchCache"] == true
                );
                data["from_service_worker"] = json!(p["response"]["fromServiceWorker"] == true);
            }
            "Network.loadingFailed" => {
                data["request_id"] = json!(safe_request_id(&p["requestId"]));
                data["error_redacted"] = json!(true);
            }
            _ => {}
        }
    }
    Some(json!({"sessionId":session,"method":method,"data":data}))
}
pub struct Cdp {
    job: Handle,
    desktop: Option<crate::private_desktop::Desktop>,
    explorer: Option<String>,
    profile: crate::browser_profiles::Profile,
    tx: mpsc::SyncSender<Vec<u8>>,
    rx: mpsc::Receiver<Value>,
    id: u64,
    events: Arc<Mutex<VecDeque<Value>>>,
    detail: bool,
    dialog_states: Arc<Mutex<std::collections::HashMap<String, Value>>>,
}
pub(crate) struct LaunchOptions<'a> {
    pub scope: &'a crate::browser_profiles::GrantScope,
    pub path: &'a Path,
    pub persist: bool,
    pub profile_id: Option<&'a str>,
    pub headless: bool,
    pub detail: bool,
}
impl Cdp {
    pub(crate) fn launch(
        options: LaunchOptions<'_>,
        reserved: Option<crate::private_desktop::Desktop>,
        explorer: Option<String>,
    ) -> Result<Self> {
        let LaunchOptions {
            scope,
            path,
            persist,
            profile_id,
            headless,
            detail,
        } = options;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !path.is_absolute()
            || !path.is_file()
            || !matches!(
                name.as_str(),
                "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe"
            )
        {
            return Err("Choose an installed Chromium browser".into());
        }
        let profile = crate::browser_profiles::Profile::open(scope, path, persist, profile_id)?;
        let mut desktop = if headless || explorer.is_some() {
            if reserved.is_some() {
                return Err("Private desktop requires a headed browser".into());
            }
            None
        } else {
            Some(match reserved {
                Some(d) => d,
                None => crate::private_desktop::Desktop::create()?,
            })
        };
        unsafe {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: ptr::null_mut(),
                bInheritHandle: 1,
            };
            let (mut child_read, mut parent_write, mut parent_read, mut child_write) = (
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
            );
            if CreatePipe(&mut child_read.0, &mut parent_write.0, &sa, 0) == 0
                || CreatePipe(&mut parent_read.0, &mut child_write.0, &sa, 0) == 0
            {
                return Err(fail("CreatePipe"));
            }
            if SetHandleInformation(parent_read.0, HANDLE_FLAG_INHERIT, 0) == 0
                || SetHandleInformation(parent_write.0, HANDLE_FLAG_INHERIT, 0) == 0
            {
                return Err(fail("SetHandleInformation"));
            }
            let handles = [child_read.0, child_write.0];
            let mut size = 0;
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
            if size == 0 {
                return Err(fail("Attribute size"));
            }
            let mut attrs = Attributes {
                data: vec![0; size.div_ceil(std::mem::size_of::<usize>())],
                ready: false,
            };
            let list = attrs.data.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
                return Err(fail("Initialize attributes"));
            }
            attrs.ready = true;
            if UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(&handles),
                ptr::null_mut(),
                ptr::null_mut(),
            ) == 0
            {
                return Err(fail("Handle list"));
            }
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(fail("CreateJobObject"));
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            ) == 0
            {
                return Err(fail("Job limits"));
            }
            let command = format!(
                "{} --user-data-dir={} {} --no-first-run --no-default-browser-check --disable-sync --disable-extensions --remote-debugging-pipe --remote-debugging-io-pipes={},{} --window-size=1280,800 about:blank",
                quoted(path)?,
                quoted(&profile.path)?,
                if headless { "--headless=new" } else { "" },
                child_read.0 as usize,
                child_write.0 as usize
            );
            let mut command = wide(std::ffi::OsStr::new(&command));
            let executable = wide(path.as_os_str());
            let mut startup: STARTUPINFOEXW = std::mem::zeroed();
            startup.StartupInfo.cb = std::mem::size_of_val(&startup) as u32;
            startup.lpAttributeList = list;
            if let Some(d) = &mut desktop {
                startup.StartupInfo.lpDesktop = d.name_ptr();
            }
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            if CreateProcessW(
                executable.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
                ptr::null(),
                ptr::null(),
                &startup.StartupInfo,
                &mut pi,
            ) == 0
            {
                return Err(fail("CreateProcess"));
            }
            let process = Handle(pi.hProcess);
            let thread = Handle(pi.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let e = fail("Assign job");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
            drop(child_read);
            drop(child_write);
            if ResumeThread(thread.0) == u32::MAX {
                return Err(fail("ResumeThread"));
            }
            let mut reader = parent_read.into_file();
            let mut writer = parent_write.into_file();
            let (tx, write_rx) = mpsc::sync_channel::<Vec<u8>>(1);
            let (read_tx, rx) = mpsc::sync_channel::<Value>(16);
            std::thread::spawn(move || {
                while let Ok(bytes) = write_rx.recv() {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
            });
            let events = Arc::new(Mutex::new(VecDeque::<Value>::new()));
            let event_sink = events.clone();
            let dialog_states =
                Arc::new(Mutex::new(std::collections::HashMap::<String, Value>::new()));
            let dialog_sink = dialog_states.clone();
            std::thread::spawn(move || {
                let mut event_sequence = 0u64;
                let mut frame = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(n) if n > 0 => n,
                        _ => break,
                    };
                    for &b in &buf[..n] {
                        if b == 0 {
                            if let Ok(v) = serde_json::from_slice::<Value>(&frame) {
                                if v.get("id").is_some() {
                                    if read_tx.send(v).is_err() {
                                        return;
                                    }
                                } else if let Some(mut event) = safe_event(&v, detail) {
                                    event_sequence = event_sequence.saturating_add(1);
                                    event["seq"] = json!(event_sequence);
                                    if let Some(session) = event["sessionId"].as_str()
                                        && let Ok(mut states) = dialog_sink.lock()
                                    {
                                        match event["method"].as_str() {
                                            Some("Page.javascriptDialogOpening")
                                                if states.len() < 128
                                                    || states.contains_key(session) =>
                                            {
                                                states
                                                    .insert(session.into(), event["data"].clone());
                                            }
                                            Some("Page.javascriptDialogClosed") => {
                                                states.remove(session);
                                            }
                                            _ => {}
                                        }
                                    }
                                    if let Ok(mut queue) = event_sink.lock() {
                                        if queue.len() >= 256 {
                                            queue.pop_front();
                                        }
                                        queue.push_back(event);
                                    }
                                }
                            }
                            frame.clear();
                        } else {
                            frame.push(b);
                            if frame.len() > 8 * 1024 * 1024 {
                                return;
                            }
                        }
                    }
                }
            });
            let mut result = Self {
                job,
                desktop,
                explorer,
                profile,
                tx,
                rx,
                id: 0,
                events,
                detail,
                dialog_states,
            };
            result.call("Browser.getVersion", json!({}), None)?;
            result.call(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny"}),
                None,
            )?;
            Ok(result)
        }
    }
    pub fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        let mut msg = json!({"id":id,"method":method,"params":params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let mut bytes = serde_json::to_vec(&msg).map_err(|e| e.to_string())?;
        if bytes.len() > 64 * 1024 {
            return Err("CDP request too large".into());
        }
        bytes.push(0);
        self.tx
            .try_send(bytes)
            .map_err(|_| "CDP writer unavailable")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let reply = self
                .rx
                .recv_timeout(remaining)
                .map_err(|_| "CDP disconnected or timed out")?;
            if reply["id"].as_u64() != Some(id) {
                continue;
            }
            if reply.get("error").is_some() {
                return Err(format!(
                    "CDP {method} rejected (code {})",
                    reply["error"]["code"]
                ));
            }
            return Ok(reply["result"].clone());
        }
    }
    pub(crate) fn wf_open_dialog(&self, session: &str) -> Option<Value> {
        self.dialog_states.lock().ok()?.get(session).cloned()
    }
    pub(crate) fn event_cursor(&self) -> u64 {
        self.events
            .lock()
            .ok()
            .and_then(|q| q.back().and_then(|v| v["seq"].as_u64()))
            .unwrap_or(0)
    }
    pub(crate) fn wf_events_since(&self, cursor: u64, sessions: &[&str]) -> (bool, Vec<Value>) {
        let Ok(q) = self.events.lock() else {
            return (true, vec![]);
        };
        let gap = q
            .front()
            .and_then(|e| e["seq"].as_u64())
            .is_some_and(|first| first > cursor.saturating_add(1));
        let events = q
            .iter()
            .filter(|e| {
                e["seq"].as_u64().is_some_and(|s| s > cursor)
                    && e["sessionId"]
                        .as_str()
                        .is_some_and(|s| sessions.contains(&s))
            })
            .cloned()
            .collect();
        (gap, events)
    }
    pub fn download_events(&self) -> Vec<Value> {
        self.events("")
            .into_iter()
            .filter(|e| {
                e["method"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("Browser.download"))
            })
            .collect()
    }
    pub fn profile_id(&self) -> Option<&str> {
        self.profile.id.as_deref()
    }
    pub fn close(&mut self) -> Result<()> {
        let _ = self.call("Browser.close", json!({}), None);
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if self.processes()? == 0 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("Graceful browser close not confirmed; job will be terminated".into())
    }
    pub fn events(&self, session: &str) -> Vec<Value> {
        self.events
            .lock()
            .map(|q| {
                q.iter()
                    .filter(|e| e["sessionId"] == session)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn processes(&self) -> Result<u32> {
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                ptr::null_mut(),
            ) == 0
            {
                return Err(fail("Query job"));
            }
            Ok(info.ActiveProcesses)
        }
    }
    pub fn detailed_diagnostics(&self) -> bool {
        self.detail
    }
    pub fn headless(&self) -> bool {
        self.desktop.is_none() && self.explorer.is_none()
    }
    pub(crate) fn explorer_id(&self) -> Option<&str> {
        self.explorer.as_deref()
    }
    pub(crate) fn place_explorer(&self, active: &impl Fn() -> bool) -> Result<()> {
        if let Some(id) = &self.explorer {
            crate::explorer_target::place(self.job.0, id, Duration::from_secs(5), active)?;
        }
        Ok(())
    }
    pub(crate) fn verify_placement(&self) -> Result<()> {
        if let Some(id) = &self.explorer {
            crate::explorer_target::inspect(self.job.0, id)?;
        } else if self.visible_windows() != 0 {
            return Err("Browser unexpectedly has visible windows".into());
        }
        Ok(())
    }
    pub fn private_windows(&self) -> Result<usize> {
        match &self.desktop {
            Some(d) => Ok(d.windows(self.job.0)?.len()),
            None => {
                if let Some(id) = &self.explorer {
                    Ok(crate::explorer_target::inspect(self.job.0, id)?.len())
                } else {
                    Ok(0)
                }
            }
        }
    }
    pub(crate) fn owned_explorer_windows(
        &self,
    ) -> Result<Vec<crate::private_desktop::OwnedWindow>> {
        self.explorer
            .as_ref()
            .ok_or("No visible Explorer desktop".to_owned())
            .and_then(|id| crate::explorer_target::owned_windows(self.job.0, id))
    }
    pub fn visible_windows(&self) -> u32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        struct Count {
            job: HANDLE,
            n: u32,
        }
        unsafe extern "system" fn visit(h: HWND, p: isize) -> i32 {
            unsafe {
                let c = &mut *(p as *mut Count);
                if IsWindowVisible(h) == 0 {
                    return 1;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                let proc = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
                let mut member = 0;
                if !proc.0.is_null()
                    && IsProcessInJob(proc.0, c.job, &mut member) != 0
                    && member != 0
                {
                    c.n += 1;
                }
                1
            }
        }
        let mut c = Count {
            job: self.job.0,
            n: 0,
        };
        unsafe {
            EnumWindows(Some(visit), (&mut c as *mut Count) as isize);
        }
        c.n
    }
}
impl Drop for Cdp {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.0, 0);
        }
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && self.processes().is_ok_and(|n| n != 0) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use super::*;
    #[test]
    fn credentials_never_enter_diagnostic_events() {
        let secret = "synthetic_secret_fixture";
        let console = json!({"method":"Runtime.consoleAPICalled","params":{"type":"log","args":[{"type":"string","value":secret},{"type":"number","value":123456},{"type":"object","preview":{"secret":secret}}]}});
        let event = safe_event(&console, true).unwrap();
        assert_eq!(event["data"]["arguments_redacted"], true);
        assert_eq!(event["data"]["argument_count"], 3);
        assert!(!event.to_string().contains(secret));
        assert!(!event.to_string().contains("123456"));
        let network = json!({"method":"Network.requestWillBeSent","params":{"requestId":secret,"request":{"method":"GET","url":format!("https://example.com/path?token={secret}"),"headers":{"Authorization":secret,"Cookie":secret},"postData":secret},"type":"Document"}});
        let event = safe_event(&network, true).unwrap();
        assert_eq!(event["data"]["origin"], "https://example.com");
        assert!(!event.to_string().contains(secret));
        assert!(safe_event(&network, false).is_none());
        let fail = json!({"method":"Network.loadingFailed","params":{"requestId":"1.2","errorText":secret,"type":"Document"}});
        assert!(
            !safe_event(&fail, true)
                .unwrap()
                .to_string()
                .contains(secret)
        );
    }
}
