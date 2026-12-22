use super::*;
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::Write,
    os::windows::fs::MetadataExt,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::Instant,
};

#[derive(Serialize, Deserialize)]
struct Plan {
    version: String,
    files: BTreeMap<String, String>,
}
fn folder_id(p: &Path) -> Option<Uuid> {
    let name = p.file_name()?.to_str()?;
    let id = Uuid::parse_str(name.strip_prefix(".locmcp-update-")?).ok()?;
    (format!(".locmcp-update-{id}") == name).then_some(id)
}
impl Prepared {
    // Only hand off after all local servers and the owned tunnel have stopped.
    pub fn launch(mut self) -> Result<()> {
        let plan = Plan {
            version: self.version.clone(),
            files: self.hashes.clone(),
        };
        let bytes = serde_json::to_vec(&plan).map_err(|_| INVALID)?;
        let exe = self.dir.join("apply.exe");
        if crate::bundle::hash_reader(fs::File::open(&exe).map_err(|_| DISK)?).map_err(|_| DISK)?
            != crate::bundle::hash_reader(
                fs::File::open(env::current_exe().map_err(|_| DISK)?).map_err(|_| DISK)?,
            )
            .map_err(|_| DISK)?
        {
            return Err(INVALID);
        }
        let mut child = Command::new(exe)
            .arg("--apply-update")
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|_| DISK)?;
        let mut input = child.stdin.take().ok_or(DISK)?;
        input.write_all(&bytes).map_err(|_| DISK)?;
        drop(input);
        // The child owns the transaction directory from here on.
        self.dir = PathBuf::new();
        Ok(())
    }
}
fn safe_dir(dir: &Path) -> Result<()> {
    let m = fs::symlink_metadata(dir).map_err(|_| DISK)?;
    if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
        return Err(DISK);
    }
    Ok(())
}
fn checked_path(base: &Path, name: &str, create: bool) -> Result<PathBuf> {
    if !allowed(name) {
        return Err(INVALID);
    }
    safe_dir(base)?;
    let mut dir = base.to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        dir.push(part);
        if parts.peek().is_some() {
            if create && !dir.try_exists().map_err(|_| DISK)? {
                fs::create_dir(&dir).map_err(|_| DISK)?;
            }
            safe_dir(&dir)?;
        }
    }
    match fs::symlink_metadata(&dir) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dir),
        _ => Err(DISK),
    }
}
fn verify(path: &Path, hash: &str) -> Result<()> {
    crate::bundle::verify_file(path, hash).map_err(|_| INVALID)
}
struct Swap {
    live: PathBuf,
    old: Option<PathBuf>,
    installed: bool,
}
fn rollback(changes: &[Swap]) -> bool {
    let mut ok = true;
    for s in changes.iter().rev() {
        if s.installed && fs::remove_file(&s.live).is_err() {
            ok = false;
            continue;
        }
        if let Some(old) = &s.old
            && fs::rename(old, &s.live).is_err()
        {
            ok = false
        }
    }
    ok
}
#[derive(Debug, PartialEq)]
enum Outcome {
    Updated,
    Restored,
    Manual,
}
fn transaction(
    root: &Path,
    stage: &Path,
    plan: &Plan,
    launch: impl FnOnce() -> Result<()>,
) -> Outcome {
    let mut changes = Vec::new();
    let run = || -> Result<()> {
        layout(&plan.files)?;
        let backup = stage.join("old");
        fs::create_dir(&backup).map_err(|_| DISK)?;
        let mut names: Vec<_> = plan.files.keys().collect();
        names.sort_by_key(|n| n.as_str() == "locmcp.exe");
        for n in &names {
            verify(
                &checked_path(&stage.join("new"), n, false)?,
                &plan.files[*n],
            )?;
        }
        for n in names {
            let live = checked_path(root, n, true)?;
            let fresh = checked_path(&stage.join("new"), n, false)?;
            let old = if live.try_exists().map_err(|_| DISK)? {
                let save = checked_path(&backup, n, true)?;
                fs::rename(&live, &save).map_err(|_| DISK)?;
                Some(save)
            } else {
                None
            };
            changes.push(Swap {
                live: live.clone(),
                old,
                installed: false,
            });
            fs::rename(fresh, &live).map_err(|_| DISK)?;
            changes.last_mut().unwrap().installed = true;
            verify(&live, &plan.files[n])?;
        }
        launch()
    };
    if run().is_ok() {
        Outcome::Updated
    } else if rollback(&changes) {
        Outcome::Restored
    } else {
        Outcome::Manual
    }
}
fn await_ready(mut child: Child, stage: &Path, version: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return Err(DISK);
        }
        if fs::read_to_string(stage.join("ready")).is_ok_and(|s| s == version) {
            return Ok(());
        }
        sleep(Duration::from_millis(150));
    }
    if child.kill().is_ok() {
        let _ = child.wait();
    }
    Err(DISK)
}
fn apply() -> Result<()> {
    let exe = env::current_exe().map_err(|_| DISK)?;
    let stage = exe.parent().ok_or(DISK)?;
    let id = folder_id(stage).ok_or(INVALID)?;
    if exe.file_name() != Some("apply.exe".as_ref()) {
        return Err(INVALID);
    }
    let root = stage.parent().ok_or(DISK)?;
    safe_dir(root)?;
    safe_dir(stage)?;
    let plan: Plan = serde_json::from_reader(std::io::stdin().take(16384)).map_err(|_| INVALID)?;
    if parse_version(&plan.version)? <= parse_version(CURRENT)? {
        return Err(INVALID);
    }
    layout(&plan.files)?;
    let live = root.join("locmcp.exe");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut guard = Some(loop {
        if let Ok(lock) = crate::settings::instance_lock() {
            break lock;
        }
        if Instant::now() >= deadline {
            return Err(DISK);
        }
        sleep(Duration::from_millis(120));
    });
    verify(
        &live,
        &crate::bundle::hash_reader(fs::File::open(&exe).map_err(|_| DISK)?).map_err(|_| DISK)?,
    )?;
    // Windows may still be releasing the old image after closing the instance lock.
    sleep(Duration::from_millis(350));
    let result = transaction(root, stage, &plan, || {
        drop(guard.take());
        let child = Command::new(&live)
            .current_dir(root)
            .arg("--updated")
            .arg(id.to_string())
            .arg(&plan.version)
            .spawn()
            .map_err(|_| DISK)?;
        await_ready(child, stage, &plan.version)
    });
    drop(guard);
    if result == Outcome::Manual {
        return Err(DISK);
    }
    if result == Outcome::Restored {
        Command::new(&live)
            .current_dir(root)
            .arg("--rolled-back")
            .arg(id.to_string())
            .spawn()
            .map_err(|_| DISK)?;
    }
    Ok(())
}
pub fn helper_mode() -> bool {
    if env::args_os().nth(1).as_deref() != Some("--apply-update".as_ref()) {
        return false;
    }
    if apply().is_err() {
        rfd::MessageDialog::new()
            .set_title("locMCP")
            .set_description(
                "Update failed. Check the portable folder and any backup in .locmcp-update-*/old.",
            )
            .show();
    }
    true
}
pub fn acknowledge() -> Option<&'static str> {
    let mut args = env::args_os().skip(1);
    let status = args.next()?;
    if status != "--updated" && status != "--rolled-back" {
        return None;
    }
    let id = Uuid::parse_str(args.next()?.to_str()?).ok()?;
    let dir = env::current_exe()
        .ok()?
        .parent()?
        .join(format!(".locmcp-update-{id}"));
    safe_dir(&dir).ok()?;
    let success = status == "--updated";
    if success {
        if args.next().as_deref() != Some(CURRENT.as_ref())
            || crate::tunnel::bundled_client().is_err()
        {
            std::process::exit(2)
        }
        if fs::write(dir.join("ready"), CURRENT).is_err() {
            std::process::exit(3)
        }
    }
    std::thread::spawn(move || {
        // A normal Windows process keeps its executable locked until exit.
        for _ in 0..60 {
            sleep(Duration::from_millis(500));
            if safe_dir(&dir).is_err() {
                break;
            }
            if fs::remove_file(dir.join("apply.exe")).is_ok() {
                let _ = fs::remove_dir_all(&dir);
                break;
            }
        }
    });
    Some(if success {
        "Update installed."
    } else {
        "Update failed. Previous version restored."
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrade_rollback_and_preservation() {
        for case in 0..4 {
            let root = env::temp_dir().join(Uuid::new_v4().to_string());
            let stage = root.join("stage");
            let fresh = stage.join("new");
            let files = extract(&super::super::tests::fixture(false), "0.1.7", &fresh).unwrap();
            for name in [
                "workspace/keep",
                "Logs/keep",
                "settings.json",
                "locmcp.exe",
                "README.md",
            ] {
                let p = root.join(name);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, "original").unwrap();
            }
            if case == 2 {
                fs::write(fresh.join("locmcp.exe"), "modified").unwrap();
            }
            if case == 3 {
                fs::write(root.join("docs"), "blocked").unwrap();
            }
            let result = transaction(
                &root,
                &stage,
                &Plan {
                    version: "0.1.7".into(),
                    files,
                },
                || {
                    if case == 0 { Ok(()) } else { Err(DISK) }
                },
            );
            assert_eq!(
                result,
                if case == 0 {
                    Outcome::Updated
                } else {
                    Outcome::Restored
                }
            );
            for name in ["workspace/keep", "Logs/keep", "settings.json"] {
                assert_eq!(fs::read_to_string(root.join(name)).unwrap(), "original");
            }
            for name in ["locmcp.exe", "README.md"] {
                let expected = if case == 0 {
                    format!("MZ-{name}")
                } else {
                    "original".into()
                };
                assert_eq!(fs::read_to_string(root.join(name)).unwrap(), expected);
            }
            fs::remove_dir_all(root).unwrap();
        }
    }
}
