use serde::Serialize;
#[derive(Debug, Serialize)]
pub struct Element {
    pub name: String,
    pub class: String,
    pub automation_id: String,
    pub control_type: i32,
    pub enabled: bool,
    pub depth: usize,
}
#[cfg(windows)]
pub fn window_snapshot(title: &str, limit: usize) -> Result<Vec<Element>, String> {
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let _com = Com;
        if title.is_empty() || title.contains('\0') {
            return Err("Expected exact non-empty window title".into());
        }
        let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
        if hwnd.is_null() {
            return Err("Target window not found".into());
        }
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        let root = ui
            .ElementFromHandle(HWND(hwnd))
            .map_err(|e| e.to_string())?;
        let walker = ui.ControlViewWalker().map_err(|e| e.to_string())?;
        let mut pending: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        let mut out = Vec::new();
        let limit = limit.clamp(1, 200);
        while let Some((item, depth)) = pending.pop() {
            if out.len() >= limit {
                break;
            }
            let sensitive = item
                .CurrentIsPassword()
                .map(|v| v.as_bool())
                .unwrap_or(true);
            out.push(Element {
                name: if sensitive {
                    "[protected]".into()
                } else {
                    item.CurrentName()
                        .map(|v| v.to_string())
                        .unwrap_or_default()
                        .chars()
                        .take(256)
                        .collect()
                },
                class: item
                    .CurrentClassName()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
                    .chars()
                    .take(128)
                    .collect(),
                automation_id: if sensitive {
                    String::new()
                } else {
                    item.CurrentAutomationId()
                        .map(|v| v.to_string())
                        .unwrap_or_default()
                        .chars()
                        .take(128)
                        .collect()
                },
                control_type: item.CurrentControlType().map(|v| v.0).unwrap_or_default(),
                enabled: item
                    .CurrentIsEnabled()
                    .map(|v| v.as_bool())
                    .unwrap_or(false),
                depth,
            });
            if depth >= 12 || sensitive {
                continue;
            }
            let mut siblings = Vec::new();
            let mut child = walker.GetFirstChildElement(&item).ok();
            while let Some(node) = child {
                if siblings.len() >= limit.saturating_sub(out.len()) {
                    break;
                }
                child = walker.GetNextSiblingElement(&node).ok();
                siblings.push(node);
            }
            pending.extend(siblings.into_iter().rev().map(|n| (n, depth + 1)));
        }
        Ok(out)
    }
}
#[cfg(not(windows))]
pub fn window_snapshot(_: &str, _: usize) -> Result<Vec<Element>, String> {
    Err("Windows required".into())
}
