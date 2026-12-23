use crate::i18n::Language;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    ptr,
};
#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
impl Theme {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub check_on_start: bool,
    pub theme: Theme,
    pub language: Language,
    pub workspace: PathBuf,
    #[serde(default)]
    pub workspace_is_default: Option<bool>,
    pub browser: Option<PathBuf>,
    pub browser_enabled: bool,
    pub activity_hud: bool,
    pub bound_desktops: Vec<String>,
    pub local_write: bool,
    pub remote_write: bool,
    pub tunnel_id: String,
    pub protected_key: Vec<u8>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            check_on_start: true,
            theme: Theme::System,
            language: Language::English,
            workspace: default_workspace().unwrap_or_default(),
            workspace_is_default: Some(true),
            browser: None,
            browser_enabled: true,
            activity_hud: true,
            bound_desktops: Vec::new(),
            local_write: false,
            remote_write: false,
            tunnel_id: String::new(),
            protected_key: Vec::new(),
        }
    }
}
fn default_workspace() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    workspace_beside(&exe)
}
fn workspace_beside(exe: &Path) -> Result<PathBuf, String> {
    Ok(exe
        .parent()
        .ok_or("Application directory unavailable")?
        .join("workspace"))
}
fn ensure_workspace(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.to_string()),
    }
    locmcp_core::policy::Workspace::open(path).map(|_| ())
}
fn file() -> Result<PathBuf, String> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
            .join("locMCP")
            .join("settings.json"),
    )
}
pub fn instance_lock() -> Result<fs::File, String> {
    let path = file()?;
    let dir = path.parent().ok_or("Settings directory unavailable")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    lock_at(dir)
}
fn lock_at(dir: &Path) -> Result<fs::File, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err("Unsafe settings directory".into());
    }
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .custom_flags(0x00200000)
        .open(dir.join("instance.lock"))
        .map_err(|e| {
            if e.raw_os_error() == Some(32) {
                "locMCP is already running. Open it from the Windows notification area.".into()
            } else {
                format!("Cannot acquire application lock: {e}")
            }
        })?;
    if f.metadata().map_err(|e| e.to_string())?.file_attributes() & 0x400 != 0 {
        return Err("Unsafe application lock".into());
    }
    Ok(f)
}
fn read_settings(path: &Path) -> Result<Settings, String> {
    use std::os::windows::fs::MetadataExt;
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !m.is_file() || m.file_attributes() & 0x400 != 0 || m.len() > 1024 * 1024 {
        return Err("Unsafe settings file".into());
    }
    let mut value: Settings = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|_| "Settings file is invalid")?;
    value.bound_desktops =
        locmcp_core::virtual_desktops::normalize_bindings(&value.bound_desktops)?;
    if !value.protected_key.is_empty() {
        let mut secret = unprotect_key(&value.protected_key)?;
        for b in &mut secret {
            unsafe { std::ptr::write_volatile(b, 0) }
        }
    }
    Ok(value)
}
fn atomic_settings(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        drop(f);
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
impl Settings {
    pub fn safe_mode(&self, remote: bool) -> locmcp_core::policy::Mode {
        if if remote {
            self.remote_write
        } else {
            self.local_write
        } {
            locmcp_core::policy::Mode::Write
        } else {
            locmcp_core::policy::Mode::Read
        }
    }
    pub fn remember_mode(&mut self, remote: bool, mode: locmcp_core::policy::Mode) {
        use locmcp_core::policy::Mode;
        if matches!(mode, Mode::Read | Mode::Write) {
            if remote {
                self.remote_write = mode == Mode::Write;
            } else {
                self.local_write = mode == Mode::Write;
            }
        }
    }

    pub fn initialize_workspace(&mut self) -> Result<(), String> {
        self.initialize_workspace_at(&std::env::current_exe().map_err(|e| e.to_string())?)
    }
    fn initialize_workspace_at(&mut self, exe: &Path) -> Result<(), String> {
        let legacy = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("workspace");
        let automatic = self
            .workspace_is_default
            .unwrap_or_else(|| self.workspace == legacy || self.workspace.as_os_str().is_empty());
        self.workspace_is_default = Some(automatic);
        if automatic {
            let next = workspace_beside(exe)?;
            if self.workspace != next {
                self.local_write = false;
                self.remote_write = false;
            }
            self.workspace = next;
            ensure_workspace(&self.workspace)?;
        }
        Ok(())
    }
    pub fn choose_workspace(&mut self, path: PathBuf) -> Result<(), String> {
        locmcp_core::policy::Workspace::open(&path)?;
        self.workspace_is_default = Some(default_workspace().is_ok_and(|p| p == path));
        self.workspace = path;
        Ok(())
    }
    pub fn tunnel_configured(&self) -> bool {
        crate::tunnel::valid_id(&self.tunnel_id) && !self.protected_key.is_empty()
    }
    pub fn load() -> Result<Self, String> {
        Self::load_at(&file()?)
    }
    fn load_at(path: &Path) -> Result<Self, String> {
        let backup = path.with_extension("bak");
        match read_settings(path) {
            Ok(s) => Ok(s),
            Err(primary) => {
                if let Ok(s) = read_settings(&backup) {
                    atomic_settings(
                        path,
                        &serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?,
                    )?;
                    return Ok(s);
                }
                if !path.exists() && !backup.exists() {
                    Ok(Self::default())
                } else {
                    Err(primary)
                }
            }
        }
    }
    pub fn save(&self) -> Result<(), String> {
        self.save_at(&file()?)
    }
    fn save_at(&self, path: &Path) -> Result<(), String> {
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        if let Ok(old) = read_settings(path) {
            atomic_settings(
                &path.with_extension("bak"),
                &serde_json::to_vec_pretty(&old).map_err(|e| e.to_string())?,
            )?;
        }
        atomic_settings(path, &bytes)?;
        if !path.with_extension("bak").exists() {
            atomic_settings(&path.with_extension("bak"), &bytes)?;
        }
        Ok(())
    }
}
pub fn protect_key(key: &str) -> Result<Vec<u8>, String> {
    if key.is_empty() {
        return Ok(Vec::new());
    }
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData},
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: key.len() as u32,
        pbData: key.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    unsafe {
        if CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        ) == 0
        {
            return Err("Windows could not protect the API key".into());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}
pub fn unprotect_key(sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.is_empty() || sealed.len() > 65536 {
        return Err("No valid protected runtime key".into());
    }
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: sealed.len() as u32,
        pbData: sealed.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    unsafe {
        if CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        ) == 0
        {
            return Err("Windows could not unlock the runtime API key".into());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        for i in 0..output.cbData as usize {
            std::ptr::write_volatile(output.pbData.add(i), 0);
        }
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secret_not_plaintext() {
        let marker = "synthetic-test-only-key-873";
        let sealed = protect_key(marker).unwrap();
        assert!(!sealed.windows(marker.len()).any(|w| w == marker.as_bytes()));
        assert!(!sealed.is_empty());
        assert_eq!(unprotect_key(&sealed).unwrap(), marker.as_bytes());
    }
    #[test]
    fn only_safe_modes_are_remembered() {
        use locmcp_core::policy::Mode;
        let mut s = Settings::default();
        assert_eq!(s.safe_mode(false), Mode::Read);
        s.remember_mode(false, Mode::Write);
        s.remember_mode(false, Mode::Full);
        s.remember_mode(false, Mode::Unlock);
        assert_eq!(s.safe_mode(false), Mode::Write);
        assert_eq!(s.safe_mode(true), Mode::Read);
        s.remember_mode(true, Mode::Write);
        s.remember_mode(false, Mode::Read);
        let copy: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(copy.safe_mode(false), Mode::Read);
        assert_eq!(copy.safe_mode(true), Mode::Write);
    }
    #[test]
    fn obsolete_cursor_preference_is_ignored() {
        let old: Settings = serde_json::from_str(r#"{"agent_cursor":true}"#).unwrap();
        assert!(
            serde_json::to_value(old)
                .unwrap()
                .get("agent_cursor")
                .is_none()
        );
    }
    #[test]
    fn persistent_settings_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "locmcp-settings-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("settings.json");
        let mut s = Settings::load_at(&path).unwrap();
        s.theme = Theme::Light;
        s.language = Language::Russian;
        s.activity_hud = false;
        s.bound_desktops = vec![uuid::Uuid::new_v4().to_string()];
        s.browser_enabled = false;
        s.tunnel_id = "tunnel_0123456789abcdef0123456789abcdef".into();
        s.protected_key = protect_key("fixture-key-only").unwrap();
        s.save_at(&path).unwrap();
        let data = fs::read_to_string(&path).unwrap();
        assert!(!data.contains("fixture-key-only"));
        let mut loaded = Settings::load_at(&path).unwrap();
        assert!(loaded.theme == Theme::Light);
        assert_eq!(loaded.language, Language::Russian);
        assert!(!loaded.activity_hud);
        assert_eq!(loaded.bound_desktops, s.bound_desktops);
        assert!(!loaded.browser_enabled);
        assert_eq!(loaded.tunnel_id, s.tunnel_id);
        assert!(loaded.tunnel_configured());
        assert_eq!(loaded.protected_key, s.protected_key);
        loaded.theme = Theme::Dark;
        loaded.save_at(&path).unwrap();
        assert!(Settings::load_at(&path).unwrap().theme == Theme::Dark);
        fs::write(&path, b"broken").unwrap();
        assert!(Settings::load_at(&path).unwrap().theme == Theme::Light);
        assert!(read_settings(&path).is_ok());
        let lock = lock_at(&dir).unwrap();
        assert!(lock_at(&dir).is_err());
        drop(lock);
        assert!(lock_at(&dir).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn portable_workspace_migration_and_custom_preservation() {
        let root = std::env::temp_dir().join(format!("locmcp-portable-{}", uuid::Uuid::new_v4()));
        let a = root.join("Extracted A");
        let b = root.join("Extracted B");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let mut settings = Settings::default();
        settings
            .initialize_workspace_at(&a.join("locmcp.exe"))
            .unwrap();
        assert_eq!(settings.workspace, a.join("workspace"));
        assert!(settings.workspace.is_dir());
        settings
            .initialize_workspace_at(&b.join("locmcp.exe"))
            .unwrap();
        assert_eq!(settings.workspace, b.join("workspace"));
        let legacy = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("workspace");
        let mut migrated: Settings =
            serde_json::from_value(serde_json::json!({"workspace":legacy})).unwrap();
        assert_eq!(migrated.workspace_is_default, None);
        assert!(migrated.bound_desktops.is_empty());
        migrated
            .initialize_workspace_at(&a.join("locmcp.exe"))
            .unwrap();
        assert_eq!(migrated.workspace, a.join("workspace"));
        let custom = root.join("custom");
        fs::create_dir(&custom).unwrap();
        let mut old_custom: Settings =
            serde_json::from_value(serde_json::json!({"workspace":custom})).unwrap();
        old_custom
            .initialize_workspace_at(&b.join("locmcp.exe"))
            .unwrap();
        assert_eq!(old_custom.workspace, custom);
        assert_eq!(old_custom.workspace_is_default, Some(false));
        let mut settings = Settings::default();
        settings.choose_workspace(custom.clone()).unwrap();
        settings
            .initialize_workspace_at(&b.join("locmcp.exe"))
            .unwrap();
        assert_eq!(settings.workspace, custom);
        let invalid = root.join("invalid");
        fs::create_dir(&invalid).unwrap();
        fs::write(invalid.join("workspace"), "not a directory").unwrap();
        let mut settings = Settings::default();
        assert!(
            settings
                .initialize_workspace_at(&invalid.join("locmcp.exe"))
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn default_config() {
        let s = Settings::default();
        assert!(s.protected_key.is_empty());
        assert_eq!(s.language, Language::English);
        let old: Settings = serde_json::from_str(
            r#"{"theme":"Dark","tunnel_client":"C:/obsolete/tunnel-client.exe"}"#,
        )
        .unwrap();
        assert_eq!(old.language, Language::English);
        assert!(old.activity_hud);
        assert!(old.theme == Theme::Dark);
        assert!(!old.tunnel_configured());
        assert!(
            !serde_json::to_string(&old)
                .unwrap()
                .contains("tunnel_client")
        );
    }
}
