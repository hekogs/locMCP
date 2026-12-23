#[path = "workspace_ops.rs"]
mod workspace_ops;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Read,
    Write,
    Full,
    Unlock,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Read, Self::Write, Self::Full, Self::Unlock];
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Write => "Write",
            Self::Full => "Full",
            Self::Unlock => "Unlock",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Read => "Read-only access to workspace files",
            Self::Write => "Read, create and edit workspace files",
            Self::Full => "Workspace files + shell + Agent Desktop + enabled browser",
            Self::Unlock => "Local files + unrestricted shell + Agent Desktop",
        }
    }
    pub fn can_control(self) -> bool {
        matches!(self, Self::Full | Self::Unlock)
    }
    pub fn can_write(self) -> bool {
        matches!(self, Self::Write | Self::Full | Self::Unlock)
    }
}
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone)]
pub struct Workspace {
    root: PathBuf,
    sensitive_allowed: bool,
}
const MAX_BYTES: u64 = 1024 * 1024;
const SENSITIVE_ERROR: &str = "Sensitive path denied; explicit local Unlock required";
fn sensitive(path: &Path) -> bool {
    let names: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    names.iter().any(|n| {
        n == ".locmcp-t"
            || n == ".env"
            || n.starts_with(".env.")
            || matches!(
                n.as_str(),
                ".ssh"
                    | ".gnupg"
                    | ".aws"
                    | ".azure"
                    | ".kube"
                    | ".npmrc"
                    | ".pypirc"
                    | ".netrc"
                    | "_netrc"
                    | ".git-credentials"
                    | "credentials.json"
                    | "secrets.json"
                    | "id_rsa"
                    | "id_ed25519"
                    | "id_ecdsa"
            )
            || n.ends_with(".pfx")
            || n.ends_with(".p12")
            || n.ends_with(".key")
            || n.ends_with(".pem")
    }) || names.windows(2).any(|p| {
        p[0] == "locmcp"
            && matches!(
                p[1].as_str(),
                "settings.json"
                    | "settings.tmp"
                    | "settings.bak"
                    | "instance.lock"
                    | "artifacts-v1"
                    | "security-audit"
                    | "task-rooms-v1"
                    | "terminal-temp-v1"
                    | "tunnel-runs"
                    | "browser-profiles-v1"
                    | "browser-grants-v2"
                    | "browser-profiles-v3"
                    | "browser-sessions"
                    | "browser-upload-staging"
                    | "browser-download-staging"
            )
    })
}
fn guard_sensitive(path: &Path, allowed: bool) -> Result<()> {
    static LOG_ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let logs = LOG_ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        Some(fs::canonicalize(exe.parent()?).ok()?.join("Logs"))
    });
    if let Some(logs) = logs {
        #[cfg(windows)]
        let protected = {
            let p = path.to_string_lossy().to_lowercase();
            let r = logs.to_string_lossy().to_lowercase();
            Path::new(&p).starts_with(Path::new(&r))
        };
        #[cfg(not(windows))]
        let protected = path.starts_with(logs);
        if protected {
            return Err("Application audit directory is protected".into());
        }
    }
    if !allowed && sensitive(path) {
        Err(SENSITIVE_ERROR.into())
    } else {
        Ok(())
    }
}
fn safe_meta(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if m.file_type().is_symlink() {
        return Err("Symbolic links are not allowed".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("Reparse points are not allowed".into());
        }
    }
    Ok(m)
}
fn checked_file(root: &Path, file: &fs::File, sensitive_allowed: bool) -> Result<()> {
    let m = file.metadata().map_err(|e| e.to_string())?;
    if m.len() > MAX_BYTES {
        return Err("Expected regular file <= 1 MiB".into());
    }
    checked_file_identity(root, file, sensitive_allowed)
}
fn checked_file_identity(root: &Path, file: &fs::File, sensitive_allowed: bool) -> Result<()> {
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected regular file".into());
    }
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            os::windows::{ffi::OsStringExt, io::AsRawHandle},
        };
        use windows_sys::Win32::Storage::FileSystem::*;
        let h = file.as_raw_handle();
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(h, &mut info) } == 0 {
            return Err("File identity unavailable".into());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
            return Err("Reparse points and hard links are not allowed".into());
        }
        let mut buf = vec![0u16; 32768];
        let n =
            unsafe { GetFinalPathNameByHandleW(h, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
        if n == 0 || n >= buf.len() {
            return Err("File path unavailable".into());
        }
        let actual = PathBuf::from(OsString::from_wide(&buf[..n]));
        if !actual.starts_with(root) {
            return Err("Opened file outside workspace".into());
        }
        guard_sensitive(&actual, sensitive_allowed)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err("Hard links are not allowed".into());
        }
        let _ = (root, sensitive_allowed);
    }
    Ok(())
}
fn file_version(file: &mut fs::File) -> Result<String> {
    use sha2::{Digest, Sha256};
    let meta = file.metadata().map_err(|e| e.to_string())?;
    let size = meta.len();
    if size > 64 * 1024 * 1024 {
        return Err("Observation exceeds 64 MiB".into());
    }
    #[cfg(windows)]
    let identity = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::*;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err("File identity unavailable".into());
        }
        format!(
            "{}:{}:{}:{}:{}",
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime
        )
    };
    #[cfg(not(windows))]
    let identity = format!("{:?}", meta.modified().ok());
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65536];
    let mut digest = Sha256::new();
    let mut count = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > size {
            return Err("File changed during observation".into());
        }
        digest.update(&buf[..n]);
    }
    if count != size {
        return Err("File changed during observation".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    Ok(format!("{identity}:{size}:{:x}", digest.finalize()))
}
fn guarded_options(write: bool) -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(if write { 0 } else { 1 });
    }
    options
}
impl Workspace {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_policy(root.as_ref(), false)
    }
    #[cfg(windows)]
    pub(crate) fn open_download_staging(root: &Path) -> Result<Self> {
        Self::open_with_policy(root, true)
    }
    fn open_with_policy(root: &Path, sensitive_allowed: bool) -> Result<Self> {
        if !safe_meta(root)?.is_dir() {
            return Err("Workspace is not a directory".into());
        }
        let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
        guard_sensitive(&root, sensitive_allowed)?;
        Ok(Self {
            root,
            sensitive_allowed,
        })
    }
    #[cfg(windows)]
    pub fn absolute_target(mode: Mode, path: &str) -> Result<(Self, String)> {
        if mode != Mode::Unlock {
            return Err("Unlock must be enabled locally".into());
        }
        use std::path::Prefix;
        let mut parts = Path::new(path).components();
        let drive = match parts.next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) => d,
                _ => return Err("Expected a local drive path".into()),
            },
            _ => return Err("Expected an absolute local drive path".into()),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err("Expected an absolute local drive path".into());
        }
        let mut relative = PathBuf::new();
        for part in parts {
            match part {
                Component::Normal(n) => relative.push(n),
                _ => return Err("Invalid path component".into()),
            }
        }
        let mut workspace = Self::open(format!("{}:\\", drive as char))?;
        workspace.sensitive_allowed = true;
        Ok((
            workspace,
            relative.to_str().ok_or("Invalid path")?.to_owned(),
        ))
    }
    #[cfg(windows)]
    fn workspace_suffix<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
        if let Ok(relative) = path.strip_prefix(root) {
            return Some(relative);
        }
        // TEMP can contain short names or different casing. Check each alias
        // against the trusted directory, leaving the (possibly new) leaf alone.
        let mut input = path.components();
        let mut expected = PathBuf::new();
        for part in root.components() {
            let supplied = input.next()?;
            if supplied != part {
                let (Component::Normal(name), Component::Normal(_)) = (supplied, part) else {
                    return None;
                };
                let text = name.to_str()?;
                if text.contains(':') || text.ends_with(['.', ' ']) {
                    return None;
                }
                let candidate = expected.join(name);
                if !safe_meta(&candidate).ok()?.is_dir()
                    || fs::canonicalize(candidate).ok()?
                        != fs::canonicalize(expected.join(part)).ok()?
                {
                    return None;
                }
            }
            expected.push(part);
        }
        Some(input.as_path())
    }
    pub(crate) fn target_for_mode(&self, mode: Mode, path: &str) -> Result<(Self, String)> {
        if path.len() > 4096 {
            return Err("Path too long".into());
        }
        #[cfg(windows)]
        if Path::new(path).has_root()
            || matches!(
                Path::new(path).components().next(),
                Some(Component::Prefix(_))
            )
        {
            if mode == Mode::Unlock {
                return Self::absolute_target(mode, path);
            }
            let ordinary = self.root.to_str().ok_or("Non-Unicode workspace")?;
            let ordinary = ordinary.strip_prefix(r"\\?\").unwrap_or(ordinary);
            let relative = Self::workspace_suffix(Path::new(ordinary), Path::new(path))
                .ok_or("Path outside workspace")?;
            return Ok((
                self.clone(),
                relative.to_str().ok_or("Invalid path")?.to_owned(),
            ));
        }
        let mut target = self.clone();
        if mode == Mode::Unlock {
            target.sensitive_allowed = true;
        }
        Ok((target, path.to_owned()))
    }
    #[cfg(windows)]
    pub(crate) fn move_for_mode(
        &self,
        mode: Mode,
        source: &str,
        destination: &str,
        version: Option<&str>,
    ) -> Result<()> {
        if !mode.can_write() {
            return Err("Read mode cannot move files".into());
        }
        let (from, src) = self.target_for_mode(mode, source)?;
        let (to, dst) = self.target_for_mode(mode, destination)?;
        if from.root == to.root {
            return from.move_file_observed(mode, &src, &dst, version);
        }
        if mode != Mode::Unlock {
            return Err("Path outside workspace".into());
        }
        let src_path = from.resolve(&src, false)?;
        let dst_path = to.resolve(&dst, true)?;
        let ordinary = |p: &Path| -> Result<String> {
            let s = p.to_str().ok_or("Invalid path")?;
            Ok(s.strip_prefix(r"\\?\").unwrap_or(s).to_owned())
        };
        let (a, src) = Self::absolute_target(mode, &ordinary(&src_path)?)?;
        let (b, dst) = Self::absolute_target(mode, &ordinary(&dst_path)?)?;
        if a.root != b.root {
            return Err("Cross-volume move is not supported".into());
        }
        a.move_file_observed(mode, &src, &dst, version)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    fn resolve(&self, relative: &str, new_leaf: bool) -> Result<PathBuf> {
        let mut p = self.root.clone();
        let mut parts = Path::new(relative).components().peekable();
        while let Some(c) = parts.next() {
            let Component::Normal(name) = c else {
                return Err("Only workspace-relative paths are allowed".into());
            };
            let s = name.to_str().ok_or("Invalid file name")?;
            if s.contains([':', '\\', '/']) || s.ends_with(['.', ' ']) || s.is_empty() {
                return Err("Invalid path component".into());
            }
            let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
            if matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.chars().count() == 4)
            {
                return Err("Device paths are not allowed".into());
            }
            p.push(name);
            guard_sensitive(&p, self.sensitive_allowed)?;
            if new_leaf && parts.peek().is_none() {
                break;
            }
            safe_meta(&p)?;
            let actual = fs::canonicalize(&p).map_err(|e| e.to_string())?;
            guard_sensitive(&actual, self.sensitive_allowed)?;
            if !actual.starts_with(&self.root) {
                return Err("Path outside workspace".into());
            }
        }
        Ok(p)
    }
    #[cfg(windows)]
    pub(crate) fn resolve_existing(&self, path: &str) -> Result<PathBuf> {
        self.resolve(path, false)
    }
    #[cfg(windows)]
    pub(crate) fn pinned_directory(&self, path: &str) -> Result<(PathBuf, Vec<fs::File>)> {
        let p = self.resolve(path, false)?;
        let locks = self.lock_directory_chain(&p)?;
        Ok((p, locks))
    }
    #[cfg(windows)]
    pub(crate) fn output_exists(&self, path: &str) -> Result<bool> {
        let p = self.resolve(path, true)?;
        let _locks = self.lock_directory_chain(p.parent().ok_or("Missing parent")?)?;
        match fs::symlink_metadata(p) {
            Ok(_) => {
                self.info(path)?;
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
    #[cfg(windows)]
    pub(crate) fn sync_observed(
        &self,
        mode: Mode,
        path: &str,
        bytes: &[u8],
        version: &str,
    ) -> Result<()> {
        if !mode.can_write() || bytes.len() > 64 << 20 {
            return Err("Invalid sync operation".into());
        }
        let p = self.resolve(path, false)?;
        let _locks = self.lock_directory_chain(p.parent().ok_or("Missing parent")?)?;
        let mut f = guarded_options(true).open(&p).map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &f, self.sensitive_allowed)?;
        if file_version(&mut f)? != version {
            return Err("Destination changed".into());
        }
        let mut previous = Vec::new();
        f.read_to_end(&mut previous).map_err(|e| e.to_string())?;
        let mut save = |data: &[u8]| -> std::io::Result<()> {
            f.seek(SeekFrom::Start(0))?;
            f.write_all(data)?;
            f.set_len(data.len() as u64)?;
            f.sync_all()
        };
        if let Err(e) = save(bytes) {
            return Err(format!("Sync failed: {e}. Restore: {:?}", save(&previous)));
        }
        Ok(())
    }
    pub fn list(&self, path: &str) -> Result<Vec<String>> {
        let p = self.resolve(path, false)?;
        let mut entries = Vec::new();
        for e in fs::read_dir(p).map_err(|e| e.to_string())?.take(500) {
            let e = e.map_err(|e| e.to_string())?;
            if guard_sensitive(&e.path(), self.sensitive_allowed).is_err() {
                continue;
            }
            if let Ok(m) = safe_meta(&e.path()) {
                let mut name = e.file_name().to_string_lossy().into_owned();
                if m.is_dir() {
                    name.push('/');
                }
                entries.push(name);
            }
        }
        entries.sort();
        Ok(entries)
    }
    pub(crate) fn read_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let p = self.resolve(path, false)?;
        let file = guarded_options(false).open(&p).map_err(|e| e.to_string())?;
        checked_file(&self.root, &file, self.sensitive_allowed)?;
        let mut file = file.take(MAX_BYTES + 1);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("File exceeds limit".into());
        }
        Ok(bytes)
    }
    pub fn read(&self, path: &str) -> Result<String> {
        String::from_utf8(self.read_bytes(path)?).map_err(|_| "File is not UTF-8".into())
    }
    pub fn edit(&self, mode: Mode, path: &str, expected: &str, replacement: &str) -> Result<()> {
        self.edit_observed(mode, path, expected, replacement, None)
    }
    pub(crate) fn edit_observed(
        &self,
        mode: Mode,
        path: &str,
        expected: &str,
        replacement: &str,
        version: Option<&str>,
    ) -> Result<()> {
        self.replace_checked(mode, path, expected, replacement, version, false)
    }
    pub(crate) fn replace_checked(
        &self,
        mode: Mode,
        path: &str,
        expected: &str,
        replacement: &str,
        version: Option<&str>,
        fragment: bool,
    ) -> Result<()> {
        if !mode.can_write() {
            return Err("Mode cannot modify files".into());
        }
        if path.is_empty()
            || expected.len() as u64 > MAX_BYTES
            || replacement.len() as u64 > MAX_BYTES
        {
            return Err("Invalid path or payload too large".into());
        }
        let p = self.resolve(path, false)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(p.parent().ok_or("Missing parent")?)?;
        let mut file = guarded_options(true).open(&p).map_err(|e| e.to_string())?;
        checked_file(&self.root, &file, self.sensitive_allowed)?;
        if let Some(version) = version
            && file_version(&mut file)? != version
        {
            return Err("CONFLICT: observation is stale".into());
        }
        let mut previous = Vec::new();
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut previous)
            .map_err(|e| e.to_string())?;
        let edited;
        let replacement = if fragment {
            if expected.is_empty() || previous.len() as u64 > MAX_BYTES {
                return Err("Fragment must be nonempty and file must fit the text limit".into());
            }
            let mut text = String::from_utf8(previous).map_err(|_| "Expected UTF-8 text")?;
            let start = text.find(expected).ok_or("CONFLICT: fragment not found")?;
            let next = start + expected.chars().next().unwrap().len_utf8();
            if text[next..].contains(expected) {
                return Err("CONFLICT: ambiguous fragment, include more context".into());
            }
            if (text.len() - expected.len() + replacement.len()) as u64 > MAX_BYTES {
                return Err("Result exceeds the text file limit".into());
            }
            text.replace_range(start..start + expected.len(), replacement);
            edited = text;
            edited.as_str()
        } else if previous != expected.as_bytes() {
            return Err("CONFLICT: read the file again before editing".into());
        } else {
            replacement
        };
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        file.write_all(replacement.as_bytes())
            .map_err(|e| format!("Write failed; file may be partial: {e}"))?;
        file.set_len(replacement.len() as u64)
            .map_err(|e| format!("Resize failed; file may be partial: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Flush failed; verify file: {e}"))?;
        Ok(())
    }
    pub fn create(&self, mode: Mode, path: &str, text: &str) -> Result<()> {
        self.create_bytes(mode, path, text.as_bytes())
    }
    pub(crate) fn create_bytes(&self, mode: Mode, path: &str, bytes: &[u8]) -> Result<()> {
        if !mode.can_write() {
            return Err("Read mode cannot modify files".into());
        }
        self.create_output(mode, path, bytes, MAX_BYTES as usize)
    }
    pub(crate) fn create_output(
        &self,
        mode: Mode,
        path: &str,
        bytes: &[u8],
        limit: usize,
    ) -> Result<()> {
        if !mode.can_write() {
            return Err("Write access required".into());
        }
        if path.is_empty() || bytes.len() > limit.min(64 * 1024 * 1024) {
            return Err("Invalid path or payload too large".into());
        }
        let p = self.resolve(path, true)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(p.parent().ok_or("Missing parent")?)?;
        let mut file = guarded_options(true)
            .create_new(true)
            .open(p)
            .map_err(|e| e.to_string())?;
        checked_file(&self.root, &file, self.sensitive_allowed)?;
        file.write_all(bytes).map_err(|e| e.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn absolute_workspace_aliases() {
        let dir = std::env::temp_dir().join(format!("locmcp-case-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let ws = Workspace::open(&dir).unwrap();
        let alias = dir.with_file_name(dir.file_name().unwrap().to_ascii_uppercase());
        if alias.is_dir() {
            let path = alias.join("new.txt");
            let (target, relative) = ws
                .target_for_mode(Mode::Write, path.to_str().unwrap())
                .unwrap();
            assert_eq!(relative, "new.txt");
            target.create(Mode::Write, &relative, "ok").unwrap();
            assert_eq!(ws.read("new.txt").unwrap(), "ok");
        }
        let sibling = dir.with_extension("other");
        fs::create_dir(&sibling).unwrap();
        for path in [sibling.join("file.txt"), alias.join(r"..\file.txt")] {
            assert!(
                ws.target_for_mode(Mode::Read, path.to_str().unwrap())
                    .and_then(|(target, relative)| target.resolve(&relative, true))
                    .is_err()
            );
        }
        fs::remove_dir(sibling).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn sensitive_paths_denied_and_hidden() {
        let root = std::env::temp_dir().join(format!("locmcp-sensitive-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".SSH")).unwrap();
        for p in [".ENV.local", ".npmrc", "test.PFX", ".SSH/id_ed25519"] {
            fs::write(root.join(p), "synthetic secret").unwrap();
        }
        fs::write(root.join("normal.txt"), "ok").unwrap();
        let ws = Workspace::open(&root).unwrap();
        assert_eq!(ws.list("").unwrap(), vec!["normal.txt"]);
        for p in [".ENV.local", ".npmrc", "test.PFX", ".SSH/id_ed25519"] {
            assert!(ws.read(p).is_err());
            assert!(ws.edit(Mode::Full, p, "synthetic secret", "new").is_err());
            assert!(ws.read_bytes(p).is_err());
        }
        assert!(ws.create(Mode::Write, ".env.new", "x").is_err());
        assert!(ws.list(".SSH").is_err());
        assert!(Workspace::open(root.join(".SSH")).is_err());
        #[cfg(windows)]
        {
            let (absolute, relative) =
                Workspace::absolute_target(Mode::Unlock, root.join(".ENV.local").to_str().unwrap())
                    .unwrap();
            assert_eq!(absolute.read(&relative).unwrap(), "synthetic secret");
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn policy_and_workspace() {
        let dir = std::env::temp_dir().join(format!("locmcp-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let w = Workspace::open(&dir).unwrap();
        assert!(w.create(Mode::Read, "a.txt", "x").is_err());
        assert!(w.create(Mode::Write, "../outside.txt", "x").is_err());
        assert!(w.create(Mode::Write, "C:outside.txt", "x").is_err());
        assert!(w.create(Mode::Write, "NUL.txt", "x").is_err());
        assert!(w.create(Mode::Write, "a.txt:stream", "x").is_err());
        w.create(Mode::Write, "a.txt", "hello").unwrap();
        assert!(w.create(Mode::Write, "a.txt", "overwrite").is_err());
        assert_eq!(w.read("a.txt").unwrap(), "hello");
        assert_eq!(w.list("").unwrap(), vec!["a.txt"]);
        assert!(w.edit(Mode::Read, "a.txt", "hello", "no").is_err());
        assert!(Mode::Unlock.can_write());
        assert!(w.edit(Mode::Write, "a.txt", "wrong", "no").is_err());
        assert_eq!(w.read("a.txt").unwrap(), "hello");
        w.edit(Mode::Write, "a.txt", "hello", "hi").unwrap();
        assert_eq!(w.read("a.txt").unwrap(), "hi");
        fs::hard_link(dir.join("a.txt"), dir.join("alias.txt")).unwrap();
        assert!(w.read("alias.txt").is_err());
        assert!(w.edit(Mode::Full, "alias.txt", "hi", "bad").is_err());
        fs::remove_file(dir.join("alias.txt")).unwrap();
        assert_eq!(w.read("a.txt").unwrap(), "hi");
        fs::remove_dir_all(dir).unwrap();
    }
}
