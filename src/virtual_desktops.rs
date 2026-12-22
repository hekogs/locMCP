#![cfg(windows)]
use std::collections::HashSet;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";
const MAX_DESKTOPS: usize = 64;
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "ProcessIdToSessionId"]
    fn process_id_to_session_id(process_id: u32, session_id: *mut u32) -> i32;
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct VirtualDesktop {
    pub id: String,
    pub number: usize,
    pub name: Option<String>,
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn registry_value(key: &str, name: &str, flags: u32, max: usize) -> Result<Vec<u8>, String> {
    registry_at(HKEY_CURRENT_USER, key, name, flags, max)
}
fn registry_at(
    root: HKEY,
    key: &str,
    name: &str,
    flags: u32,
    max: usize,
) -> Result<Vec<u8>, String> {
    registry_lookup(root, key, name, flags, max)?
        .ok_or_else(|| "Virtual desktop registry value missing".into())
}
fn registry_lookup(
    root: HKEY,
    key: &str,
    name: &str,
    flags: u32,
    max: usize,
) -> Result<Option<Vec<u8>>, String> {
    let key = wide(key);
    let name = wide(name);
    let mut data = vec![0u8; max];
    let mut len = max as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            flags,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if matches!(result, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
        return Ok(None);
    }
    if result != ERROR_SUCCESS || len as usize > max {
        return Err(format!("Virtual desktop registry unavailable ({result})"));
    }
    data.truncate(len as usize);
    Ok(Some(data))
}
fn parse_ids(data: &[u8]) -> Result<Vec<VirtualDesktop>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) || data.len() / 16 > MAX_DESKTOPS {
        return Err("Unsupported virtual desktop inventory".into());
    }
    let mut seen = HashSet::new();
    data.as_chunks::<16>()
        .0
        .iter()
        .enumerate()
        .map(|(i, bytes)| {
            let id = uuid::Uuid::from_bytes_le(*bytes);
            if id.is_nil() || !seen.insert(id) {
                return Err("Invalid or repeated virtual desktop GUID".into());
            }
            Ok(VirtualDesktop {
                id: id.to_string(),
                number: i + 1,
                name: None,
            })
        })
        .collect()
}
fn decode_name(data: &[u8]) -> Option<String> {
    if !data.len().is_multiple_of(2) {
        return None;
    }
    let words: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|c| *c != 0)
        .collect();
    let name = String::from_utf16(&words).ok()?;
    let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}
