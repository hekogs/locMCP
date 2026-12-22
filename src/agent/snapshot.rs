use super::*;
impl Session {
    pub fn screenshot_bmp(&self) -> Result<Vec<u8>> {
        self.verify_window()?;
        let bmp = crate::capture::capture_window(self.hwnd.0)?;
        self.verify_window()?;
        Ok(bmp)
    }
    pub fn snapshot(&mut self, limit: usize) -> Result<Snapshot> {
        self.snapshot_to_depth(limit, 12)
    }
    pub(crate) fn snapshot_to_depth(&mut self, limit: usize, max_depth: usize) -> Result<Snapshot> {
        let max_depth = max_depth.min(12);
        self.refs.clear();
        self.read_refs.clear();
        self.captured = None;
        self.verify_window()?;
        self.captured_epoch = crate::agent_bridge::observation_epoch();
        self.snapshot_bounds = element_bounds(&self.root);
        let limit = limit.clamp(1, 200);
        let id = Uuid::new_v4().simple().to_string();
        let mut nodes = Vec::new();
        let mut complete = true;
        unsafe {
            let walker = self.walker()?;
            let mut todo = vec![(self.root.clone(), 0usize)];
            while let Some((item, depth)) = todo.pop() {
                if nodes.len() >= limit {
                    complete = false;
                    break;
                }
                if !allowed(&item) {
                    continue;
                }
                if item.CurrentProcessId().ok() != Some(self.pid as i32) {
                    continue;
                }
                let label = name(&item);
                let kind = native(item.CurrentControlType())?.0;
                let mut a = actions(&item);
                if self.foreground_input
                    && item.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                    && item.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
                {
                    a.extend([
                        "click",
                        "double_click",
                        "triple_click",
                        "right_click",
                        "hover",
                        "wheel",
                        "drag_to",
                    ]);
                    if item.CurrentIsKeyboardFocusable().is_ok_and(|v| v.as_bool()) {
                        a.push("focus");
                        a.push("type_text");
                        a.push("press_key");
                        a.push("hotkey");
                    }
                }
                if self.foreground_input
                    && self.visible_cursor
                    && kind == UIA_ListItemControlTypeId.0
                    && self.root.CurrentClassName().is_ok_and(|c| c == "Progman")
                    && a.contains(&"drag_to")
                {
                    a.push("drag_to_point");
                }
                let mut seen = std::collections::HashSet::new();
                a.retain(|op| seen.insert(*op));
                let reference = format!("@{}:e{}", id, nodes.len() + 1);
                let bounds = element_bounds(&item);
                if !a.is_empty() {
                    self.refs.insert(
                        reference.clone(),
                        RefEntry {
                            element: item.clone(),
                            name: label.clone(),
                            kind,
                            bounds,
                            depth,
                            actions: a.clone(),
                            native_child: None,
                        },
                    );
                }
                self.read_refs.insert(
                    reference.clone(),
                    ReadEntry {
                        element: item.clone(),
                        kind,
                        native_child: None,
                    },
                );
                nodes.push(Node {
                    reference,
                    name: label,
                    control_type: kind,
                    role: role_name(kind),
                    automation_id: automation_id(&item),
                    depth,
                    bounds,
                    actions: a,
                    scroll_position: scroll_position(&item),
                });
                if depth >= max_depth {
                    if walker.GetFirstChildElement(&item).is_ok() {
                        complete = false;
                    }
                    continue;
                }
                let mut siblings = Vec::new();
                let mut next = walker.GetFirstChildElement(&item).ok();
                while let Some(child) = next {
                    if siblings.len() >= limit {
                        complete = false;
                        break;
                    }
                    next = walker.GetNextSiblingElement(&child).ok();
                    siblings.push(child);
                }
                todo.extend(siblings.into_iter().rev().map(|v| (v, depth + 1)));
            }
        }
        if self.raw_background && max_depth >= 1 {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            struct Children {
                root: HWND,
                pid: u32,
                handles: Vec<usize>,
                overflow: bool,
            }
            unsafe extern "system" fn visit(
                h: windows_sys::Win32::Foundation::HWND,
                arg: isize,
            ) -> i32 {
                unsafe {
                    let c = &mut *(arg as *mut Children);
                    let mut pid = 0;
                    if GetWindowThreadProcessId(h, &mut pid) != 0
                        && pid == c.pid
                        && GetAncestor(h, GA_ROOT) == c.root.0
                        && IsWindowVisible(h) != 0
                    {
                        if c.handles.len() >= 200 {
                            c.overflow = true;
                            return 0;
                        }
                        c.handles.push(h as usize);
                    }
                    1
                }
            }
            let mut children = Children {
                root: self.hwnd,
                pid: self.pid,
                handles: Vec::new(),
                overflow: false,
            };
            unsafe {
                EnumChildWindows(
                    self.hwnd.0,
                    Some(visit),
                    (&mut children as *mut Children) as isize,
                );
            }
            complete &= !children.overflow;
            for handle in children.handles {
                if nodes.len() >= limit {
                    complete = false;
                    break;
                }
                let h = handle as windows_sys::Win32::Foundation::HWND;
                unsafe {
                    if !self.valid_child(h) {
                        continue;
                    }
                    let Ok(item) = self.ui.ElementFromHandle(HWND(h)) else {
                        complete = false;
                        continue;
                    };
                    if !allowed(&item)
                        || item.CurrentProcessId().ok() != Some(self.pid as i32)
                        || item.CurrentNativeWindowHandle().ok() != Some(HWND(h))
                    {
                        continue;
                    }
                    if self.read_refs.values().any(|r| {
                        self.ui
                            .CompareElements(&r.element, &item)
                            .is_ok_and(|v| v.as_bool())
                    }) {
                        continue;
                    }
                    let Ok(kind) = item.CurrentControlType() else {
                        complete = false;
                        continue;
                    };
                    let label = name(&item);
                    let a = actions(&item);
                    let bounds = element_bounds(&item);
                    let reference = format!("@{}:e{}", id, nodes.len() + 1);
                    if !a.is_empty() {
                        self.refs.insert(
                            reference.clone(),
                            RefEntry {
                                element: item.clone(),
                                name: label.clone(),
                                kind: kind.0,
                                bounds,
                                depth: 1,
                                actions: a.clone(),
                                native_child: Some(handle),
                            },
                        );
                    }
                    self.read_refs.insert(
                        reference.clone(),
                        ReadEntry {
                            element: item.clone(),
                            kind: kind.0,
                            native_child: Some(handle),
                        },
                    );
                    nodes.push(Node {
                        reference,
                        name: label,
                        control_type: kind.0,
                        role: role_name(kind.0),
                        automation_id: automation_id(&item),
                        depth: 1,
                        bounds,
                        actions: a,
                        scroll_position: scroll_position(&item),
                    });
                }
            }
        }
        self.captured = Some(Instant::now());
        self.snapshot_id = id.clone();
        Ok(Snapshot {
            id,
            complete,
            window_bounds: self.snapshot_bounds,
            nodes,
        })
    }
    pub(crate) fn keep_observed_nodes(&mut self, snapshot: &Snapshot) {
        let references: std::collections::HashSet<&str> = snapshot
            .nodes
            .iter()
            .map(|node| node.reference.as_str())
            .collect();
        self.refs
            .retain(|reference, _| references.contains(reference.as_str()));
        self.read_refs
            .retain(|reference, _| references.contains(reference.as_str()));
    }
    pub(super) fn read_entry(&self, reference: &str) -> Result<&ReadEntry> {
        if self
            .captured
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
            || self.captured_epoch != crate::agent_bridge::observation_epoch()
        {
            return Err("STALE_REF".into());
        }
        let entry = self.read_refs.get(reference).ok_or("STALE_REF")?;
        self.verify_window()?;
        unsafe {
            if entry.element.CurrentControlType().ok().map(|v| v.0) != Some(entry.kind) {
                return Err("STALE_REF".into());
            }
            let walker = self.walker()?;
            let mut item = entry.element.clone();
            for _ in 0..64 {
                if !allowed(&item) || item.CurrentProcessId().ok() != Some(self.pid as i32) {
                    return Err("STALE_REF".into());
                }
                if native(self.ui.CompareElements(&item, &self.root))?.as_bool() {
                    return Ok(entry);
                }
                match walker.GetParentElement(&item) {
                    Ok(parent) => item = parent,
                    Err(_) => break,
                }
            }
            if self.raw_background
                && entry.native_child.is_some_and(|raw| {
                    let h = raw as windows_sys::Win32::Foundation::HWND;
                    self.valid_child(h)
                        && entry.element.CurrentNativeWindowHandle().ok() == Some(HWND(h))
                        && self.ui.ElementFromHandle(HWND(h)).is_ok_and(|live| {
                            self.ui
                                .CompareElements(&live, &entry.element)
                                .is_ok_and(|v| v.as_bool())
                        })
                })
            {
                return Ok(entry);
            }
        }
        Err("STALE_REF".into())
    }
    pub(crate) fn get_property(
        &self,
        reference: &str,
        property: &str,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        let entry = self.read_entry(reference)?;
        let item = &entry.element;
        let value = match property {
            "name" | "title" => json!(name(item)),
            "text" => json!(element_value(item, entry.kind).unwrap_or_else(|| name(item))),
            "value" => json!(element_value(item, entry.kind)),
            "role" => json!(role_name(entry.kind)),
            "bounds" => json!(element_bounds(item)),
            "automation_id" => json!(automation_id(item)),
            "states" => {
                let states: serde_json::Map<String, serde_json::Value> = STATE_KEYS
                    .iter()
                    .map(|key| ((*key).to_owned(), json!(element_state(item, key))))
                    .collect();
                json!(states)
            }
            _ => return Err("Unsupported property".into()),
        };
        self.read_entry(reference)?;
        Ok(json!({"reference":reference,"property":property,"value":value}))
    }
    pub(crate) fn is_state(&self, reference: &str, property: &str) -> Result<serde_json::Value> {
        if !STATE_KEYS.contains(&property) {
            return Err("Unsupported state".into());
        }
        let entry = self.read_entry(reference)?;
        let value = element_state(&entry.element, property);
        self.read_entry(reference)?;
        Ok(
            serde_json::json!({"reference":reference,"property":property,"value":value,"supported":value.is_some()}),
        )
    }
    pub(crate) fn wait_probe(&self, wait: &crate::agent_wait::Wait) -> Result<serde_json::Value> {
        use crate::agent_wait::{Event, Mode, matches_text};
        use serde_json::json;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        self.verify_window()?;
        let wanted = wait.expected.unwrap_or(true);
        if wait.event == Some(Event::FocusChanged) {
            let foreground = unsafe { GetForegroundWindow() } == self.hwnd.0;
            return Ok(json!({"state":foreground,"known":true}));
        }
        if let Some(reference) = wait.reference.as_deref() {
            let entry = self.read_entry(reference)?;
            let prop = wait.property.as_deref().unwrap_or("exists");
            let state = if prop == "exists" {
                Some(true)
            } else {
                element_state(&entry.element, prop)
            };
            self.read_entry(reference)?;
            return Ok(json!({"matched":state == Some(wanted),"known":state.is_some()}));
        }
        let menu = wait.condition == Mode::Menu
            || matches!(wait.event, Some(Event::MenuOpened | Event::MenuClosed));
        if menu {
            let native_open = unsafe {
                let mut pid = 0;
                let thread = GetWindowThreadProcessId(self.hwnd.0, &mut pid);
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                thread != 0
                    && pid == self.pid
                    && GetGUIThreadInfo(thread, &mut info) != 0
                    && (info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)) != 0
                    && (info.hwndMenuOwner == self.hwnd.0
                        || (!info.hwndMenuOwner.is_null()
                            && GetAncestor(info.hwndMenuOwner, GA_ROOT) == self.hwnd.0))
            };
            if native_open {
                self.verify_window()?;
                return Ok(json!({"state":true,"matched":wanted,"known":true}));
            }
        }

