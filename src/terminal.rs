#![cfg(windows)]
use crate::policy::Mode;
use serde::Serialize;
use std::{
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
#[derive(Debug, Serialize)]
pub struct Output {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}
const LIMIT: usize = 64 * 1024;
fn script(operation: &str) -> Result<&'static str, String> {
    match operation {
        "version" => Ok("$PSVersionTable.PSVersion.ToString()"),
        "location" => Ok("(Get-Location).Path"),
        "list_workspace" => Ok("Get-ChildItem -LiteralPath . -Name | Select-Object -First 100"),
        _ => Err("Unsupported terminal operation; arbitrary scripts are not enabled".into()),
    }
}
fn drain(mut pipe: impl Read) -> std::io::Result<(String, bool)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    let mut truncated = false;
    loop {
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let keep = n.min(LIMIT.saturating_sub(out.len()));
        out.extend(&buf[..keep]);
        truncated |= keep < n;
    }
    Ok((String::from_utf8_lossy(&out).into_owned(), truncated))
}
pub fn run(mode: Mode, workspace: &Path, operation: &str) -> Result<Output, String> {
    if mode != Mode::Full {
        return Err("Full mode required".into());
    }
    let script = script(operation)?;
    let executable =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows system root unavailable")?)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
    let mut command = Command::new(executable);
    let fixed = format!(
        "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $ErrorActionPreference = 'Stop'; {script}"
    );
    let mut child = command
        .current_dir(workspace)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &fixed,
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("Missing stdout")?;
    let stderr = child.stderr.take().ok_or("Missing stderr")?;
    let out_thread = thread::spawn(move || drain(stdout));
    let err_thread = thread::spawn(move || drain(stderr));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if start.elapsed() < Duration::from_secs(8) => {
                thread::sleep(Duration::from_millis(40))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("PowerShell timeout".to_owned());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(e.to_string());
            }
        }
    };
    let (stdout, a) = out_thread
        .join()
        .map_err(|_| "stdout reader failed")?
        .map_err(|e| e.to_string())?;
    let (stderr, b) = err_thread
        .join()
        .map_err(|_| "stderr reader failed")?
        .map_err(|e| e.to_string())?;
    Ok(Output {
        exit_code: status?.code(),
        stdout,
        stderr,
        truncated: a || b,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn operation_allowlist() {
        assert!(script("version").is_ok());
        assert!(script("version; Get-Process").is_err());
    }
    #[test]
    fn real_powershell() {
        let root = std::env::temp_dir().join(format!("locmcp-terminal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("terminal-fixture.txt"), "fixture").unwrap();
        assert!(run(Mode::Read, &root, "version").is_err());
        assert!(run(Mode::Write, &root, "version").is_err());
        assert!(run(Mode::Full, &root, "Get-Process").is_err());
        let version = run(Mode::Full, &root, "version").unwrap();
        assert_eq!(version.exit_code, Some(0));
        assert!(!version.stdout.trim().is_empty());
        let list = run(Mode::Full, &root, "list_workspace").unwrap();
        assert_eq!(list.exit_code, Some(0));
        assert!(list.stdout.contains("terminal-fixture.txt"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
