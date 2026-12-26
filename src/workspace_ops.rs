use super::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MAX_ENTRIES: usize = 10_000;
const MAX_SEARCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESULTS: usize = 100;
const MAX_DEPTH: usize = 64;

#[cfg(windows)]
fn lock_directory(root: &Path, path: &Path, sensitive_allowed: bool) -> Result<fs::File> {
    use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "Directory unavailable or busy")?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err("Expected ordinary directory".into());
    }
    let mut buf = vec![0u16; 32768];
    let n = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if n == 0 || n >= buf.len() {
        return Err("Directory identity unavailable".into());
    }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    guard_sensitive(&actual, sensitive_allowed)?;
    if !actual.starts_with(root) {
        return Err("Directory outside workspace".into());
    }
    if actual != fs::canonicalize(path).map_err(|_| "Directory unavailable")? {
        return Err("Directory changed".into());
    }
    Ok(file)
}

impl Workspace {
    #[cfg(windows)]
    pub(super) fn lock_directory_chain(&self, directory: &Path) -> Result<Vec<fs::File>> {
        let relative = directory
            .strip_prefix(&self.root)
            .map_err(|_| "Directory outside workspace")?;
        let mut current = self.root.clone();
        let mut handles = vec![lock_directory(
            &self.root,
            &current,
            self.sensitive_allowed,
        )?];
        for component in relative.components() {
            current.push(component.as_os_str());
            handles.push(lock_directory(
                &self.root,
                &current,
                self.sensitive_allowed,
            )?);
        }
        Ok(handles)
    }

