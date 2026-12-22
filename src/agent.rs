#![cfg(windows)]
use serde::Serialize;
use std::{
    collections::HashMap,
    marker::PhantomData,
    rc::Rc,
    time::{Duration, Instant},
};
use uuid::Uuid;
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::*,
    },
    core::{BSTR, Interface},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
};

type Result<T> = std::result::Result<T, String>;
#[path = "agent_surfaces.rs"]
mod surfaces;

mod actions;
mod drag;
mod input;
mod keyboard;
mod pointer;
mod snapshot;
mod window;
use pointer::observed_point;
fn element_bounds(item: &IUIAutomationElement) -> Option<[i32; 4]> {
    unsafe {
        item.CurrentBoundingRectangle().ok().and_then(|r| {
            (r.right > r.left && r.bottom > r.top).then_some([r.left, r.top, r.right, r.bottom])
        })
    }
}
fn native<T>(r: windows::core::Result<T>) -> Result<T> {
    r.map_err(|e| format!("UIA operation failed: {e}"))
}
struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Node {
    pub reference: String,
    pub name: String,
    pub control_type: i32,
    pub role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    pub depth: usize,
    pub bounds: Option<[i32; 4]>,
    pub actions: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_position: Option<serde_json::Value>,
}
#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub id: String,
    pub complete: bool,
    pub window_bounds: Option<[i32; 4]>,
    pub nodes: Vec<Node>,
}
#[derive(Debug)]
pub enum Action<'a> {
    Focus,
    Invoke,
    SetValue(&'a str),
    Check(bool),
    Toggle,
    Expand(bool),
    Select,
    ScrollIntoView,
    Click,
    DoubleClick,
    TripleClick,
    RightClick,
    Hover,
    DragTo(&'a str),
    DragToPoint(&'a serde_json::Value),
    Wheel(i32),
    Scroll(i32),
    ScrollHorizontal(i32),
    Hotkey(&'a str),
    TypeText(&'a str),
    PressKey(&'a str),
}
struct RefEntry {
    element: IUIAutomationElement,
    name: String,
    kind: i32,
    bounds: Option<[i32; 4]>,
    depth: usize,
    actions: Vec<&'static str>,
    native_child: Option<usize>,
}
#[derive(Clone)]
struct ReadEntry {
    element: IUIAutomationElement,
    kind: i32,
    native_child: Option<usize>,
}
pub struct Session {
    refs: HashMap<String, RefEntry>,
    read_refs: HashMap<String, ReadEntry>,
    root: IUIAutomationElement,
    ui: IUIAutomation,
    hwnd: HWND,
    pid: u32,
    captured: Option<Instant>,
    captured_epoch: u64,
    snapshot_id: String,
    snapshot_bounds: Option<[i32; 4]>,
    foreground_input: bool,
    visible_cursor: bool,
    pub(crate) shortcuts: Option<crate::desktop_extras::Ticket>,
    pub(crate) cursor: crate::agent_cursor::Control,
    raw_background: bool,
    _com: Com,
    _thread: PhantomData<Rc<()>>,
}
fn exact_window(title: &str) -> Result<(HWND, u32)> {
    if title.is_empty() || title.len() > 1024 || title.contains('\0') {
        return Err("INVALID_TARGET".into());
    }
    struct Search<'a> {
        title: &'a str,
        found: Vec<(HWND, u32)>,
    }
    unsafe extern "system" fn visit(h: windows_sys::Win32::Foundation::HWND, l: isize) -> i32 {
        unsafe {
            let s = &mut *(l as *mut Search<'_>);
            if IsWindowVisible(h) == 0 {
                return 1;
            }
            let mut buf = [0u16; 1025];
            let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == s.title {
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                if pid != 0 {
                    s.found.push((HWND(h), pid));
                }
            }
            1
        }
    }
    let mut search = Search {
        title,
        found: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(visit), (&mut search as *mut Search<'_>) as isize);
    }
    match search.found.as_slice() {
        [one] => Ok(*one),
        [] => Err("WINDOW_NOT_FOUND".into()),
        _ => Err("AMBIGUOUS_TARGET".into()),
    }
}
pub(crate) fn desktop_hit_check(x: i32, y: i32) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let _com = Com;
        let ui: IUIAutomation = native(CoCreateInstance(
            &CUIAutomation8,
            None,
            CLSCTX_INPROC_SERVER,
        ))?;
        if let Ok(item) = ui.ElementFromPoint(windows::Win32::Foundation::POINT { x, y })
            && (!allowed(&item) || item.CurrentProcessId().ok() == Some(std::process::id() as i32))
        {
            return Err("Protected desktop target".into());
        }
    }
    Ok(())
}
fn allowed(item: &IUIAutomationElement) -> bool {
    unsafe { item.CurrentIsPassword().is_ok_and(|x| !x.as_bool()) }
}
fn name(item: &IUIAutomationElement) -> String {
    unsafe {
        item.CurrentName()
            .map(|s| s.to_string())
            .unwrap_or_default()
            .chars()
            .take(256)
            .collect()
    }
}
const UI_ROLES: [&str; 41] = [
    "button",
    "calendar",
    "checkbox",
    "combobox",
    "textfield",
    "link",
    "image",
    "listitem",
    "list",
    "menu",
    "menubar",
    "menuitem",
    "progressbar",
    "radiobutton",
    "scrollbar",
    "slider",
    "spinner",
    "statusbar",
    "tab",
    "tabitem",
    "text",
    "toolbar",
    "tooltip",
    "tree",
    "treeitem",
    "custom",
    "group",
    "thumb",
    "datagrid",
    "dataitem",
    "document",
    "splitbutton",
    "window",
    "pane",
    "header",
    "headeritem",
    "table",
    "titlebar",
    "separator",
    "semantichub",
    "appbar",
];
pub(crate) fn resolve_role(input: &str) -> Option<&'static str> {
    let role: String = input
        .trim()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .flat_map(char::to_lowercase)
        .collect();
    let role = match role.as_str() {
        "edit" | "textbox" | "input" => "textfield",
        "hyperlink" => "link",
        "toggle" => "checkbox",
        "label" => "text",
        other => other,
    };
    UI_ROLES
        .iter()
        .copied()
        .chain(["unknown"])
        .find(|candidate| *candidate == role)
}
fn role_name(kind: i32) -> &'static str {
    kind.checked_sub(50_000)
        .and_then(|n| UI_ROLES.get(n as usize).copied())
        .unwrap_or("unknown")
}
fn automation_id(item: &IUIAutomationElement) -> Option<String> {
    unsafe { item.CurrentAutomationId() }
        .ok()
        .map(|id| id.to_string().chars().take(256).collect::<String>())
        .filter(|id| !id.is_empty())
}
fn element_state(item: &IUIAutomationElement, key: &str) -> Option<bool> {
    unsafe {
        match key {
            "enabled" => item.CurrentIsEnabled().ok().map(|v| v.as_bool()),
            "visible" => item.CurrentIsOffscreen().ok().map(|v| !v.as_bool()),
            "focused" => item.CurrentHasKeyboardFocus().ok().map(|v| v.as_bool()),
            "checked" => {
                let value = item
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .ok()?
                    .CurrentToggleState()
                    .ok()?;
                if value == ToggleState_On {
                    Some(true)
                } else if value == ToggleState_Off {
                    Some(false)
                } else {
                    None
                }
            }
            "selected" => item
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
                .ok()?
                .CurrentIsSelected()
                .ok()
                .map(|v| v.as_bool()),
            "expanded" => {
                let value = item
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                    .ok()?
                    .CurrentExpandCollapseState()
                    .ok()?;
                if value == ExpandCollapseState_Expanded {
                    Some(true)
                } else if value == ExpandCollapseState_Collapsed {
                    Some(false)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}
const STATE_KEYS: [&str; 6] = [
    "visible", "enabled", "checked", "focused", "expanded", "selected",
];
fn element_value(item: &IUIAutomationElement, kind: i32) -> Option<String> {
    if !matches!(role_name(kind), "textfield" | "combobox" | "spinner") || !allowed(item) {
        return None;
    }
    unsafe {
        item.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()?
            .CurrentValue()
            .ok()
            .map(|v| v.to_string().chars().take(2048).collect())
    }
}
fn actions(item: &IUIAutomationElement) -> Vec<&'static str> {
    let mut a = Vec::new();
    unsafe {
        if !allowed(item) || !item.CurrentIsEnabled().is_ok_and(|v| v.as_bool()) {
            return a;
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .is_ok()
        {
            a.push("invoke");
            a.push("click");
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .is_ok_and(|v| v.CurrentIsReadOnly().is_ok_and(|r| !r.as_bool()))
        {
            a.extend(["set_value", "clear"]);
            if item.CurrentControlType().ok() == Some(UIA_EditControlTypeId) {
                a.push("type_text");
            }
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .is_ok()
        {
            a.extend(["check", "toggle"]);
            if item.CurrentControlType().ok() == Some(UIA_CheckBoxControlTypeId) {
                a.push("click");
            }
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            .is_ok()
        {
            a.push("expand");
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .is_ok()
        {
            a.push("select");
            if item
                .CurrentControlType()
                .ok()
                .is_some_and(|k| k == UIA_RadioButtonControlTypeId || k == UIA_TabItemControlTypeId)
            {
                a.push("click");
            }
        }
        if item
            .GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
            .is_ok()
        {
            a.push("scroll_into_view");
        }
        if let Ok(p) = item.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) {
            if p.CurrentVerticallyScrollable().is_ok_and(|v| v.as_bool()) {
                a.extend(["scroll", "wheel"]);
            }
            if p.CurrentHorizontallyScrollable().is_ok_and(|v| v.as_bool()) {
                a.push("scroll_horizontal");
            }
        }
    }
    a
}
fn scroll_position(item: &IUIAutomationElement) -> Option<serde_json::Value> {
    unsafe {
        let p = item
            .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
            .ok()?;
        let vertical = p.CurrentVerticallyScrollable().ok()?.as_bool();
        let horizontal = p.CurrentHorizontallyScrollable().ok()?.as_bool();
        let valid = |v: f64| {
            if v.is_finite() && (0.0..=100.0).contains(&v) {
                Some(v)
            } else {
                None
            }
        };
        Some(
            serde_json::json!({"vertical_percent":if vertical{valid(p.CurrentVerticalScrollPercent().ok()?)}else{None},"horizontal_percent":if horizontal{valid(p.CurrentHorizontalScrollPercent().ok()?)}else{None}}),
        )
    }
}
fn valid_delta(delta: i32) -> Result<()> {
    if delta == 0 || !(-600..=600).contains(&delta) || delta % 120 != 0 {
        return Err("Scroll delta must be a nonzero multiple of 120, at most 600".into());
    }
    Ok(())
}
pub(crate) fn scroll_delta(args: &serde_json::Value) -> Result<i32> {
    let delta = args["delta"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or("Invalid delta")?;
    valid_delta(delta)?;
    Ok(delta)
}
impl Session {
    pub fn open_local(title: &str) -> Result<Self> {
        Self::open_with_input(title, false)
    }
    pub(crate) fn open_with_input(title: &str, foreground_input: bool) -> Result<Self> {
        let (hwnd, pid) = exact_window(title)?;
        let mut session = Self::open_handle(hwnd.0, pid, foreground_input)?;
        session.visible_cursor = true;
        Ok(session)
    }
    pub(crate) fn open_discovered(
        target: &crate::desktop::Target,
        foreground_input: bool,
    ) -> Result<Self> {
        let current = target.current().ok_or("STALE_WINDOW")?;
        let mut session = Self::open_handle(
            current.identity.handle as _,
            current.identity.pid,
            foreground_input,
        )?;
        if target.current().is_none() {
            return Err("STALE_WINDOW".into());
        }
        session.verify_window()?;
        session.visible_cursor = true;
        Ok(session)
    }
    pub(crate) fn bound_window(&self) -> (usize, u32) {
        (self.hwnd.0 as usize, self.pid)
    }
    pub(crate) fn open_handle(
        raw: windows_sys::Win32::Foundation::HWND,
        pid: u32,
        foreground_input: bool,
    ) -> Result<Self> {
        let hwnd = HWND(raw);
        let mut current = 0;
        if unsafe { GetWindowThreadProcessId(raw, &mut current) } == 0 || current != pid {
            return Err("STALE_WINDOW".into());
        }
        if pid == std::process::id() {
            return Err("Cannot grant access to locMCP itself".into());
        }
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| e.to_string())?;
            let com = Com;
            let ui: IUIAutomation = native(CoCreateInstance(
                &CUIAutomation8,
                None,
                CLSCTX_INPROC_SERVER,
            ))?;
            let ui2: IUIAutomation2 = native(ui.cast())?;
            native(ui2.SetAutoSetFocus(false))?;
            let root = native(ui.ElementFromHandle(hwnd))?;
            Ok(Self {
                refs: HashMap::new(),
                read_refs: HashMap::new(),
                root,
                ui,
                hwnd,
                pid,
                captured: None,
                captured_epoch: 0,
                snapshot_id: String::new(),
                snapshot_bounds: None,
                foreground_input,
                visible_cursor: false,
                shortcuts: None,
                cursor: Default::default(),
                raw_background: false,
                _com: com,
                _thread: PhantomData,
            })
        }
    }
    pub(crate) fn enable_raw_background(&mut self) {
        if !self.foreground_input {
            self.raw_background = true;
        }
    }
    fn walker(&self) -> Result<IUIAutomationTreeWalker> {
        unsafe {
            if self.raw_background {
                native(self.ui.RawViewWalker())
            } else {
                native(self.ui.ControlViewWalker())
            }
        }
    }
    fn valid_child(&self, h: windows_sys::Win32::Foundation::HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let mut pid = 0;
            !h.is_null()
                && h != self.hwnd.0
                && IsWindow(h) != 0
                && IsChild(self.hwnd.0, h) != 0
                && GetAncestor(h, GA_ROOT) == self.hwnd.0
                && GetWindowThreadProcessId(h, &mut pid) != 0
                && pid == self.pid
                && IsWindowVisible(h) != 0
        }
    }
    pub(crate) fn window_alive(&self) -> bool {
        unsafe {
            let mut pid = 0;
            IsWindow(self.hwnd.0) != 0
                && GetWindowThreadProcessId(self.hwnd.0, &mut pid) != 0
                && pid == self.pid
        }
    }
    fn verify_window(&self) -> Result<()> {
        unsafe {
            let mut pid = 0;
            if IsWindow(self.hwnd.0) == 0
                || GetWindowThreadProcessId(self.hwnd.0, &mut pid) == 0
                || pid != self.pid
            {
                return Err("STALE_WINDOW".into());
            }
            let current = native(self.ui.ElementFromHandle(self.hwnd))?;
            if !native(self.ui.CompareElements(&current, &self.root))?.as_bool() {
                return Err("STALE_WINDOW".into());
            }
        }
        Ok(())
    }
}