pub fn discover() -> Result<Vec<VirtualDesktop>, String> {
    let ids = registry_value(
        KEY,
        "VirtualDesktopIDs",
        RRF_RT_REG_BINARY,
        MAX_DESKTOPS * 16,
    )?;
    let mut desktops = parse_ids(&ids)?;
    for d in &mut desktops {
        let path = format!("{KEY}\\Desktops\\{{{}}}", d.id);
        d.name = registry_value(&path, "Name", RRF_RT_REG_SZ, 2048)
            .ok()
            .and_then(|v| decode_name(&v));
    }
    if registry_value(
        KEY,
        "VirtualDesktopIDs",
        RRF_RT_REG_BINARY,
        MAX_DESKTOPS * 16,
    )? != ids
    {
        return Err("Virtual desktop list changed; refresh".into());
    }
    Ok(desktops)
}
#[derive(Debug, PartialEq, Eq)]
struct CurrentDesktopId {
    id: String,
    session_scoped: bool,
}
fn select_current_id(
    session: Option<Vec<u8>>,
    global: impl FnOnce() -> Result<Option<Vec<u8>>, String>,
) -> Result<CurrentDesktopId, String> {
    let session_scoped = session.is_some();
    let bytes = match session {
        Some(bytes) => bytes,
        None => global()?.ok_or("Current desktop unavailable")?,
    };
    let id = uuid::Uuid::from_bytes_le(
        bytes
            .try_into()
            .map_err(|_| "Invalid current desktop GUID")?,
    );
    if id.is_nil() {
        return Err("Current desktop unavailable".into());
    }
    Ok(CurrentDesktopId {
        id: id.to_string(),
        session_scoped,
    })
}
fn read_current_id() -> Result<CurrentDesktopId, String> {
    let mut session = 0;
    if unsafe { process_id_to_session_id(GetCurrentProcessId(), &mut session) } == 0 || session == 0
    {
        return Err("Interactive Windows session unavailable".into());
    }
    let key = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{session}\VirtualDesktops"
    );
    let read = |key| {
        registry_lookup(
            HKEY_CURRENT_USER,
            key,
            "CurrentVirtualDesktop",
            RRF_RT_REG_BINARY,
            16,
        )
    };
    select_current_id(read(&key)?, || read(KEY))
}
pub(crate) fn current_id() -> Result<String, String> {
    read_current_id().map(|current| current.id)
}
fn eligible_current(
    before: CurrentDesktopId,
    inventory: Vec<VirtualDesktop>,
    after: CurrentDesktopId,
) -> Result<VirtualDesktop, String> {
    if before != after {
        return Err("Current desktop changed; refresh".into());
    }
    let desktop = inventory
        .into_iter()
        .find(|d| d.id == after.id)
        .ok_or("Current desktop is not in the inventory; refresh")?;
    if desktop.number <= 1 {
        return Err("Desktop 1 is reserved for the user.".into());
    }
    Ok(desktop)
}
pub fn current() -> Result<VirtualDesktop, String> {
    let before = read_current_id()?;
    let inventory = discover()?;
    let after = read_current_id()?;
    eligible_current(before, inventory, after)
}
pub(crate) fn windows_build() -> Result<u32, String> {
    let data = registry_at(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
        RRF_RT_REG_SZ,
        128,
    )?;
    decode_name(&data)
        .and_then(|s| s.parse().ok())
        .ok_or("Windows build unavailable".into())
}
pub fn normalize_bindings(ids: &[String]) -> Result<Vec<String>, String> {
    if ids.len() > MAX_DESKTOPS - 1 {
        return Err("Too many bound desktops".into());
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for id in ids {
        let id = uuid::Uuid::parse_str(id).map_err(|_| "Invalid virtual desktop GUID")?;
        if id.is_nil() || !seen.insert(id) {
            return Err("Invalid or duplicate desktop binding".into());
        }
        result.push(id.to_string());
    }
    Ok(result)
}
pub fn update_binding(
    ids: &[String],
    inventory: &[VirtualDesktop],
    id: &str,
    bind: bool,
) -> Result<Vec<String>, String> {
    let mut next = normalize_bindings(ids)?;
    let id = uuid::Uuid::parse_str(id)
        .map_err(|_| "Invalid virtual desktop GUID")?
        .to_string();
    if bind {
        if !inventory.iter().any(|d| d.id == id && d.number > 1) {
            return Err("Desktop is no longer available for binding.".into());
        }
        if !next.contains(&id) {
            next.push(id);
        }
    } else {
        next.retain(|d| d != &id);
    }
    normalize_bindings(&next)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_source_falls_back_only_when_session_value_is_missing() {
        let id = uuid::Uuid::from_u128(2);
        let bytes = id.to_bytes_le().to_vec();
        let session = select_current_id(Some(bytes.clone()), || {
            panic!("global queried with session value")
        })
        .unwrap();
        assert_eq!(session.id, id.to_string());
        assert!(session.session_scoped);
        let global = select_current_id(None, || Ok(Some(bytes))).unwrap();
        assert_eq!(global.id, id.to_string());
        assert!(!global.session_scoped);
        assert!(
            select_current_id(Some(vec![1]), || panic!("invalid session value fell back")).is_err()
        );
        assert!(
            select_current_id(Some(vec![0; 16]), || panic!("nil session value fell back")).is_err()
        );
        assert!(select_current_id(None, || Ok(None)).is_err());
    }
    #[test]
    fn active_binding_requires_stable_secondary_desktop() {
        let a = uuid::Uuid::from_u128(1);
        let b = uuid::Uuid::from_u128(2);
        let gone = uuid::Uuid::from_u128(3);
        let list = parse_ids(&[a.to_bytes_le(), b.to_bytes_le()].concat()).unwrap();
        let state = |id: uuid::Uuid, session_scoped| CurrentDesktopId {
            id: id.to_string(),
            session_scoped,
        };
        let active = eligible_current(state(b, true), list.clone(), state(b, true)).unwrap();
        assert_eq!(active, list[1]);
        assert_eq!(
            eligible_current(state(a, true), list.clone(), state(a, true)).unwrap_err(),
            "Desktop 1 is reserved for the user."
        );
        assert!(eligible_current(state(b, true), list.clone(), state(a, true)).is_err());
        assert!(eligible_current(state(b, true), list.clone(), state(b, false)).is_err());
        assert!(eligible_current(state(gone, false), list, state(gone, false)).is_err());
    }
    #[test]
    #[ignore = "requires an interactive Windows Explorer session; read-only"]
    fn current_desktop_read_only() {
        match current() {
            Ok(desktop) => {
                assert!(desktop.number > 1);
                println!("Active Desktop {} is eligible to bind.", desktop.number);
            }
            Err(reason) if reason == "Desktop 1 is reserved for the user." => {
                println!("Active Desktop 1 correctly remains reserved.");
            }
            Err(reason) => panic!("Could not identify the active desktop: {reason}"),
        }
    }
    #[test]
    fn guid_order_and_validation() {
        let a = uuid::Uuid::parse_str("d83f1dfe-85d6-4728-8b94-1a8f916764cd").unwrap();
        let b = uuid::Uuid::new_v4();
        let mut data = a.to_bytes_le().to_vec();
        data.extend(b.to_bytes_le());
        let d = parse_ids(&data).unwrap();
        assert!(update_binding(&[], &d, &a.to_string(), true).is_err());
        let bound = update_binding(&[], &d, &b.to_string(), true).unwrap();
        assert_eq!(bound, vec![b.to_string()]);
        assert_eq!(
            update_binding(&bound, &d, &b.to_string(), true).unwrap(),
            bound
        );
        assert!(update_binding(&bound, &d[..1], &b.to_string(), true).is_err());
        assert!(
            update_binding(&bound, &[], &b.to_string(), false)
                .unwrap()
                .is_empty()
        );
        assert_eq!(d[0].id, a.to_string());
        assert_eq!(d[1].id, b.to_string());
        assert_eq!(d[1].number, 2);
        assert!(parse_ids(&data[..31]).is_err());
        assert!(parse_ids(&[0; 16]).is_err());
        assert!(parse_ids(&[a.to_bytes_le(), a.to_bytes_le()].concat()).is_err());
        assert_eq!(
            normalize_bindings(&[b.to_string().to_uppercase()]).unwrap(),
            vec![b.to_string()]
        );
        assert!(normalize_bindings(&[b.to_string(), b.to_string()]).is_err());
        let name: Vec<u8> = "Agent desk\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_name(&name).as_deref(), Some("Agent desk"));
    }
}