        let started = Instant::now();
        let walker = self.walker()?;
        let role = wait.role.as_deref().and_then(resolve_role);
        let property = wait.property.as_deref().unwrap_or("exists");
        let mut todo = vec![(self.root.clone(), 0usize)];
        let mut visited = 0usize;
        let mut count = 0usize;
        let mut complete = true;
        let mut unknown = false;
        let mut qualified = false;
        let mut matched = false;
        let text_min = wait.count.unwrap_or(1);
        unsafe {
            while let Some((item, depth)) = todo.pop() {
                visited += 1;
                if visited > 200 || started.elapsed() >= Duration::from_millis(175) {
                    complete = false;
                    break;
                }
                if !allowed(&item) || item.CurrentProcessId().ok() != Some(self.pid as i32) {
                    continue;
                }
                let Ok(kind) = item.CurrentControlType() else {
                    complete = false;
                    continue;
                };
                if menu {
                    if kind == UIA_MenuControlTypeId {
                        match element_state(&item, "visible") {
                            Some(true) => {
                                matched = true;
                                break;
                            }
                            None => unknown = true,
                            _ => {}
                        }
                    }
                } else if let Some(query) = wait.text.as_deref() {
                    if matches_text(&name(&item), query, wait.exact == Some(true))
                        || element_value(&item, kind.0)
                            .is_some_and(|v| matches_text(&v, query, wait.exact == Some(true)))
                    {
                        count += 1;
                        if count >= text_min {
                            matched = true;
                            break;
                        }
                    }
                } else if role.is_none_or(|r| role_name(kind.0) == r)
                    && wait
                        .name
                        .as_deref()
                        .is_none_or(|n| matches_text(&name(&item), n, wait.exact == Some(true)))
                    && wait
                        .automation_id
                        .as_deref()
                        .is_none_or(|v| automation_id(&item).as_deref() == Some(v))
                {
                    qualified = true;
                    if property == "exists" {
                        matched = wanted;
                        break;
                    }
                    match element_state(&item, property) {
                        Some(value) if value == wanted => {
                            matched = true;
                            break;
                        }
                        None => unknown = true,
                        _ => {}
                    }
                }
                let mut next = walker.GetFirstChildElement(&item).ok();
                if depth >= 12 {
                    if next.is_some() {
                        complete = false;
                    }
                    continue;
                }
                let mut siblings = Vec::new();
                while let Some(child) = next {
                    if todo.len() + siblings.len() + visited >= 200
                        || started.elapsed() >= Duration::from_millis(175)
                    {
                        complete = false;
                        break;
                    }
                    next = walker.GetNextSiblingElement(&child).ok();
                    siblings.push(child);
                }
                todo.extend(siblings.into_iter().rev().map(|child| (child, depth + 1)));
            }
        }
        self.verify_window()?;
        if menu {
            let state = if matched {
                Some(true)
            } else if complete && !unknown {
                Some(false)
            } else {
                None
            };
            return Ok(
                json!({"state":state,"matched":state == Some(wanted),"known":state.is_some()}),
            );
        }
        if wait.condition == Mode::Text {
            return Ok(json!({"matched":matched,"known":matched || complete,"count":count}));
        }
        if property == "exists" && !wanted && !qualified && complete {
            matched = true;
        }
        Ok(json!({"matched":matched,"known":matched || (complete && !unknown)}))
    }
}
