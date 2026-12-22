#![cfg(windows)]
use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;
fn directory(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p).map_err(|e| e.to_string())?;
    if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
        return Err("Invalid or redirected profile directory".into());
    }
    Ok(())
}
fn make_dir(p: &Path) -> Result<()> {
    match fs::create_dir(p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.to_string()),
    }
    directory(p)
}
pub struct GrantScope {
    root: PathBuf,
    persistent: PathBuf,
}
impl GrantScope {
    pub fn new(workspace: &Path, namespace: &str) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
                .join("locMCP");
        make_dir(&base)?;
        let workspace = fs::canonicalize(workspace).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        hash.update(namespace.as_bytes());
        hash.update([0]);
        use std::os::windows::ffi::OsStrExt;
        for c in workspace.as_os_str().encode_wide() {
            hash.update(c.to_le_bytes());
        }
        let store = base.join("browser-profiles-v3");
        make_dir(&store)?;
        let persistent = store.join(format!("{:x}", hash.finalize()));
        make_dir(&persistent)?;
        let root = base.join("browser-grants-v2");
        make_dir(&root)?;
        let root = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&root).map_err(|e| e.to_string())?;
        Ok(Self { root, persistent })
    }
    fn profiles(&self) -> Result<PathBuf> {
        directory(&self.root)?;
        directory(&self.persistent)?;
        Ok(self.persistent.clone())
    }
}
impl Drop for GrantScope {
    fn drop(&mut self) {
        for _ in 0..10 {
            match fs::remove_dir_all(&self.root) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
    }
}
fn valid(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && uuid::Uuid::parse_str(id).is_ok()
}
fn marker(exe: &Path) -> Result<String> {
    Ok(fs::canonicalize(exe)
        .map_err(|e| e.to_string())?
        .to_str()
        .ok_or("Invalid executable path")?
        .to_owned())
}
fn read_marker(dir: &Path, exe: &Path) -> Result<()> {
    directory(dir)?;
    let p = dir.join("browser.txt");
    let m = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
    if !m.is_file() || m.file_attributes() & 0x400 != 0 || m.len() > 8192 {
        return Err("Invalid managed profile marker".into());
    }
    if fs::read_to_string(p).map_err(|e| e.to_string())? != marker(exe)? {
        return Err("Profile belongs to another browser executable".into());
    }
    Ok(())
}
fn exclusive_lock(path: &Path) -> Result<File> {
    if let Ok(m) = fs::symlink_metadata(path)
        && (!m.is_file() || m.file_attributes() & 0x400 != 0)
    {
        return Err("Invalid profile lock".into());
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(|_| "Profile store or session is already in use".into())
}
pub struct Profile {
    pub path: PathBuf,
    pub id: Option<String>,
    _lock: Option<File>,
}
impl Profile {
    pub fn open(scope: &GrantScope, exe: &Path, persist: bool, id: Option<&str>) -> Result<Self> {
        if id.is_none() && !persist {
            directory(&scope.root)?;
            let root = scope.root.join("sessions");
            make_dir(&root)?;
            let path = root.join(uuid::Uuid::new_v4().simple().to_string());
            fs::create_dir(&path).map_err(|e| e.to_string())?;
            return Ok(Self {
                path,
                id: None,
                _lock: None,
            });
        }
        let root = scope.profiles()?;
        let _store = exclusive_lock(&root.join("store.lock"))?;
        let (id, new) = match id {
            Some(id) if valid(id) => (id.to_owned(), false),
            Some(_) => return Err("Invalid managed profile ID".into()),
            None => (uuid::Uuid::new_v4().simple().to_string(), true),
        };
        let dir = root.join(&id);
        if new {
            let count = fs::read_dir(&root)
                .map_err(|e| e.to_string())?
                .filter(|e| {
                    e.as_ref()
                        .ok()
                        .is_some_and(|e| e.file_name().to_str().is_some_and(valid))
                })
                .count();
            if count >= 32 {
                return Err("Maximum 32 saved profiles per workspace and endpoint".into());
            }
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
            fs::write(dir.join("browser.txt"), marker(exe)?).map_err(|e| e.to_string())?;
            fs::create_dir(dir.join("data")).map_err(|e| e.to_string())?;
        }
        read_marker(&dir, exe)?;
        let path = dir.join("data");
        directory(&path)?;
        let lock = exclusive_lock(&dir.join("session.lock"))?;
        Ok(Self {
            path,
            id: Some(id),
            _lock: Some(lock),
        })
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        if self.id.is_none() {
            for _ in 0..10 {
                match fs::remove_dir_all(&self.path) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
                }
            }
        }
    }
}
pub fn delete(scope: &GrantScope, exe: &Path, id: &str) -> Result<()> {
    if !valid(id) {
        return Err("Invalid managed profile ID".into());
    }
    let root = scope.profiles()?;
    let _store = exclusive_lock(&root.join("store.lock"))?;
    let dir = root.join(id);
    read_marker(&dir, exe)?;
    directory(&dir.join("data"))?;
    let lock = exclusive_lock(&dir.join("session.lock"))?;
    drop(lock);
    fs::remove_dir_all(&dir).map_err(|e| e.to_string())
}
pub fn list(scope: &GrantScope, exe: &Path) -> Result<Vec<String>> {
    let root = scope.profiles()?;
    let _store = exclusive_lock(&root.join("store.lock"))?;
    let mut out = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())?.take(512) {
        let entry = entry.map_err(|e| e.to_string())?;
        if let Some(id) = entry.file_name().to_str().filter(|id| valid(id))
            && read_marker(&entry.path(), exe).is_ok()
            && directory(&entry.path().join("data")).is_ok()
        {
            out.push(id.to_owned());
        }
    }
    out.sort();
    Ok(out)
}
pub fn clear(scope: &GrantScope, exe: &Path, id: &str) -> Result<()> {
    if !valid(id) {
        return Err("Invalid managed profile ID".into());
    }
    let root = scope.profiles()?;
    let _store = exclusive_lock(&root.join("store.lock"))?;
    let dir = root.join(id);
    read_marker(&dir, exe)?;
    let lock = exclusive_lock(&dir.join("session.lock"))?;
    let data = dir.join("data");
    directory(&data)?;
    let retired = dir.join(format!("retired-{}", uuid::Uuid::new_v4().simple()));
    fs::rename(&data, &retired).map_err(|e| e.to_string())?;
    if let Err(e) = fs::create_dir(&data) {
        fs::rename(&retired, &data).map_err(|_| "Profile cleanup and rollback both failed")?;
        return Err(e.to_string());
    }
    fs::remove_dir_all(&retired).map_err(|_| "New profile is empty but retired data could not be removed; retry by deleting the idle profile".to_owned())?;
    drop(lock);
    Ok(())
}
pub struct UploadStaging {
    dir: PathBuf,
    bytes: usize,
    files: usize,
}
impl UploadStaging {
    pub fn new() -> Result<Self> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
                .join("locMCP");
        make_dir(&base)?;
        let root = base.join("browser-upload-staging");
        make_dir(&root)?;
        let dir = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        Ok(Self {
            dir,
            bytes: 0,
            files: 0,
        })
    }
    pub fn stage(
        &mut self,
        ws: &crate::policy::Workspace,
        paths: &serde_json::Value,
    ) -> Result<Vec<String>> {
        let paths = paths
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 5)
            .ok_or("Expected 1–5 workspace-relative files")?;
        if self.files + paths.len() > 32 {
            return Err("Session upload file limit reached".into());
        }
        let mut source = Vec::new();
        let mut total = 0;
        for v in paths {
            let path = v.as_str().ok_or("Invalid upload path")?;
            if path.is_empty() || path.len() > 1024 {
                return Err("Invalid upload path".into());
            }
            let name = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Invalid file name")?
                .to_owned();
            let bytes = ws.read_bytes(path)?;
            total += bytes.len();
            source.push((name, bytes));
        }
        if self.bytes + total > 16 * 1024 * 1024 {
            return Err("Session upload byte limit reached".into());
        }
        let mut out = Vec::new();
        for (name, bytes) in source {
            let sub = self.dir.join(uuid::Uuid::new_v4().simple().to_string());
            fs::create_dir(&sub).map_err(|e| e.to_string())?;
            let path = sub.join(name);
            use std::io::Write;
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| e.to_string())?;
            self.files += 1;
            self.bytes += bytes.len();
            f.write_all(&bytes).map_err(|e| e.to_string())?;
            out.push(path.to_str().ok_or("Invalid staging path")?.to_owned());
        }
        Ok(out)
    }
}
impl Drop for UploadStaging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
pub struct DownloadStaging {
    pub dir: PathBuf,
    pub used: bool,
}
impl DownloadStaging {
    pub fn new() -> Result<Self> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
                .join("locMCP");
        make_dir(&base)?;
        let root = base.join("browser-download-staging");
        make_dir(&root)?;
        let dir = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        Ok(Self { dir, used: false })
    }
    pub fn export(
        &mut self,
        guid: &str,
        workspace: &crate::policy::Workspace,
        path: &str,
    ) -> Result<usize> {
        if self.used {
            return Err("Download already exported".into());
        }
        if guid.len() != 36 || uuid::Uuid::parse_str(guid).is_err() {
            return Err("Invalid download GUID".into());
        }
        let bytes = crate::policy::Workspace::open_download_staging(&self.dir)?.read_bytes(guid)?;
        workspace.create_bytes(crate::policy::Mode::Full, path, &bytes)?;
        self.used = true;
        Ok(bytes.len())
    }
}
impl Drop for DownloadStaging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn temporary_profile_is_removed() {
        let root = std::env::temp_dir().join(format!("locmcp-cleanup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("fixture"), b"synthetic profile content").unwrap();
        drop(super::Profile {
            path: root.clone(),
            id: None,
            _lock: None,
        });
        assert!(!root.exists());
    }
    #[test]
    fn profiles_survive_grants_and_delete_is_locked() {
        let ws = std::env::temp_dir().join(format!("locmcp-profile-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&ws).unwrap();
        let a = super::GrantScope::new(&ws, "local").unwrap();
        let b = super::GrantScope::new(&ws, "remote").unwrap();
        let exe = std::env::current_exe().unwrap();
        let p = super::Profile::open(&a, &exe, true, None).unwrap();
        let id = p.id.clone().unwrap();
        std::fs::write(p.path.join("fixture"), b"saved").unwrap();
        assert!(super::list(&b, &exe).unwrap().is_empty());
        assert!(super::Profile::open(&b, &exe, true, Some(&id)).is_err());
        assert!(super::delete(&a, &exe, &id).is_err());
        assert!(super::Profile::open(&a, &exe, true, Some(&id)).is_err());
        drop(p);
        let root = a.root.clone();
        let saved = a.persistent.clone();
        let other = b.persistent.clone();
        drop(a);
        assert!(!root.exists());
        let c = super::GrantScope::new(&ws, "local").unwrap();
        let p = super::Profile::open(&c, &exe, true, Some(&id)).unwrap();
        assert_eq!(std::fs::read(p.path.join("fixture")).unwrap(), b"saved");
        drop(p);
        super::delete(&c, &exe, &id).unwrap();
        assert!(super::list(&c, &exe).unwrap().is_empty());
        drop(c);
        drop(b);
        std::fs::remove_dir_all(saved).unwrap();
        std::fs::remove_dir_all(other).unwrap();
        std::fs::remove_dir_all(ws).unwrap();
    }
    #[test]
    fn ids() {
        assert!(super::valid("123456781234123412341234567890ab"));
        for v in [
            "../personal",
            "C:\\",
            "1234",
            "123456781234123412341234567890AB",
        ] {
            assert!(!super::valid(v));
        }
    }
}