    pub(crate) fn observe_file(
        &self,
        path: &str,
        read_text: bool,
    ) -> Result<(PathBuf, String, Option<String>)> {
        let target = self.resolve(path, false)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(target.parent().ok_or("Missing parent")?)?;
        let mut file = guarded_options(false)
            .open(&target)
            .map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &file, self.sensitive_allowed)?;
        let identity = fs::canonicalize(&target).map_err(|e| e.to_string())?;
        let version = file_version(&mut file)?;
        let text = if read_text {
            checked_file(&self.root, &file, self.sensitive_allowed)?;
            let mut data = Vec::new();
            file.take(MAX_BYTES + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if data.len() as u64 > MAX_BYTES {
                return Err("File exceeds limit".into());
            }
            Some(String::from_utf8(data).map_err(|_| "File is not UTF-8")?)
        } else {
            None
        };
        Ok((identity, version, text))
    }
    pub(crate) fn observed_path(&self, path: &str) -> Result<PathBuf> {
        fs::canonicalize(self.resolve(path, false)?).map_err(|e| e.to_string())
    }
    pub(crate) fn artifact_bytes(&self, path: &str, limit: usize) -> Result<Vec<u8>> {
        if path.is_empty() || path.len() > 4096 {
            return Err("Invalid artifact path".into());
        }
        let target = self.resolve(path, false)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(target.parent().ok_or("Missing parent")?)?;
        let file = guarded_options(false)
            .open(&target)
            .map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &file, self.sensitive_allowed)?;
        if file.metadata().map_err(|e| e.to_string())?.len() > limit as u64 {
            return Err("Artifact size exceeds remaining budget".into());
        }
        let mut data = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > limit {
            return Err("Artifact size exceeds remaining budget".into());
        }
        Ok(data)
    }
    pub(crate) fn copy_artifact(
        &self,
        path: &str,
        dest: &Workspace,
        name: &str,
        limit: usize,
    ) -> Result<(usize, String)> {
        use sha2::{Digest, Sha256};
        let source = self.resolve(path, false)?;
        let target = dest.resolve(name, true)?;
        #[cfg(windows)]
        let _src = self.lock_directory_chain(source.parent().ok_or("Missing source parent")?)?;
        #[cfg(windows)]
        let _dst =
            dest.lock_directory_chain(target.parent().ok_or("Missing destination parent")?)?;
        let mut input = guarded_options(false)
            .open(&source)
            .map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &input, self.sensitive_allowed)?;
        if input.metadata().map_err(|e| e.to_string())?.len() > limit as u64 {
            return Err("Artifact size exceeds budget".into());
        }
        let mut output = guarded_options(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            checked_file_identity(&dest.root, &output, true)?;
            let mut buf = [0u8; 65536];
            let mut digest = Sha256::new();
            let mut count = 0usize;
            loop {
                let n = input.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                count += n;
                if count > limit {
                    return Err("Artifact size exceeds budget".into());
                }
                digest.update(&buf[..n]);
                output.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            }
            output.sync_all().map_err(|e| e.to_string())?;
            Ok((count, format!("{:x}", digest.finalize())))
        })();
        drop(output);
        if result.is_err() {
            let _ = fs::remove_file(&target);
        }
        result
    }
    pub(crate) fn store_generated_artifact(
        &self,
        name: &str,
        data: &[u8],
        limit: usize,
    ) -> Result<(usize, String)> {
        use sha2::{Digest, Sha256};
        if data.len() > limit {
            return Err("Artifact size exceeds budget".into());
        }
        let target = self.resolve(name, true)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(target.parent().ok_or("Missing parent")?)?;
        let mut output = guarded_options(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            checked_file_identity(&self.root, &output, true)?;
            output.write_all(data).map_err(|e| e.to_string())?;
            output.sync_all().map_err(|e| e.to_string())?;
            Ok((data.len(), format!("{:x}", Sha256::digest(data))))
        })();
        drop(output);
        if result.is_err() {
            let _ = fs::remove_file(&target);
        }
        result
    }
    pub(crate) fn verified_artifact_file(
        &self,
        name: &str,
        size: usize,
        sha: &str,
    ) -> Result<fs::File> {
        use sha2::{Digest, Sha256};
        let path = self.resolve(name, false)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(path.parent().ok_or("Missing parent")?)?;
        let mut file = guarded_options(false)
            .open(&path)
            .map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &file, true)?;
        if file.metadata().map_err(|e| e.to_string())?.len() != size as u64 {
            return Err("Artifact size or offset mismatch".into());
        }
        let mut buf = [0u8; 65536];
        let mut digest = Sha256::new();
        let mut count = 0usize;
        loop {
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            count += n;
            if count > size {
                return Err("Artifact size mismatch".into());
            }
            digest.update(&buf[..n]);
        }
        if count != size || format!("{:x}", digest.finalize()) != sha {
            return Err("Artifact integrity check failed".into());
        }

        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        Ok(file)
    }
    pub(crate) fn verified_artifact_chunk(
        &self,
        name: &str,
        size: usize,
        sha: &str,
        offset: usize,
        length: usize,
    ) -> Result<Vec<u8>> {
        if offset > size {
            return Err("Offset beyond artifact".into());
        }
        let mut file = self.verified_artifact_file(name, size, sha)?;
        file.seek(SeekFrom::Start(offset as u64))
            .map_err(|e| e.to_string())?;
        let mut out = vec![0u8; length.min(size - offset)];
        file.read_exact(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
    pub(crate) fn remove_artifact_blob(&self, name: &str) -> Result<()> {
        let path = self.resolve(name, false)?;
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(path.parent().ok_or("Missing parent")?)?;
        let f = guarded_options(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        checked_file_identity(&self.root, &f, true)?;
        drop(f);
        fs::remove_file(path).map_err(|e| e.to_string())
    }
    pub(crate) fn internal_store(root: &Path) -> Result<Self> {
        Self::open_with_policy(root, true)
    }
    pub(crate) fn state_transaction<T>(
        &self,
        name: &str,
        limit: usize,
        action: impl FnOnce(Option<Vec<u8>>) -> Result<(T, Option<Vec<u8>>)>,
    ) -> Result<T> {
        if name.len() > 80
            || !name
                .strip_suffix(".json")
                .is_some_and(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            || !name.ends_with(".json")
        {
            return Err("Invalid state identifier".into());
        }
        #[cfg(windows)]
        let _parents = self.lock_directory_chain(&self.root)?;
        let lock_path = self.root.join("state.lock");
        let mut opts = guarded_options(true);
        opts.create(true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        let lock = loop {
            match opts.open(&lock_path) {
                Ok(file) => break file,
                #[cfg(windows)]
                Err(e)
                    if matches!(e.raw_os_error(), Some(32 | 33))
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => return Err("Task store busy or unavailable; retry".into()),
            }
        };
        checked_file_identity(&self.root, &lock, true)?;
        #[cfg(not(windows))]
        lock.try_lock().map_err(|_| "Task store busy; retry")?;
        let target = self.root.join(name);
        let old = match fs::symlink_metadata(&target) {
            Ok(_) => Some(self.artifact_bytes(name, limit)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        let (value, new) = action(old)?;
        if let Some(data) = new {
            if data.len() > limit {
                return Err("Task room storage limit reached".into());
            }
            let temporary = self
                .root
                .join(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
            let mut f = guarded_options(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            let result = (|| {
                checked_file_identity(&self.root, &f, true)?;
                f.write_all(&data)
                    .and_then(|_| f.sync_all())
                    .map_err(|e| e.to_string())?;
                drop(f);
                fs::rename(&temporary, &target).map_err(|e| e.to_string())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&temporary);
            }
            result?;
        }
        Ok(value)
    }
    pub(crate) fn checked_metadata(&self, path: &str) -> Result<fs::Metadata> {
        if path.len() > 4096 || Path::new(path).components().count() > MAX_DEPTH {
            return Err("Invalid metadata path".into());
        }
        let target = self.resolve(path, false)?;
        let initial = safe_meta(&target)?;
        let meta = if initial.is_dir() {
            #[cfg(windows)]
            {
                let handles = self.lock_directory_chain(&target)?;
                handles
                    .last()
                    .ok_or("Directory unavailable")?
                    .metadata()
                    .map_err(|e| e.to_string())?
            }
            #[cfg(not(windows))]
            {
                initial
            }
        } else if initial.is_file() {
            #[cfg(windows)]
            let _parents = self.lock_directory_chain(target.parent().ok_or("Missing parent")?)?;
            #[cfg(windows)]
            let file = {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::*;
                fs::OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&target)
                    .map_err(|e| e.to_string())?
            };
            #[cfg(not(windows))]
            let file = guarded_options(false)
                .open(&target)
                .map_err(|e| e.to_string())?;
            checked_file_identity(&self.root, &file, self.sensitive_allowed)?;
            file.metadata().map_err(|e| e.to_string())?
        } else {
            return Err("Expected regular file or directory".into());
        };
        Ok(meta)
    }

    pub fn info(&self, path: &str) -> Result<Value> {
        let meta = self.checked_metadata(path)?;
        let timestamp = |time: std::io::Result<std::time::SystemTime>| {
            time.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        };
        Ok(json!({
            "path":path,
            "kind":if meta.is_dir() {"directory"} else {"file"},
            "size_bytes":if meta.is_file() {Some(meta.len())} else {None},
            "readonly":meta.permissions().readonly(),
            "created_unix_seconds":timestamp(meta.created()),
            "modified_unix_seconds":timestamp(meta.modified()),
            "accessed_unix_seconds":timestamp(meta.accessed())
        }))
    }

    pub fn write_text(
        &self,
        mode: Mode,
        path: &str,
        operation: &str,
        text: &str,
        expected: Option<&str>,
    ) -> Result<()> {
        self.write_text_observed(mode, path, operation, text, expected, None)
    }
    pub(crate) fn write_text_observed(
        &self,
        mode: Mode,
        path: &str,
        operation: &str,
        text: &str,
        expected: Option<&str>,
        version: Option<&str>,
    ) -> Result<()> {
        if !mode.can_write() {
            return Err("Read mode cannot modify files".into());
        }
        if path.is_empty()
            || path.len() > 4096
            || Path::new(path).components().count() > MAX_DEPTH
            || text.len() as u64 > MAX_BYTES
        {
            return Err("Invalid path or payload too large".into());
        }
        match operation {
            "create" if expected.is_none() => self.create(mode, path, text),
            "create" => Err("Create does not accept expected content".into()),
            "replace" | "append" => {
                let old =
                    expected.ok_or("Read existing file first and provide expected content")?;
                if old.len() as u64 > MAX_BYTES {
                    return Err("Expected content exceeds 1 MiB".into());
                }
                let target = self.resolve(path, false)?;
                #[cfg(windows)]
                let _parents =
                    self.lock_directory_chain(target.parent().ok_or("Missing parent")?)?;
                if operation == "replace" {
                    self.edit_observed(mode, path, old, text, version)
                } else {
                    if old.len().saturating_add(text.len()) as u64 > MAX_BYTES {
                        return Err("Appended file would exceed 1 MiB".into());
                    }
                    let mut replacement = String::with_capacity(old.len() + text.len());
                    replacement.push_str(old);
                    replacement.push_str(text);
                    self.edit_observed(mode, path, old, &replacement, version)
                }
            }
            _ => Err("Expected create, replace or append".into()),
        }
    }

    pub fn mkdir(&self, mode: Mode, path: &str) -> Result<()> {
        if !mode.can_write() {
            return Err("Read mode cannot create directories".into());
        }
        if path.is_empty() || path.len() > 4096 || Path::new(path).components().count() > MAX_DEPTH
        {
            return Err("Invalid directory path".into());
        }
        let target = self.resolve(path, true)?;
        let parent = target.parent().ok_or("Missing parent")?;
        #[cfg(windows)]
        let _handles = self.lock_directory_chain(parent)?;
        #[cfg(not(windows))]
        if !safe_meta(parent)?.is_dir() {
            return Err("Expected parent directory".into());
        }
        fs::create_dir(&target).map_err(|e| e.to_string())?;
        self.resolve(path, false)?;
        Ok(())
    }

    #[cfg(windows)]
    pub fn move_file(&self, mode: Mode, source: &str, destination: &str) -> Result<()> {
        self.move_file_observed(mode, source, destination, None)
    }
    #[cfg(windows)]
    pub(crate) fn move_file_observed(
        &self,
        mode: Mode,
        source: &str,
        destination: &str,
        version: Option<&str>,
    ) -> Result<()> {
        use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        if !mode.can_write() {
            return Err("Read mode cannot move files".into());
        }
        if source.is_empty()
            || destination.is_empty()
            || source.len() > 4096
            || destination.len() > 4096
            || Path::new(source).components().count() > MAX_DEPTH
            || Path::new(destination).components().count() > MAX_DEPTH
        {
            return Err("Invalid move path".into());
        }
        let from = self.resolve(source, false)?;
        let to = self.resolve(destination, true)?;
        let _source_parents =
            self.lock_directory_chain(from.parent().ok_or("Missing source parent")?)?;
        let _destination_parents =
            self.lock_directory_chain(to.parent().ok_or("Missing destination parent")?)?;
        match fs::symlink_metadata(&to) {
            Ok(_) => return Err("Destination already exists".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Destination unavailable: {e}")),
        }
        let mut file = fs::OpenOptions::new()
            .access_mode(
                DELETE
                    | FILE_READ_ATTRIBUTES
                    | if version.is_some() {
                        windows_sys::Win32::Foundation::GENERIC_READ
                    } else {
                        0
                    },
            )
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&from)
            .map_err(|_| "Source unavailable or busy")?;
        checked_file_identity(&self.root, &file, self.sensitive_allowed)?;
        if let Some(version) = version
            && file_version(&mut file)? != version
        {
            return Err("CONFLICT: observation is stale".into());
        }
        let name: Vec<u16> = to.as_os_str().encode_wide().collect();
        let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let size = (offset + name.len() * 2).max(std::mem::size_of::<FILE_RENAME_INFO>());
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        unsafe {
            (*info).Anonymous.ReplaceIfExists = false;
            (*info).RootDirectory = std::ptr::null_mut();
            (*info).FileNameLength = (name.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
                name.len(),
            );
            if SetFileInformationByHandle(
                file.as_raw_handle(),
                FileRenameInfo,
                info.cast(),
                size as u32,
            ) == 0
            {
                return Err(format!("Move failed: {}", std::io::Error::last_os_error()));
            }
        }
        checked_file_identity(&self.root, &file, self.sensitive_allowed)?;
        Ok(())
    }

    pub fn search(
        &self,
        path: &str,
        query: &str,
        kind: &str,
        limit: usize,
        case_sensitive: bool,
        active: impl Fn() -> bool,
    ) -> Result<Value> {
        self.search_pattern(path, query, kind, limit, case_sensitive, false, active)
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the public Workspace::search_pattern signature compatible with 0.1.5 callers"
    )]
    pub fn search_pattern(
        &self,
        path: &str,
        query: &str,
        kind: &str,
        limit: usize,
        case_sensitive: bool,
        regex: bool,
        active: impl Fn() -> bool,
    ) -> Result<Value> {
        self.search_with_options(
            path,
            query,
            kind,
            limit,
            case_sensitive,
            regex,
            &Value::Null,
            active,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Preserve existing search flags for direct callers"
    )]
    pub(crate) fn search_with_options(
        &self,
        path: &str,
        query: &str,
        kind: &str,
        limit: usize,
        case_sensitive: bool,
        regex: bool,
        options: &Value,
        active: impl Fn() -> bool,
    ) -> Result<Value> {
        let output = options
            .get("output")
            .map_or(Some("matches"), Value::as_str)
            .filter(|s| matches!(*s, "matches" | "files" | "count"))
            .ok_or("Invalid search output")?;
        let context = options
            .get("context_lines")
            .map_or(Some(0), Value::as_u64)
            .filter(|n| *n <= 10)
            .ok_or("Invalid context_lines")? as usize;
        if context > 0 && (kind != "content" || output != "matches") {
            return Err("Context requires content search with matches output".into());
        }
        let mut extensions = Vec::new();
        if let Some(list) = options.get("extensions") {
            for ext in list
                .as_array()
                .filter(|a| (1..=32).contains(&a.len()))
                .ok_or("Invalid extensions")?
            {
                let ext = ext
                    .as_str()
                    .ok_or("Expected extension")?
                    .trim_start_matches('.');
                if ext.is_empty() || ext.len() > 64 || ext.contains(['/', '\\', '*']) {
                    return Err("Invalid extension".into());
                }
                extensions.push(format!(".{}", ext.to_lowercase()));
            }
        }
        let mut count = 0usize;
        let mut matching_lines = 0usize;
        let mut matched_files = 0usize;
        if query.is_empty()
            || query.len() > 512
            || query.contains('\0')
            || path.len() > 4096
            || Path::new(path).components().count() > MAX_DEPTH
            || !matches!(kind, "name" | "content")
            || !(1..=MAX_RESULTS).contains(&limit)
        {
            return Err("Invalid search arguments".into());
        }
        let start = self.resolve(path, false)?;
        if !safe_meta(&start)?.is_dir() {
            return Err("Search path must be a directory".into());
        }
        use grep_matcher::Matcher;
        let matcher = grep_regex::RegexMatcherBuilder::new()
            .case_insensitive(!case_sensitive)
            .fixed_strings(!regex)
            .build(query)
            .map_err(|e| format!("Invalid search pattern: {e}"))?;
        let contains = |s: &str| matcher.is_match(s.as_bytes()).unwrap_or(false);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stack = vec![(start, 0usize)];
        let mut matches = Vec::new();
        let mut scanned = 0usize;
        let mut bytes = 0usize;
        let mut skipped = 0usize;
        let mut truncated = false;
        'walk: while let Some((dir, depth)) = stack.pop() {
            if !active() {
                return Err("Search access revoked".into());
            }
            if Instant::now() >= deadline {
                truncated = true;
                break;
            }
            #[cfg(windows)]
            let _handles = match self.lock_directory_chain(&dir) {
                Ok(h) => h,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let entries = match fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            for entry in entries {
                if !active() {
                    return Err("Search access revoked".into());
                }
                if scanned >= MAX_ENTRIES || Instant::now() >= deadline || matches.len() >= limit {
                    truncated = true;
                    break 'walk;
                }
                scanned += 1;
                let Ok(entry) = entry else {
                    skipped += 1;
                    continue;
                };
                let full = entry.path();
                let Some(relative) = full.strip_prefix(&self.root).ok().and_then(Path::to_str)
                else {
                    skipped += 1;
                    continue;
                };
                if relative.len() > 4096 || self.resolve(relative, false).is_err() {
                    skipped += 1;
                    continue;
                }
                let Ok(meta) = safe_meta(&full) else {
                    skipped += 1;
                    continue;
                };
                if meta.is_dir() {
                    if depth < MAX_DEPTH && Path::new(relative).components().count() < MAX_DEPTH {
                        stack.push((full.clone(), depth + 1));
                    } else {
                        truncated = true;
                    }
                    if kind == "name"
                        && output != "files"
                        && extensions.is_empty()
                        && contains(&entry.file_name().to_string_lossy())
                    {
                        if output == "count" {
                            count += 1;
                        } else {
                            matches.push(json!({"path":relative,"kind":"directory"}));
                        }
                    }
                    continue;
                }
                if !meta.is_file() {
                    skipped += 1;
                    continue;
                }
                if !extensions.is_empty() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if !extensions.iter().any(|ext| name.ends_with(ext)) {
                        continue;
                    }
                }
                if kind == "name" && !contains(&entry.file_name().to_string_lossy()) {
                    continue;
                }
                let Ok(file) = guarded_options(false).open(&full) else {
                    skipped += 1;
                    continue;
                };
                if checked_file_identity(&self.root, &file, self.sensitive_allowed).is_err() {
                    skipped += 1;
                    continue;
                }
                if kind == "name" {
                    if output == "count" {
                        count += 1;
                        matched_files += 1;
                    } else {
                        matches.push(json!({"path":relative,"kind":"file"}));
                    }
                    continue;
                }
                let Ok(m) = file.metadata() else {
                    skipped += 1;
                    continue;
                };
                if m.len() > MAX_BYTES {
                    skipped += 1;
                    continue;
                }
                if bytes >= MAX_SEARCH_BYTES {
                    truncated = true;
                    break 'walk;
                }
                let allowance = (MAX_SEARCH_BYTES - bytes).min(MAX_BYTES as usize + 1);
                if m.len() as usize >= allowance {
                    truncated = true;
                    break 'walk;
                }
                let mut data = Vec::new();
                let read = file.take(allowance as u64).read_to_end(&mut data);
                bytes += data.len();
                if read.is_err() {
                    skipped += 1;
                    continue;
                }
                if data.len() >= allowance || data.len() as u64 > MAX_BYTES {
                    skipped += 1;
                    truncated = true;
                    continue;
                }
                if data.contains(&0) {
                    skipped += 1;
                    continue;
                }
                let Ok(content) = std::str::from_utf8(&data) else {
                    skipped += 1;
                    continue;
                };
                let mut hits = Vec::new();
                let mut counted = false;
                for (i, line) in content.lines().enumerate() {
                    if !active() {
                        return Err("Search access revoked".into());
                    }
                    if Instant::now() >= deadline
                        || matches.len() >= limit
                        || (context > 0 && matching_lines >= limit)
                    {
                        truncated = true;
                        break;
                    }
                    if output == "count" {
                        let before = count;
                        matcher
                            .find_iter(line.as_bytes(), |_| {
                                count += 1;
                                true
                            })
                            .map_err(|_| "Search matcher failed")?;
                        if count > before {
                            matching_lines += 1;
                            if !counted {
                                matched_files += 1;
                                counted = true;
                            }
                        }
                        continue;
                    }
                    if contains(line) {
                        if output == "files" {
                            matches.push(json!({"path":relative,"kind":"file"}));
                            break;
                        }
                        if context > 0 {
                            hits.push(i);
                            matching_lines += 1;
                            continue;
                        }
                        matches.push(json!({"path":relative,"kind":"file","line":i+1,"preview":line.chars().take(240).collect::<String>()}));
                    }
                }
                if !hits.is_empty() {
                    let mut groups: Vec<(usize, usize, Vec<usize>)> = Vec::new();
                    for hit in hits {
                        let first = hit.saturating_sub(context);
                        if let Some((_, last, ids)) = groups.last_mut()
                            && first <= *last
                        {
                            *last = hit + context;
                            ids.push(hit + 1);
                        } else {
                            groups.push((first, hit + context, vec![hit + 1]));
                        }
                    }
                    let mut lines = content.lines();
                    let mut pos = 0;
                    for (first, last, ids) in groups {
                        let mut clipped = false;
                        let previews: Vec<String> = lines
                            .by_ref()
                            .skip(first - pos)
                            .take(last - first + 1)
                            .map(|l| {
                                let preview = l.chars().take(240).collect::<String>();
                                clipped |= preview.len() != l.len();
                                preview
                            })
                            .collect();
                        pos = first + previews.len();
                        matches.push(json!({"path":relative,"kind":"file","start_line":first+1,"end_line":pos,
                            "match_lines":ids,"preview":previews.join("\n"),"clipped":clipped}));
                    }
                }
                if Instant::now() >= deadline || (context > 0 && matching_lines >= limit) {
                    truncated = true;
                    break 'walk;
                }
            }
        }
        let mut result = json!({"scanned_entries":scanned,"scanned_bytes":bytes,"skipped_entries":skipped,"truncated":truncated});
        if output == "count" {
            result["count"] = json!(count);
            result["matched_files"] = json!(matched_files);
            if kind == "content" {
                result["matching_lines"] = json!(matching_lines);
            }
        } else {
            result["matches"] = Value::Array(matches);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_create_containment_and_no_overwrite() {
        let fixture = std::env::temp_dir().join(format!("locmcp-create-{}", uuid::Uuid::new_v4()));
        let root = fixture.join("workspace");
        fs::create_dir_all(root.join("nested").join("deep")).unwrap();
        let w = Workspace::open(&root).unwrap();

        for (n, legacy) in [true, false].into_iter().enumerate() {
            let create = |mode, path: &str, text: &str| {
                if legacy {
                    w.create(mode, path, text)
                } else {
                    w.write_text(mode, path, "create", text, None)
                }
            };
            let path = format!("nested/deep/{n}.txt");
            let denied = format!("../outside-{n}.txt");
            assert!(create(Mode::Read, &path, "not permitted").is_err());
            assert!(!root.join(&path).exists());
            assert!(create(Mode::Write, &denied, "not permitted").is_err());
            assert!(!fixture.join(format!("outside-{n}.txt")).exists());
            create(Mode::Write, &path, "original").unwrap();
            assert!(create(Mode::Write, &path, "replacement").is_err());
            assert_eq!(w.read(&path).unwrap(), "original");
        }

        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn metadata_and_guarded_writes() {
        let root = std::env::temp_dir().join(format!("locmcp-info-write-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let w = Workspace::open(&root).unwrap();
        assert_eq!(w.info("").unwrap()["kind"], "directory");
        assert!(w.info("").unwrap()["size_bytes"].is_null());
        assert!(
            w.write_text(Mode::Read, "a.txt", "create", "a", None)
                .is_err()
        );
        w.write_text(Mode::Write, "a.txt", "create", "hello", None)
            .unwrap();
        let meta = w.info("a.txt").unwrap();
        assert_eq!(meta["path"], "a.txt");
        assert_eq!(meta["kind"], "file");
        assert_eq!(meta["size_bytes"], 5);
        assert!(meta["modified_unix_seconds"].is_number());
        assert!(
            w.write_text(Mode::Full, "a.txt", "create", "bad", None)
                .is_err()
        );
        assert!(
            w.write_text(Mode::Full, "a.txt", "replace", "bad", None)
                .is_err()
        );
        assert!(
            w.write_text(Mode::Full, "a.txt", "append", "bad", Some("stale"))
                .is_err()
        );
        assert!(
            w.write_text(Mode::Full, "a.txt", "append", "bad", None)
                .is_err()
        );
        assert!(
            w.write_text(Mode::Full, "a.txt", "create", "bad", Some("hello"))
                .is_err()
        );
        assert!(
            w.write_text(Mode::Full, "missing.txt", "append", "bad", Some(""))
                .is_err()
        );
        assert!(
            w.write_text(
                Mode::Full,
                "a.txt",
                "append",
                &"x".repeat(MAX_BYTES as usize),
                Some("hello")
            )
            .is_err()
        );
        assert_eq!(w.read("a.txt").unwrap(), "hello");
        w.write_text(Mode::Full, "a.txt", "append", " мир", Some("hello"))
            .unwrap();
        assert_eq!(w.read("a.txt").unwrap(), "hello мир");
        w.write_text(Mode::Unlock, "a.txt", "replace", "new", Some("hello мир"))
            .unwrap();
        assert_eq!(w.read("a.txt").unwrap(), "new");
        fs::write(root.join("big.bin"), vec![0; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(w.info("big.bin").unwrap()["size_bytes"], MAX_BYTES + 1);
        assert!(w.read("big.bin").is_err());
        fs::write(root.join(".env"), "secret").unwrap();
        for p in ["../escape", ".env", "a.txt:stream", "C:outside", "NUL"] {
            assert!(w.info(p).is_err(), "{p}");
            assert!(
                w.write_text(Mode::Unlock, p, "replace", "bad", Some("secret"))
                    .is_err(),
                "{p}"
            );
        }
        fs::hard_link(root.join("a.txt"), root.join("alias.txt")).unwrap();
        assert!(w.info("alias.txt").is_err());
        assert!(
            w.write_text(Mode::Full, "alias.txt", "append", "bad", Some("new"))
                .is_err()
        );
        fs::remove_file(root.join("alias.txt")).unwrap();
        assert_eq!(w.read("a.txt").unwrap(), "new");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scoped_search_and_directory_creation() {
        let root = std::env::temp_dir().join(format!("locmcp-ops-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let w = Workspace::open(&root).unwrap();
        assert!(w.mkdir(Mode::Read, "denied").is_err());
        for p in [
            "",
            ".",
            "../escape",
            "C:bad",
            ".env",
            ".SSH",
            "a:stream",
            "NUL",
        ] {
            assert!(w.mkdir(Mode::Full, p).is_err(), "{p}");
        }
        w.mkdir(Mode::Write, "src").unwrap();
        w.mkdir(Mode::Full, "src/nested").unwrap();
        assert!(w.mkdir(Mode::Full, "src").is_err());
        fs::write(root.join("src/main.rs"), "one\nNeedle here\nneedle again").unwrap();
        fs::write(root.join("src/nested/other.txt"), "needle").unwrap();
        fs::write(root.join(".env"), "needle").unwrap();
        fs::create_dir(root.join(".ssh")).unwrap();
        fs::write(root.join(".ssh/private.txt"), "needle").unwrap();
        fs::write(root.join("bin.dat"), b"needle\0").unwrap();
        fs::hard_link(root.join("src/main.rs"), root.join("alias.rs")).unwrap();
        let res = w
            .search("", "needle", "content", 100, false, || true)
            .unwrap();
        assert_eq!(res["matches"].as_array().unwrap().len(), 1, "{res}");
        fs::remove_file(root.join("alias.rs")).unwrap();
        let res = w
            .search("src", "needle", "content", 100, false, || true)
            .unwrap();
        assert_eq!(res["matches"].as_array().unwrap().len(), 3, "{res}");
        let regex = w
            .search_pattern(
                "src",
                r"^needle (here|again)$",
                "content",
                100,
                false,
                true,
                || true,
            )
            .unwrap();
        assert_eq!(regex["matches"].as_array().unwrap().len(), 2);
        assert!(
            w.search_pattern("", "[", "content", 100, false, true, || true)
                .is_err()
        );
        let res = w
            .search("src", "Needle", "content", 100, true, || true)
            .unwrap();
        assert_eq!(res["matches"][0]["line"], 2);
        assert_eq!(res["matches"].as_array().unwrap().len(), 1);
        let res = w
            .search("", "MAIN.RS", "name", 100, false, || true)
            .unwrap();
        assert_eq!(res["matches"].as_array().unwrap().len(), 1);
        let res = w
            .search("", "needle", "content", 1, false, || true)
            .unwrap();
        assert_eq!(res["matches"].as_array().unwrap().len(), 1);
        assert_eq!(res["truncated"], true);
        assert!(
            w.search("../", "needle", "content", 100, false, || true)
                .is_err()
        );
        assert!(
            w.search(".ssh", "needle", "content", 100, false, || true)
                .is_err()
        );
        assert!(
            w.search("", "needle", "content", 100, false, || false)
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn junctions_cannot_escape_workspace() {
        let base = std::env::temp_dir().join(format!("locmcp-junction-{}", uuid::Uuid::new_v4()));
        let root = base.join("workspace");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("outside.txt"), "needle outside").unwrap();
        fs::write(root.join("inside.txt"), "needle inside").unwrap();
        let link = root.join("redirect");
        let status = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "fixture junction creation failed: {:?}",
            status
        );
        let w = Workspace::open(&root).unwrap();
        assert!(w.mkdir(Mode::Full, "redirect/newdir").is_err());
        assert!(w.info("redirect").is_err());
        assert!(w.info("redirect/outside.txt").is_err());
        assert!(
            w.write_text(Mode::Full, "redirect/new.txt", "create", "bad", None)
                .is_err()
        );
        assert!(
            w.write_text(
                Mode::Full,
                "redirect/outside.txt",
                "replace",
                "bad",
                Some("needle outside")
            )
            .is_err()
        );
        assert!(
            w.move_file(Mode::Full, "inside.txt", "redirect/stolen.txt")
                .is_err()
        );
        assert!(
            w.move_file(Mode::Full, "redirect/outside.txt", "stolen.txt")
                .is_err()
        );
        assert!(
            w.search("redirect", "needle", "content", 100, false, || true)
                .is_err()
        );
        let found = w
            .search("", "needle", "content", 100, false, || true)
            .unwrap();
        assert_eq!(found["matches"].as_array().unwrap().len(), 1);
        assert_eq!(found["matches"][0]["path"], "inside.txt");
        assert!(!outside.join("newdir").exists());
        assert!(!outside.join("stolen.txt").exists());
        assert!(outside.join("outside.txt").exists());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(base).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn windows_handle_move_no_overwrite() {
        let root = std::env::temp_dir().join(format!("locmcp-move-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let w = Workspace::open(&root).unwrap();
        w.mkdir(Mode::Full, "dest").unwrap();
        fs::write(root.join("a.bin"), vec![42; MAX_BYTES as usize + 1]).unwrap();
        fs::write(root.join("dest/existing.bin"), b"keep").unwrap();
        fs::write(root.join(".env"), b"secret").unwrap();
        assert!(w.move_file(Mode::Read, "a.bin", "b.bin").is_err());
        for (from, to) in [
            ("a.bin", "../outside"),
            ("a.bin", "dest/existing.bin"),
            ("a.bin", ".env.new"),
            (".env", "normal.txt"),
            ("dest", "newdir"),
            ("a.bin", "C:bad"),
            ("a.bin", "a.bin:stream"),
            ("a.bin", "a.bin"),
        ] {
            assert!(w.move_file(Mode::Full, from, to).is_err(), "{from} -> {to}");
        }
        fs::hard_link(root.join("a.bin"), root.join("alias.bin")).unwrap();
        assert!(w.move_file(Mode::Full, "a.bin", "new.bin").is_err());
        fs::remove_file(root.join("alias.bin")).unwrap();
        w.move_file(Mode::Full, "a.bin", "dest/moved.bin").unwrap();
        assert!(!root.join("a.bin").exists());
        assert_eq!(
            fs::metadata(root.join("dest/moved.bin")).unwrap().len(),
            MAX_BYTES + 1
        );
        assert_eq!(fs::read(root.join("dest/existing.bin")).unwrap(), b"keep");
        w.move_file(Mode::Write, "dest/moved.bin", "dest/renamed.bin")
            .unwrap();
        assert!(root.join("dest/renamed.bin").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
