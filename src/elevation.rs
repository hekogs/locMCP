use serde_json::{Value, json};
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::*,
    UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
};
type Result<T> = std::result::Result<T, String>;
struct Process(usize);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as HANDLE);
        }
    }
}
impl Process {
    fn exit(&self) -> Option<u32> {
        unsafe {
            let h = self.0 as HANDLE;
            let mut code = 0;
            if WaitForSingleObject(h, 0) == WAIT_OBJECT_0 && GetExitCodeProcess(h, &mut code) != 0 {
                Some(code)
            } else {
                None
            }
        }
    }
}
#[derive(Default)]
pub struct Broker {
    last: Option<(String, &'static str)>,
    running: Option<(String, Process)>,
}
fn validate_command(command: &str) -> Result<()> {
    if command.trim().is_empty()
        || command.len() > 1024
        || !command.bytes().all(|b| (32..=126).contains(&b))
    {
        return Err("Use one printable ASCII PowerShell command, max 1024 bytes".into());
    }
    Ok(())
}
impl Broker {
    fn refresh(&mut self) {
        if let Some((id, p)) = &self.running
            && p.exit().is_some()
        {
            let id = id.clone();
            self.running.take();
            self.last = Some((id, "finished"));
        }
    }
    pub fn start(
        &mut self,
        workspace: &Path,
        command: &str,
        authorized: impl Fn() -> bool,
    ) -> Result<Value> {
        self.refresh();
        validate_command(command)?;
        if self.running.is_some() {
            return Err("An elevated process is already active".into());
        }
        if !authorized() {
            return Err("Unlock access revoked".into());
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        match launch(workspace, command, authorized) {
            Ok(process) => {
                self.running = Some((id.clone(), process));
                self.status(&id)
            }
            Err(e) => {
                self.last = Some((id, "launch_failed_or_canceled"));
                Err(e)
            }
        }
    }
    pub(crate) fn has_running(&mut self) -> bool {
        self.refresh();
        self.running.is_some()
    }
    pub fn status(&mut self, id: &str) -> Result<Value> {
        self.refresh();
        let state = if self.running.as_ref().is_some_and(|(v, _)| v == id) {
            "launched"
        } else if let Some((_, state)) = self.last.as_ref().filter(|(v, _)| v == id) {
            *state
        } else {
            return Err("Unknown elevated process".into());
        };
        Ok(
            json!({"request_id":id,"state":state,"note":"Local visible elevated process; no MCP input, output or remote stop."}),
        )
    }
}
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn launch(workspace: &Path, command: &str, authorized: impl Fn() -> bool) -> Result<Process> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?;
    let exe = std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    if !exe.is_file() {
        return Err("Windows PowerShell is unavailable".into());
    }
    let canonical = std::fs::canonicalize(workspace).map_err(|e| e.to_string())?;
    if canonical != workspace {
        return Err("Workspace identity changed".into());
    }
    let ordinary = canonical.to_str().ok_or("Invalid workspace")?;
    let ordinary = ordinary.strip_prefix(r"\\?\").unwrap_or(ordinary);
    let b = ordinary.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err("Elevation requires a local drive workspace".into());
    }
    let cwd = wide(std::ffi::OsStr::new(ordinary));
    let verb = wide(std::ffi::OsStr::new("runas"));
    let file = wide(exe.as_os_str());
    let encoded = STANDARD.encode(
        command
            .encode_utf16()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    let parameters = wide(std::ffi::OsStr::new(&format!(
        "-NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}"
    )));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = parameters.as_ptr();
        info.lpDirectory = cwd.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if !authorized() {
            return Err("Unlock access revoked".into());
        }
        if ShellExecuteExW(&mut info) == 0 {
            return Err(format!(
                "Windows elevation canceled or failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        if info.hProcess.is_null() {
            return Err("Windows did not return a process handle; launch outcome uncertain".into());
        }
        Ok(Process(info.hProcess as usize))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_without_launching() {
        assert!(validate_command("").is_err());
        assert!(validate_command("echo test\nexit").is_err());
        assert!(validate_command(&"x".repeat(1025)).is_err());
        assert!(validate_command("Write-Output 'fixture'").is_ok());
        let mut b = Broker::default();
        assert!(
            b.start(Path::new("."), "Write-Output 'fixture'", || false)
                .is_err()
        );
        assert!(b.status("unknown").is_err());
    }
}
