use serde_json::json;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
static LOCK: Mutex<()> = Mutex::new(());
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const BACKUPS: usize = 4;
fn safe_dir(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err(io::Error::other("Unsafe audit directory"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Redirected audit directory"));
        }
    }
    Ok(())
}
#[cfg(windows)]
fn handle_info(
    file: &fs::File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("Redirected audit handle"));
    }
    Ok(info)
}

#[cfg(windows)]
fn directory_guard(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if handle_info(&file)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::other("Unsafe audit directory handle"));
    }
    Ok(file)
}

fn safe_file(path: &Path) -> io::Result<Option<u64>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(io::Error::other("Unsafe audit file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Redirected audit file"));
        }
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        let f = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let info = handle_info(&f)?;
        if info.nNumberOfLinks != 1 || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err(io::Error::other("Linked or unsafe audit file"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err(io::Error::other("Linked audit file"));
        }
    }
    Ok(Some(m.len()))
}
fn write_record(dir: &Path, line: &[u8], max: u64) -> io::Result<()> {
    write_named(dir, "audit.jsonl", line, max)
}
fn write_named(dir: &Path, name: &str, line: &[u8], max: u64) -> io::Result<()> {
    let _lock = LOCK
        .lock()
        .map_err(|_| io::Error::other("Audit lock unavailable"))?;
    write_named_locked(dir, name, line, max)
}
fn write_named_locked(dir: &Path, name: &str, line: &[u8], max: u64) -> io::Result<()> {
    if line.len() as u64 > max {
        return Err(io::Error::other("Audit record too large"));
    }
    #[cfg(windows)]
    let _parent = directory_guard(
        dir.parent()
            .ok_or(io::Error::other("Audit parent unavailable"))?,
    )?;
    safe_dir(dir)?;
    #[cfg(windows)]
    let _directory = directory_guard(dir)?;
    let lock_path = dir.join("audit.lock");
    #[cfg(unix)]
    safe_file(&lock_path)?;
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0).custom_flags(0x00200000);
    }
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    let _cross = loop {
        match opts.open(&lock_path) {
            Ok(f) => {
                #[cfg(windows)]
                {
                    use std::os::windows::io::AsRawHandle;
                    use windows_sys::Win32::Storage::FileSystem::*;
                    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
                    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0
                        || info.nNumberOfLinks != 1
                        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    {
                        return Err(io::Error::other("Unsafe audit lock"));
                    }
                    break f;
                }
                #[cfg(not(windows))]
                {
                    if f.try_lock().is_ok() {
                        break f;
                    }
                }
            }
            Err(e) if e.raw_os_error() == Some(32) && Instant::now() < deadline => {}
            Err(e) => return Err(e),
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("Audit lock busy"));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let current = dir.join(name);
    for i in 1..=BACKUPS {
        safe_file(&dir.join(format!("{name}.{i}")))?;
    }
    if safe_file(&current)?
        .unwrap_or(0)
        .saturating_add(line.len() as u64)
        > max
    {
        let backup = |n| dir.join(format!("{name}.{n}"));
        for i in 1..=BACKUPS {
            safe_file(&backup(i))?;
        }
        if safe_file(&backup(BACKUPS))?.is_some() {
            fs::remove_file(backup(BACKUPS))?;
        }
        for i in (1..BACKUPS).rev() {
            if safe_file(&backup(i))?.is_some() {
                fs::rename(backup(i), backup(i + 1))?;
            }
        }
        if safe_file(&current)?.is_some() {
            fs::rename(&current, backup(1))?;
        }
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0).custom_flags(0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&current)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::*;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(io::Error::other("Unsafe audit handle"));
        }
    }
    file.write_all(line)?;
    file.sync_data()
}
fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn log_dir() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe
        .parent()
        .ok_or(io::Error::other("Executable directory unavailable"))?
        .join("Logs"))
}
#[derive(Clone, Copy, Debug)]
pub enum Source {
    Core,
    Gateway,
    Ui,
    Tunnel,
    Browser,
    Desktop,
    Terminal,
    Security,
    Settings,
    Artifact,
    Task,
    Files,
}
#[derive(Clone, Copy, Debug)]
pub enum Failure {
    OperationFailed,
    InitializationFailed,
    PersistenceFailed,
    Panic,
    AuditUnavailable,
    Interrupted,
    ConnectionLost,
    ShutdownFailed,
}
pub fn diagnostic(source: Source, failure: Failure) {
    if let Ok(dir) = log_dir() {
        if matches!(failure, Failure::Panic) {
            if let Ok(_lock) = LOCK.try_lock()
                && let Ok(line) = diagnostic_line(source, failure, None)
            {
                let _ = write_named_locked(&dir, "control-panel-error.log", &line, MAX_BYTES);
            }
        } else {
            let _ = diagnostic_at(&dir, source, failure);
        }
    }
}
fn diagnostic_at(dir: &Path, source: Source, failure: Failure) -> io::Result<()> {
    let line = diagnostic_line(source, failure, None)?;
    write_named(dir, "control-panel-error.log", &line, MAX_BYTES)
}
fn diagnostic_line(
    source: Source,
    failure: Failure,
    event: Option<&Event<'_>>,
) -> io::Result<Vec<u8>> {
    let mut record = json!({"time_unix":timestamp(),"level":"ERROR","source":format!("{source:?}"),"code":format!("{failure:?}")});
    if let Some(e) = event {
        record["event_id"] = json!(e.id);
        record["endpoint"] = json!(e.audit.endpoint);
        record["operation"] = json!(e.operation);
    }
    let mut line = serde_json::to_vec(&record)?;
    line.push(b'\n');
    Ok(line)
}
fn initialize_at(dir: &Path) -> io::Result<()> {
    write_record(dir, b"", MAX_BYTES)?;
    write_named(dir, "control-panel-error.log", b"", MAX_BYTES)
}
pub fn initialize() -> io::Result<()> {
    initialize_at(&log_dir()?)
}
fn source_for(op: &str) -> Source {
    if op.starts_with("browser_") {
        Source::Browser
    } else if op.starts_with("terminal_") {
        Source::Terminal
    } else if op.starts_with("agent_") {
        Source::Desktop
    } else if op.starts_with("workspace_") {
        Source::Files
    } else if op.starts_with("artifact_") {
        Source::Artifact
    } else if op.starts_with("task_") {
        Source::Task
    } else if op.starts_with("policy_") {
        Source::Security
    } else {
        Source::Gateway
    }
}
pub(crate) struct Audit {
    dir: PathBuf,
    endpoint: String,
}
impl Audit {
    pub fn new() -> io::Result<Self> {
        let dir = log_dir()?;
        initialize_at(&dir)?;
        Ok(Self {
            dir,
            endpoint: uuid::Uuid::new_v4().simple().to_string(),
        })
    }
    fn record(
        &self,
        operation: &str,
        mode: &str,
        id: &str,
        stage: &str,
        elapsed: u128,
    ) -> io::Result<()> {
        let mut line = serde_json::to_vec(
            &json!({"time_unix":timestamp(),"endpoint":self.endpoint,"event_id":id,"operation":operation,"mode":mode,"stage":stage,"elapsed_ms":elapsed}),
        )?;
        line.push(b'\n');
        write_record(&self.dir, &line, MAX_BYTES)
    }
    pub fn begin<'a>(
        &'a self,
        operation: &'static str,
        mode: &'static str,
    ) -> io::Result<Event<'a>> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        self.record(operation, mode, &id, "begin", 0)?;
        Ok(Event {
            audit: self,
            operation,
            mode,
            id,
            start: Instant::now(),
            finished: false,
        })
    }
}
pub(crate) struct Event<'a> {
    audit: &'a Audit,
    operation: &'static str,
    mode: &'static str,
    id: String,
    start: Instant,
    finished: bool,
}
impl Event<'_> {
    pub fn finish(mut self, success: bool) {
        self.finished = true;
        let result = self.audit.record(
            self.operation,
            self.mode,
            &self.id,
            if success {
                "success"
            } else {
                "denied_or_error"
            },
            self.start.elapsed().as_millis(),
        );
        if result.is_err() {
            diagnostic(Source::Security, Failure::AuditUnavailable);
        }
        if !success {
            self.log_failure(Failure::OperationFailed);
        }
    }
    fn log_failure(&self, failure: Failure) {
        if let Ok(line) = diagnostic_line(source_for(self.operation), failure, Some(self)) {
            let _ = write_named(&self.audit.dir, "control-panel-error.log", &line, MAX_BYTES);
        }
    }
}
impl Drop for Event<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.audit.record(
                self.operation,
                self.mode,
                &self.id,
                "interrupted",
                self.start.elapsed().as_millis(),
            );
            self.log_failure(Failure::Interrupted);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_and_reference_safety() {
        let root = std::env::temp_dir().join(format!("locmcp-log-safety-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("Logs");
        initialize_at(&dir).unwrap();
        assert_eq!(fs::metadata(dir.join("audit.jsonl")).unwrap().len(), 0);
        assert_eq!(
            fs::metadata(dir.join("control-panel-error.log"))
                .unwrap()
                .len(),
            0
        );
        #[cfg(windows)]
        {
            let guard = directory_guard(&dir).unwrap();
            assert!(fs::rename(&dir, root.join("renamed")).is_err());
            drop(guard);
        }
        let victim = root.join("victim");
        fs::write(&victim, b"untouched fixture").unwrap();
        for name in [
            "audit.jsonl",
            "audit.jsonl.1",
            "control-panel-error.log",
            "control-panel-error.log.4",
            "audit.lock",
        ] {
            let path = dir.join(name);
            if path.exists() {
                fs::remove_file(&path).unwrap();
            }
            fs::hard_link(&victim, &path).unwrap();
            assert!(initialize_at(&dir).is_err(), "accepted linked file: {name}");
            assert_eq!(fs::read(&victim).unwrap(), b"untouched fixture");
            fs::remove_file(path).unwrap();
            initialize_at(&dir).unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(&dir)
                .arg(&other)
                .status()
                .unwrap();
            assert!(status.success());
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, &dir).unwrap();
        assert!(initialize_at(&dir).is_err());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        #[cfg(windows)]
        fs::remove_dir(&dir).unwrap();
        #[cfg(unix)]
        fs::remove_file(&dir).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn diagnostic_rotation_and_correlation() {
        let root = std::env::temp_dir().join(format!("locmcp-log-rotate-{}", uuid::Uuid::new_v4()));
        initialize_at(&root).unwrap();
        for i in 0..12 {
            let line = format!("{{\"fixture\":{i}}}\n");
            write_named(&root, "control-panel-error.log", line.as_bytes(), 18).unwrap();
        }
        for i in 1..=4 {
            let path = root.join(format!("control-panel-error.log.{i}"));
            assert!(fs::metadata(path).unwrap().len() <= 18);
        }
        assert!(!root.join("control-panel-error.log.5").exists());
        let a = Audit {
            dir: root.clone(),
            endpoint: "fixture".into(),
        };
        let event = a.begin("browser_snapshot", "Read").unwrap();
        let id = event.id.clone();
        event.finish(false);
        let last = fs::read_to_string(root.join("control-panel-error.log")).unwrap();
        let v: serde_json::Value = serde_json::from_str(last.lines().last().unwrap()).unwrap();
        assert_eq!(v["source"], "Browser");
        assert_eq!(v["operation"], "browser_snapshot");
        assert_eq!(v["event_id"], id);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn rotation_and_metadata() {
        let dir = std::env::temp_dir().join(format!("locmcp-audit-test-{}", uuid::Uuid::new_v4()));
        safe_dir(&dir).unwrap();
        for _ in 0..12 {
            write_record(&dir, b"{\"stage\":\"success\"}\n", 30).unwrap();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);
        let a = Audit {
            dir: dir.clone(),
            endpoint: "fixture".into(),
        };
        a.begin("workspace_read", "Read").unwrap().finish(false);
        let s = fs::read_to_string(dir.join("audit.jsonl")).unwrap();
        assert!(s.contains("denied_or_error"));
        assert!(s.contains("workspace_read"));
        assert!(!s.contains("arguments"));
        let d = fs::read_to_string(dir.join("control-panel-error.log")).unwrap();
        assert!(d.contains("Files") && d.contains("OperationFailed"));
        fs::remove_dir_all(dir).unwrap();
    }
}
