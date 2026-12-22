#![cfg(windows)]
use crate::policy::Mode;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::FromRawHandle},
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::SECURITY_ATTRIBUTES,
    System::{Console::*, JobObjects::*, Pipes::CreatePipe, Threading::*},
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
    fn file(mut self) -> File {
        let h = self.0;
        self.0 = ptr::null_mut();
        unsafe { File::from_raw_handle(h) }
    }
}
struct Attributes(Vec<usize>, bool);
impl Drop for Attributes {
    fn drop(&mut self) {
        if self.1 {
            unsafe {
                DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast());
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
const OUTPUT_LIMIT: usize = 128 * 1024;
const ACTIVE_LIMIT: usize = 32;
const TRACKED_LIMIT: usize = 128;
fn path_headroom(path: &str) -> Result<usize> {
    let length = path.encode_utf16().count();
    let headroom = 259usize.saturating_sub(length.saturating_add(1));
    if headroom < 58 {
        return Err(format!(
            "WINDOWS_PATH_BUDGET: cwd has {headroom} UTF-16 units of legacy relative path headroom; shorten project path (minimum 58)"
        ));
    }
    Ok(headroom)
}
struct ShortTemp {
    path: PathBuf,
}
impl ShortTemp {
    fn new() -> Result<Self> {
        let profile =
            PathBuf::from(std::env::var_os("USERPROFILE").ok_or("USERPROFILE unavailable")?);
        let profile = fs::canonicalize(profile).map_err(|e| e.to_string())?;
        let root = profile.join(".locmcp-t");
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        let meta = fs::symlink_metadata(&root).map_err(|e| e.to_string())?;
        if !meta.is_dir()
            || meta.file_attributes() & 0x400 != 0
            || fs::canonicalize(&root).map_err(|e| e.to_string())? != root
        {
            return Err("Unsafe short TEMP root".into());
        }
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let path = root.join(&suffix[..16]);
        fs::create_dir(&path).map_err(|e| e.to_string())?;
        let value = Self { path };
        let ordinary = value.ordinary()?;
        if path_headroom(ordinary)? < 100 {
            return Err("Short TEMP root has insufficient path budget".into());
        }
        Ok(value)
    }
    fn ordinary(&self) -> Result<&str> {
        let raw = self.path.to_str().ok_or("Non-Unicode TEMP path")?;
        let p = raw.strip_prefix(r"\\?\").unwrap_or(raw);
        let b = p.as_bytes();
        if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
            return Err("TEMP must be a local drive path".into());
        }
        Ok(p)
    }
}
impl Drop for ShortTemp {
    fn drop(&mut self) {
        if fs::canonicalize(&self.path).is_ok_and(|p| p == self.path)
            && fs::symlink_metadata(&self.path)
                .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
fn temp_environment(args: &Value) -> Result<(Option<ShortTemp>, Vec<u16>)> {
    match args["temp_mode"].as_str().unwrap_or("short") {
        "inherit" => Ok((None, Vec::new())),
        "short" => {
            let temp = ShortTemp::new()?;
            let path = temp.ordinary()?;
            let mut vars = std::env::vars_os()
                .filter(|(k, _)| {
                    !k.to_string_lossy().eq_ignore_ascii_case("TEMP")
                        && !k.to_string_lossy().eq_ignore_ascii_case("TMP")
                })
                .collect::<Vec<_>>();
            vars.push(("TEMP".into(), path.into()));
            vars.push(("TMP".into(), path.into()));
            vars.sort_by_cached_key(|(k, _)| k.to_string_lossy().to_uppercase());
            let mut block = Vec::new();
            for (key, value) in vars {
                block.extend(key.encode_wide());
                block.push(b'=' as u16);
                block.extend(value.encode_wide());
                block.push(0);
            }
            block.push(0);
            Ok((Some(temp), block))
        }
        _ => Err("Invalid temp_mode; expected short or inherit".into()),
    }
}
fn prune_history(sessions: &mut BTreeMap<String, Process>, reserve: usize) {
    for p in sessions.values_mut() {
        if p.temp.is_some() && p.completed() {
            p.temp.take();
        }
    }
    let mut complete = sessions
        .iter()
        .filter(|(_, p)| p.completed())
        .map(|(id, p)| (p.created, id.clone()))
        .collect::<Vec<_>>();
    complete.sort_by_key(|v| v.0);
    let remove = sessions
        .len()
        .saturating_add(reserve)
        .saturating_sub(TRACKED_LIMIT);
    for (_, id) in complete.into_iter().take(remove) {
        sessions.remove(&id);
    }
}
#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    dropped: usize,
    eof: bool,
}
impl Output {
    fn push(&mut self, data: &[u8]) {
        let overflow = self
            .bytes
            .len()
            .saturating_add(data.len())
            .saturating_sub(OUTPUT_LIMIT);
        let remove = overflow.min(self.bytes.len());
        self.bytes.drain(..remove);
        let skip = overflow.saturating_sub(remove);
        self.bytes.extend_from_slice(&data[skip..]);
        self.dropped = self.dropped.saturating_add(overflow);
    }
    fn slice(&self, offset: usize) -> Value {
        let total = self.dropped.saturating_add(self.bytes.len());
        let start = offset.clamp(self.dropped, total) - self.dropped;
        let end = (start + 16384).min(self.bytes.len());
        json!({"output":String::from_utf8_lossy(&self.bytes[start..end]),"start_offset":self.dropped,"next_offset":self.dropped.saturating_add(end),"total_bytes":total,"dropped_bytes":self.dropped,"gap":offset<self.dropped,"eof":self.eof})
    }
}
fn plain_transcript(bytes: &[u8]) -> String {
    let decoded = String::from_utf8_lossy(bytes);
    let mut result = String::new();
    let mut chars = decoded.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.next() {
                Some('[') => {
                    for v in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&v) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(v) = chars.next() {
                        if v == '\x07' || (v == '\x1b' && chars.peek() == Some(&'\\')) {
                            if v == '\x1b' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                }
                _ => {}
            }
        } else if c == '\r' {
            if chars.peek() != Some(&'\n') {
                result.push('\n');
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            result.push(c);
        }
    }
    let tail = result
        .lines()
        .rev()
        .take(16)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    let count = tail.chars().count();
    tail.chars().skip(count.saturating_sub(3000)).collect()
}
struct Pseudo(HPCON);
impl Drop for Pseudo {
    fn drop(&mut self) {
        unsafe {
            ClosePseudoConsole(self.0);
        }
    }
}
struct Process {
    job: Handle,
    process: Handle,
    pseudo: Option<Pseudo>,
    visible: bool,
    output: Arc<Mutex<Output>>,
    input: Option<mpsc::SyncSender<Vec<u8>>>,
    mode: Mode,
    shell: String,
    created: std::time::Instant,
    path_headroom: usize,
    temp: Option<ShortTemp>,
    _desktop: Option<crate::private_desktop::Desktop>,
    lease: Option<crate::desktop_manager::LeaseUse>,
}
fn command(mode: Mode, args: &Value) -> Result<(PathBuf, String, String)> {
    let shell = args["shell"].as_str().unwrap_or("powershell");
    let root = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?)
        .join("System32");
    let exe = match shell {
        "powershell" => root
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe"),
        "cmd" => root.join("cmd.exe"),
        _ => return Err("Unsupported shell".into()),
    };
    if !mode.can_control() {
        return Err("Full or Unlock required".into());
    }
    if args["visible"] == true && (mode != Mode::Unlock || args["pty"] == true) {
        return Err("Visible terminal requires Unlock and cannot be combined with ConPTY".into());
    }
    if args["interactive"] == true {
        if args["pty"] != true && args["visible"] != true {
            return Err("Interactive shell requires ConPTY or visible console".into());
        }
        if !args["command"].is_null() || !args["operation"].is_null() {
            return Err("Interactive shell accepts no initial command or operation".into());
        }
        let name = exe.to_str().ok_or("Invalid executable")?;
        let line = if shell == "powershell" {
            format!("\"{name}\" -NoLogo -NoProfile")
        } else {
            format!("\"{name}\" /D /Q")
        };
        return Ok((exe, line, shell.into()));
    }
    let script = if let Some(script) = args["command"].as_str() {
        if script.is_empty() || script.len() > 8192 || script.contains('\0') {
            return Err("Invalid command".into());
        }
        script.to_owned()
    } else {
        let op = args["operation"].as_str().unwrap_or("");
        match (shell, op) {
            ("powershell", "version") => "$PSVersionTable.PSVersion.ToString()",
            ("powershell", "location") => "(Get-Location).Path",
            ("powershell", "list_workspace") => {
                "Get-ChildItem -LiteralPath . -Name | Select-Object -First 100"
            }
            ("powershell", "echo_input") => {
                "$line=[Console]::ReadLine(); [Console]::WriteLine($line)"
            }
            ("cmd", "version") => "ver",
            ("cmd", "location") => "cd",
            ("cmd", "list_workspace") => "dir /b",
            _ => return Err("Unsupported operation".into()),
        }
        .to_owned()
    };
    let exe_string = exe.to_str().ok_or("Invalid executable path")?;
    let line = if shell == "powershell" {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let script = format!(
            "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); [Console]::InputEncoding=[System.Text.UTF8Encoding]::new($false); $ErrorActionPreference='Stop'; {script}"
        );
        let encoded = STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        format!("\"{exe_string}\" -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}")
    } else {
        format!("\"{exe_string}\" /D /S /C \"chcp 65001 >nul & {script}\"")
    };
    if line.encode_utf16().count() > 30000 {
        return Err("Command line too long".into());
    }
    Ok((exe, line, shell.into()))
}
impl Process {
    fn launch(
        mode: Mode,
        workspace: &Path,
        args: &Value,
        mut lease: Option<crate::desktop_manager::LeaseUse>,
    ) -> Result<Self> {
        if lease.is_some() && args["visible"] == true {
            return Err("Agent Desktop terminal requires hidden or ConPTY mode; brokered visible consoles are not supported".into());
        }
        let mut desktop = if let Some(l) = lease.as_mut() {
            if l.explorer_id().is_none() {
                Some(l.take_desktop()?)
            } else {
                None
            }
        } else {
            None
        };
        let (exe, line, shell) = command(mode, args)?;
        let pty = args["pty"] == true;
        let cols = args["cols"].as_u64().unwrap_or(100).clamp(40, 240) as i16;
        let rows = args["rows"].as_u64().unwrap_or(30).clamp(10, 100) as i16;
        let base = crate::policy::Workspace::open(workspace)?;
        if base.root() != workspace {
            return Err("Workspace identity changed".into());
        }
        let requested = if args["cwd"].is_null() {
            ""
        } else {
            args["cwd"].as_str().ok_or("Invalid cwd")?
        };
        let (target, relative) = base.target_for_mode(mode, requested)?;
        let selected = target.resolve_existing(&relative)?;
        if !selected.is_dir() {
            return Err("cwd must be a directory".into());
        }
        let canonical = std::fs::canonicalize(&selected).map_err(|e| e.to_string())?;
        if !canonical.starts_with(target.root()) {
            return Err("Workspace identity changed".into());
        }
        let raw = canonical.to_str().ok_or("Non-Unicode workspace")?;
        let ordinary = raw.strip_prefix(r"\\?\").unwrap_or(raw);
        let bytes = ordinary.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'\\'
        {
            return Err("Terminal requires an ordinary local drive cwd".into());
        }
        if std::fs::canonicalize(ordinary).map_err(|e| e.to_string())? != canonical {
            return Err("Workspace identity changed".into());
        }
        let headroom = path_headroom(ordinary)?;
        let (temp, env) = temp_environment(args)?;
        let cwd = wide(std::ffi::OsStr::new(ordinary));
        let executable = wide(exe.as_os_str());
        let mut line = wide(std::ffi::OsStr::new(&line));
        if args["visible"] == true {
            return Self::launch_visible(mode, executable, line, cwd, shell, headroom, (temp, env));
        }
        unsafe {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: ptr::null_mut(),
                bInheritHandle: 1,
            };
            let (mut child_in, mut parent_in, mut parent_out, mut child_out) = (
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
                Handle(ptr::null_mut()),
            );
            if CreatePipe(&mut child_in.0, &mut parent_in.0, &sa, 0) == 0
                || CreatePipe(&mut parent_out.0, &mut child_out.0, &sa, 0) == 0
            {
                return Err(fail("CreatePipe"));
            }
            if SetHandleInformation(parent_in.0, HANDLE_FLAG_INHERIT, 0) == 0
                || SetHandleInformation(parent_out.0, HANDLE_FLAG_INHERIT, 0) == 0
            {
                return Err(fail("Handle flags"));
            }
            let mut pseudo = None;
            if pty {
                let mut pc: HPCON = std::mem::zeroed();
                let hr = CreatePseudoConsole(
                    COORD { X: cols, Y: rows },
                    child_in.0,
                    child_out.0,
                    0,
                    &mut pc,
                );
                if hr < 0 {
                    return Err(format!("CreatePseudoConsole failed: {hr:#x}"));
                }
                pseudo = Some(Pseudo(pc));
            }
            let handles = [child_in.0, child_out.0];
            let mut size = 0;
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
            if size == 0 {
                return Err(fail("Attribute size"));
            }
            let mut attrs = Attributes(vec![0; size.div_ceil(std::mem::size_of::<usize>())], false);
            let list = attrs.0.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
                return Err(fail("Initialize attributes"));
            }
            attrs.1 = true;
            let attr_ok = if let Some(pc) = &pseudo {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    pc.0 as *const _,
                    std::mem::size_of::<HPCON>(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } else {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    std::mem::size_of_val(&handles),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if attr_ok == 0 {
                return Err(fail("Process attributes"));
            }
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(fail("CreateJobObject"));
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = 32;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(fail("Set job limits"));
            }
            let mut startup: STARTUPINFOEXW = std::mem::zeroed();
            startup.StartupInfo.cb = std::mem::size_of_val(&startup) as u32;
            startup.lpAttributeList = list;
            if let Some(d) = desktop.as_mut() {
                startup.StartupInfo.lpDesktop = d.name_ptr();
            }
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = if pty {
                INVALID_HANDLE_VALUE
            } else {
                child_in.0
            };
            startup.StartupInfo.hStdOutput = if pty {
                INVALID_HANDLE_VALUE
            } else {
                child_out.0
            };
            startup.StartupInfo.hStdError = if pty {
                INVALID_HANDLE_VALUE
            } else {
                child_out.0
            };
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            if CreateProcessW(
                executable.as_ptr(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                if pty { 0 } else { 1 },
                CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT
                    | if pty { 0 } else { CREATE_NO_WINDOW },
                if env.is_empty() {
                    ptr::null()
                } else {
                    env.as_ptr().cast()
                },
                cwd.as_ptr(),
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
            drop(child_in);
            drop(child_out);
            if lease.as_ref().is_some_and(|l| !l.active()) {
                return Err("Desktop lease revoked".into());
            }
            if ResumeThread(thread.0) == u32::MAX {
                return Err(fail("ResumeThread"));
            }
            let mut reader = parent_out.file();
            let mut writer = parent_in.file();
            let output = Arc::new(Mutex::new(Output::default()));
            let sink = output.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let Ok(mut out) = sink.lock() else {
                        break;
                    };
                    out.push(&buf[..n]);
                }
                if let Ok(mut out) = sink.lock() {
                    out.eof = true;
                }
            });
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2);
            std::thread::spawn(move || {
                while let Ok(data) = rx.recv() {
                    if writer.write_all(&data).is_err() {
                        break;
                    }
                }
            });
            Ok(Self {
                job,
                process,
                pseudo,
                visible: false,
                output,
                input: Some(tx),
                mode,
                shell,
                created: std::time::Instant::now(),
                path_headroom: headroom,
                temp,
                _desktop: desktop,
                lease,
            })
        }
    }
    fn launch_visible(
        mode: Mode,
        exe: Vec<u16>,
        mut line: Vec<u16>,
        cwd: Vec<u16>,
        shell: String,
        headroom: usize,
        (temp, env): (Option<ShortTemp>, Vec<u16>),
    ) -> Result<Self> {
        unsafe {
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(fail("CreateJobObject"));
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = 32;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(fail("Set job limits"));
            }
            let mut startup: STARTUPINFOW = std::mem::zeroed();
            startup.cb = std::mem::size_of_val(&startup) as u32;
            startup.dwFlags = STARTF_USESTDHANDLES;
            startup.hStdInput = INVALID_HANDLE_VALUE;
            startup.hStdOutput = INVALID_HANDLE_VALUE;
            startup.hStdError = INVALID_HANDLE_VALUE;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            if CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_NEW_CONSOLE | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                if env.is_empty() {
                    ptr::null()
                } else {
                    env.as_ptr().cast()
                },
                cwd.as_ptr(),
                &startup,
                &mut pi,
            ) == 0
            {
                return Err(fail("Create visible console"));
            }
            let process = Handle(pi.hProcess);
            let thread = Handle(pi.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let e = fail("Assign job");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
            if ResumeThread(thread.0) == u32::MAX {
                return Err(fail("Resume thread"));
            }
            Ok(Self {
                job,
                process,
                pseudo: None,
                visible: true,
                output: Arc::new(Mutex::new(Output {
                    bytes: Vec::new(),
                    dropped: 0,
                    eof: true,
                })),
                input: None,
                mode,
                shell,
                created: std::time::Instant::now(),
                path_headroom: headroom,
                temp,
                _desktop: None,
                lease: None,
            })
        }
    }
    fn authorized(&self, args: &Value) -> bool {
        self.lease.as_ref().is_none_or(|l| l.authorized(args))
    }
    fn reconcile_desktop(&self) -> bool {
        let Some(l) = self.lease.as_ref() else {
            return true;
        };
        if !l.active() {
            return false;
        }
        let Some(id) = l.explorer_id() else {
            return true;
        };
        if crate::explorer_target::inspect(self.job.0, id).is_ok() {
            return true;
        }
        let _activity = match l.activity(true) {
            Ok(Some(g)) => g,
            Ok(None) => return true,
            Err(_) => return false,
        };
        crate::explorer_target::place(self.job.0, id, Duration::from_millis(750), &|| l.active())
            .is_ok()
    }
    fn exit_code(&self) -> Result<Option<u32>> {
        unsafe {
            let mut code = 0;
            if GetExitCodeProcess(self.process.0, &mut code) == 0 {
                return Err(fail("Exit code"));
            }
            if WaitForSingleObject(self.process.0, 0) == WAIT_OBJECT_0 {
                Ok(Some(code))
            } else {
                Ok(None)
            }
        }
    }
    fn resize(&self, cols: u64, rows: u64) -> Result<()> {
        let pc = self.pseudo.as_ref().ok_or("Not a ConPTY session")?;
        if !(40..=240).contains(&cols) || !(10..=100).contains(&rows) {
            return Err("Invalid terminal dimensions".into());
        }
        let hr = unsafe {
            ResizePseudoConsole(
                pc.0,
                COORD {
                    X: cols as i16,
                    Y: rows as i16,
                },
            )
        };
        if hr < 0 {
            return Err(format!("ResizePseudoConsole failed: {hr:#x}"));
        }
        Ok(())
    }
    fn read(&self, offset: usize) -> Result<Value> {
        if self.visible {
            return Ok(
                json!({"shell":self.shell,"visible":true,"capture":false,"exit_code":self.exit_code()?,"note":"Local console only. Use ConPTY for remote input and output."}),
            );
        }
        let o = self.output.lock().map_err(|_| "Output lock unavailable")?;
        let mut value = o.slice(offset);
        value["shell"] = json!(self.shell);
        value["pty"] = json!(self.pseudo.is_some());
        value["exit_code"] = json!(self.exit_code()?);
        Ok(value)
    }
    fn transcript(&self) -> Result<Value> {
        if self.visible {
            return Ok(
                json!({"transcript":"Native console: local keyboard and display only.","capture":false,"exit_code":self.exit_code()?}),
            );
        }
        let o = self.output.lock().map_err(|_| "Output lock unavailable")?;
        Ok(
            json!({"transcript":plain_transcript(&o.bytes),"capture":true,"eof":o.eof,"exit_code":self.exit_code()?,"dropped_bytes":o.dropped}),
        )
    }
    fn active_processes(&self) -> Result<u32> {
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            Err(fail("Query terminal job"))
        } else {
            Ok(info.ActiveProcesses)
        }
    }
    fn completed(&self) -> bool {
        self.exit_code().is_ok_and(|v| v.is_some())
            && self.active_processes() == Ok(0)
            && self.output.lock().is_ok_and(|o| o.eof)
    }
    fn stop(&self) -> Result<()> {
        if self.active_processes()? != 0 && unsafe { TerminateJobObject(self.job.0, 1) } == 0 {
            return Err(fail("Terminate job"));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if self.active_processes()? == 0
                && unsafe { WaitForSingleObject(self.process.0, 0) } == WAIT_OBJECT_0
            {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err("Process tree termination not confirmed".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if self.stop().is_err() {
            if let Some(temp) = self.temp.take() {
                std::mem::forget(temp);
            }
        }
    }
}
struct Request {
    generation: u64,
    name: String,
    args: Value,
    reply: mpsc::Sender<Result<Value>>,
}
pub struct Sessions {
    tx: mpsc::SyncSender<Request>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    generation: Arc<std::sync::atomic::AtomicU64>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    cleanup_confirmed: Arc<std::sync::atomic::AtomicBool>,
}
impl Drop for Sessions {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}
impl Sessions {
    pub(crate) fn new(
        workspace: PathBuf,
        mode: Arc<Mutex<Mode>>,
        manager: Arc<crate::desktop_manager::Manager>,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Request>(4);
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_generation = generation.clone();
        let cleanup_confirmed = Arc::new(AtomicBool::new(false));
        let confirmation = cleanup_confirmed.clone();
        let worker=std::thread::Builder::new().name("locmcp-terminal-sessions".into()).spawn(move||{
            let mut sessions=BTreeMap::<String,Process>::new();
            let mut epoch=0;
            while !flag.load(Ordering::Acquire){
                let latest=worker_generation.load(Ordering::Acquire);
                if latest!=epoch{sessions.clear();epoch=latest;}
                let current=mode.lock().map(|m|*m).unwrap_or(Mode::Read);
                sessions.retain(|_,p|current.can_control()&&p.mode==current&&p.reconcile_desktop());
                prune_history(&mut sessions, 0);
                let req=match rx.recv_timeout(Duration::from_millis(100)){Ok(r)=>r,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>break};
                let result=(||->Result<Value>{
                    if req.generation!=epoch||worker_generation.load(Ordering::Acquire)!=epoch{return Err("Terminal permission generation changed".into());}
                    let current=*mode.lock().map_err(|_|"Mode unavailable")?;
                    if flag.load(Ordering::Acquire)||!current.can_control(){return Err("Terminal access denied".into());}
                    sessions.retain(|_,p|p.mode==current&&p.lease.as_ref().is_none_or(|l|l.active()));
                    match req.name.as_str(){
                        "terminal_start"=>{
                            prune_history(&mut sessions, 0);
                            if sessions.values().filter(|p|!p.completed()).count()>=ACTIVE_LIMIT{return Err("Active terminal session limit reached (32)".into());}
                            prune_history(&mut sessions, 1);
                            if req.args["lease_id"].is_null()&&(!req.args["room_key"].is_null()||!req.args["task_id"].is_null()){return Err("Create a shared desktop lease for task-owned terminals".into());}
                            let (lease,_activity)=manager.claim(&workspace,&req.args,"terminal")?;
                            let process=Process::launch(current,&workspace,&req.args,lease)?;
                            if !process.reconcile_desktop(){return Err("Desktop lease revoked or placement failed".into());}
                            let lease_id=process.lease.as_ref().map(|l|l.id().to_owned());
                            let headroom=process.path_headroom;
                            let temp=process.temp.as_ref().and_then(|t|t.ordinary().ok()).map(str::to_owned);
                            let id=uuid::Uuid::new_v4().simple().to_string();sessions.insert(id.clone(),process);
                            Ok(json!({"session_id":id,"started":true,"lease_id":lease_id,"hidden":req.args["visible"]!=true,"pty":req.args["pty"]==true,"legacy_path_headroom":headroom,"temp_mode":if temp.is_some(){"short"}else{"inherit"},"temp_directory":temp,"path_warning":if headroom<100{Some("Low legacy path budget; prefer shorter project paths")}else{None}}))
                        }
                        "terminal_list"=>Ok(json!({"sessions":sessions.iter().filter(|(_,p)|p.authorized(&req.args)).map(|(id,p)|json!({"session_id":id,"shell":p.shell,"visible":p.visible,"pty":p.pseudo.is_some(),"lease_id":p.lease.as_ref().map(|l|l.id()),"exit_code":p.exit_code().ok().flatten()})).collect::<Vec<_>>()})),
                        _=>{
                            let id=req.args["session_id"].as_str().ok_or("Missing session_id")?;
                            let p=sessions.get_mut(id).ok_or("Unknown terminal session")?;
                            if !p.authorized(&req.args){return Err("Terminal desktop lease inactive or room capability required".into());}
                            let _activity=if matches!(req.name.as_str(),"terminal_read"|"terminal_transcript_local"){None}else{p.lease.as_ref().map(|l|l.activity(false)).transpose()?.flatten()};
                            if req.name!="terminal_stop"&&req.name!="terminal_close"&&!p.reconcile_desktop(){return Err("Terminal desktop placement failed".into());}
                            match req.name.as_str(){
                                "terminal_transcript_local"=>p.transcript(),
                                "terminal_read"=>p.read(req.args["offset"].as_u64().unwrap_or(0).min(usize::MAX as u64) as usize),
                                "terminal_input" | "terminal_interact"=>{
                                    if p.visible{return Err("Visible console accepts local keyboard only; use ConPTY for remote input".into());}
                                    let text=req.args["text"].as_str().ok_or("Missing text")?;
                                    if text.len()>4096||text.contains('\0'){return Err("Invalid input".into());}
                                    if p.exit_code()?.is_some(){return Err("Process exited".into());}
                                    let mut data=text.as_bytes().to_vec();if req.args["newline"]!=false{if p.pseudo.is_some(){data.push(b'\r');}else{data.extend_from_slice(b"\r\n");}}
                                    let output = p.output.lock().map_err(|_| "Output lock unavailable")?;
                                    let offset = output.dropped.saturating_add(output.bytes.len());
                                    p.input.as_ref().ok_or("Input closed")?.try_send(data).map_err(|_|"Terminal input busy or closed")?;
                                    if req.name == "terminal_interact" {
                                        Ok(json!({"queued":true,"input_offset":offset}))
                                    } else { Ok(json!({"queued":true})) }
                                }
                                "terminal_resize"=>{p.resize(req.args["cols"].as_u64().ok_or("Missing cols")?,req.args["rows"].as_u64().ok_or("Missing rows")?)?;Ok(json!({"resized":true}))}
                                "terminal_eof"=>{if p.visible{return Err("Visible console is local-only".into());}p.input.take();Ok(json!({"input_closed":true}))}
                                "terminal_stop"=>{p.stop()?;Ok(json!({"stopped":true}))}
                                "terminal_close"=>{sessions.remove(id);Ok(json!({"closed":true}))}
                                _=>Err("Unknown terminal operation".into())
                            }
                        }
                    }
                })();
                let _=req.reply.send(result);
            }
            let mut confirmed=true;
            for process in sessions.values(){if process.stop().is_err(){confirmed=false;}}
            drop(sessions);
            confirmation.store(confirmed,Ordering::Release);
        }).map_err(|e|e.to_string())?;
        Ok(Self {
            tx,
            stop,
            generation,
            worker: Mutex::new(Some(worker)),
            cleanup_confirmed,
        })
    }
    pub fn clear(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    pub fn shutdown(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn wait_shutdown(&self, timeout: Duration) -> bool {
        self.shutdown();
        let Ok(mut worker) = self.worker.lock() else {
            return false;
        };
        let deadline = std::time::Instant::now() + timeout;
        while worker.as_ref().is_some_and(|j| !j.is_finished()) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        worker.take().is_none_or(|j| j.join().is_ok())
            && self
                .cleanup_confirmed
                .load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn call(&self, name: &str, args: Value) -> Result<Value> {
        if self.stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Terminal stopped".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Request {
                generation: self.generation.load(std::sync::atomic::Ordering::Acquire),
                name: name.into(),
                args,
                reply: tx,
            })
            .map_err(|_| "Terminal worker busy")?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Terminal worker timeout; outcome uncertain")?
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rolling_output_and_transcript() {
        let mut o = Output::default();
        o.push(&vec![b'a'; OUTPUT_LIMIT]);
        o.push(b"tail");
        assert_eq!(o.bytes.len(), OUTPUT_LIMIT);
        assert_eq!(o.dropped, 4);
        let first = o.slice(0);
        assert_eq!(first["gap"], true);
        assert_eq!(first["start_offset"], 4);
        let end = o.slice(OUTPUT_LIMIT);
        assert_eq!(end["output"], "tail");
        assert_eq!(end["next_offset"], OUTPUT_LIMIT + 4);
        assert_eq!(
            plain_transcript(b"\x1b[31mred\x1b[0m\r\n\x1b]0;hidden\x07text"),
            "red\ntext"
        );
    }
    #[test]
    fn legacy_path_budget_counts_utf16() {
        assert_eq!(path_headroom(&"a".repeat(200)).unwrap(), 58);
        assert!(path_headroom(&"a".repeat(201)).is_err());
        assert_eq!(path_headroom(&"😀".repeat(100)).unwrap(), 58);
        assert!(path_headroom(&"😀".repeat(101)).is_err());
    }
    #[test]
    fn command_permissions() {
        assert!(command(Mode::Full, &json!({"shell":"cmd","operation":"version"})).is_ok());
        assert!(command(Mode::Full, &json!({"command":"echo test"})).is_ok());
        assert!(command(Mode::Write, &json!({"command":"echo test"})).is_err());
        assert!(command(Mode::Full, &json!({"pty":true,"interactive":true})).is_ok());
        assert!(command(Mode::Full, &json!({"visible":true,"command":"echo test"})).is_err());
        assert!(command(Mode::Unlock, &json!({"command":"Write-Output 'fixture'"})).is_ok());
        assert!(command(Mode::Read, &json!({"operation":"version"})).is_err());
    }
}
