#![cfg(windows)]
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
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
fn failure(label: &str) -> String {
    format!("{label}: {}", std::io::Error::last_os_error())
}
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn quote(s: &std::ffi::OsStr) -> Result<String> {
    let s = s
        .to_str()
        .ok_or("Non-Unicode browser path is unsupported")?;
    if s.contains(['"', '\0']) {
        return Err("Invalid browser argument".into());
    }
    let trailing = s.chars().rev().take_while(|c| *c == '\\').count();
    Ok(format!("\"{}{}\"", s, "\\".repeat(trailing)))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Chromium,
    Firefox,
}
fn engine(path: &Path) -> Result<Engine> {
    let exe = path
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match exe.as_str() {
        "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe" => Ok(Engine::Chromium),
        "firefox.exe" => Ok(Engine::Firefox),
        _ => Err("Unsupported browser executable".into()),
    }
}
fn arguments(path: &Path, profile: &Path) -> Result<String> {
    let executable = quote(path.as_os_str())?;
    let profile = quote(profile.as_os_str())?;
    Ok(match engine(path)? {
        Engine::Chromium => format!(
            "{executable} --user-data-dir={profile} --no-first-run --no-default-browser-check --disable-sync about:blank"
        ),
        Engine::Firefox => format!("{executable} -no-remote -profile {profile} about:blank"),
    })
}
pub struct BrowserSession {
    job: Handle,
    profile: PathBuf,
}
impl BrowserSession {
    pub fn launch_local(browser: &Path) -> Result<Self> {
        engine(browser)?;
        if !browser.is_absolute() || !browser.is_file() {
            return Err("Choose an existing absolute browser executable".into());
        }
        let root =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
                .join("locMCP")
                .join("browser-sessions");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let profile = root.join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir(&profile).map_err(|e| e.to_string())?;
        let mut command = wide(std::ffi::OsStr::new(&arguments(browser, &profile)?));
        let exe = wide(browser.as_os_str());
        unsafe {
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(failure("CreateJobObjectW"));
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
                return Err(failure("SetInformationJobObject"));
            }
            let mut startup: STARTUPINFOW = std::mem::zeroed();
            startup.cb = std::mem::size_of_val(&startup) as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            if CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED,
                ptr::null(),
                ptr::null(),
                &startup,
                &mut pi,
            ) == 0
            {
                return Err(failure("CreateProcessW"));
            }
            let process = Handle(pi.hProcess);
            let thread = Handle(pi.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let e = failure("AssignProcessToJobObject");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
            if ResumeThread(thread.0) == u32::MAX {
                let e = failure("ResumeThread");
                TerminateJobObject(job.0, 1);
                return Err(e);
            }
            Ok(Self { job, profile })
        }
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn active_processes(&self) -> Result<u32> {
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
                return Err(failure("QueryInformationJobObject"));
            }
            Ok(info.ActiveProcesses)
        }
    }
    pub fn stop(&self) -> Result<()> {
        if unsafe { TerminateJobObject(self.job.0, 0) } == 0 {
            return Err(failure("TerminateJobObject"));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_is_explicit() {
        let cmd = arguments(
            Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            Path::new(r"C:\test profiles\session"),
        )
        .unwrap();
        assert!(cmd.contains(r#"--user-data-dir="C:\test profiles\session""#));
        assert!(!cmd.contains("remote-debugging"));
        assert!(cmd.ends_with("about:blank"));
        assert!(arguments(Path::new("cmd.exe"), Path::new("test")).is_err());
        let firefox = arguments(Path::new("firefox.exe"), Path::new("test")).unwrap();
        assert!(firefox.contains("-no-remote -profile"));
    }
}
