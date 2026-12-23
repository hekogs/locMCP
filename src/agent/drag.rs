use super::*;
impl Session {
    pub(crate) fn drag_to_point(
        &mut self,
        args: &serde_json::Value,
        active: impl Fn() -> bool,
    ) -> Result<serde_json::Value> {
        use windows_sys::Win32::{
            Foundation::POINT,
            UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
        };
        if self.captured_epoch != crate::agent_bridge::observation_epoch() {
            self.refs.clear();
            self.captured = None;
            return Err("STALE_REF".into());
        }
        let entry = args["reference"].as_str().and_then(|r| self.refs.remove(r));
        self.refs.clear();
        if !self
            .captured
            .take()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return Err("STALE_REF".into());
        }
        let entry = entry.ok_or("STALE_REF")?;
        if !self.foreground_input
            || !self.visible_cursor
            || !entry.actions.contains(&"drag_to_point")
        {
            return Err("Approved desktop icon required".into());
        }
        let coordinate = |k: &str| -> Result<i32> {
            args[k]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| format!("Invalid {k}"))
        };
        let x = coordinate("x")?;
        let y = coordinate("y")?;
        self.verify_window()?;
        unsafe {
            if !active() || GetForegroundWindow() != self.hwnd.0 {
                return Err("TARGET_NOT_FOREGROUND_OR_REVOKED".into());
            }
            let source = entry.element;
            if self
                .root
                .CurrentClassName()
                .map(|c| c.to_string())
                .ok()
                .as_deref()
                != Some("Progman")
                || entry.kind != UIA_ListItemControlTypeId.0
                || !allowed(&source)
                || source.CurrentProcessId().ok() != Some(self.pid as i32)
                || source.CurrentControlType().ok().map(|v| v.0) != Some(entry.kind)
                || name(&source) != entry.name
                || !source.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
            {
                return Err("STALE_REF".into());
            }
            let walker = self.walker()?;
            let list = native(walker.GetParentElement(&source))?;
            if list
                .CurrentClassName()
                .map(|c| c.to_string())
                .ok()
                .as_deref()
                != Some("SysListView32")
                || list.CurrentProcessId().ok() != Some(self.pid as i32)
            {
                return Err("Expected the approved desktop icon list".into());
            }
            let list_hwnd = native(list.CurrentNativeWindowHandle())?.0;
            if list_hwnd.is_null() || GetAncestor(list_hwnd, GA_ROOT) != self.hwnd.0 {
                return Err("Desktop list native identity unavailable".into());
            }
            let is_blank = |px: i32, py: i32| -> Result<bool> {
                let hit = WindowFromPoint(POINT { x: px, y: py });
                if hit != list_hwnd || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                    let mut class = [0u16; 128];
                    let n = GetClassNameW(hit, class.as_mut_ptr(), class.len() as i32);
                    return Err(format!(
                        "Desktop point not on exact icon list: class={}",
                        String::from_utf16_lossy(&class[..n.max(0) as usize])
                    ));
                }
                let rect = native(list.CurrentBoundingRectangle())?;
                if px < rect.left || px >= rect.right || py < rect.top || py >= rect.bottom {
                    return Ok(false);
                }
                let mut next = walker.GetFirstChildElement(&list).ok();
                let mut count = 0;
                while let Some(child) = next {
                    count += 1;
                    if count > 2048 {
                        return Err("Desktop icon enumeration limit".into());
                    }
                    if child.CurrentProcessId().ok() != Some(self.pid as i32) || !allowed(&child) {
                        return Err("Unexpected desktop child".into());
                    }
                    let bounds = native(child.CurrentBoundingRectangle())?;
                    if px >= bounds.left
                        && px < bounds.right
                        && py >= bounds.top
                        && py < bounds.bottom
                    {
                        return Ok(false);
                    }
                    next = walker.GetNextSiblingElement(&child).ok();
                }
                if count == 0 {
                    return Err("Desktop icon enumeration unavailable".into());
                }
                Ok(true)
            };
            if !is_blank(x, y)? {
                return Err("Drop destination must be empty desktop space".into());
            }
            let bounds = native(source.CurrentBoundingRectangle())?;
            if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
                return Err("Invalid desktop icon bounds".into());
            }
            let mut a = windows::Win32::Foundation::POINT::default();
            if !source.GetClickablePoint(&mut a).is_ok_and(|v| v.as_bool()) {
                a.x = bounds.left + (bounds.right - bounds.left) / 2;
                a.y = bounds.top + ((bounds.bottom - bounds.top) / 3).clamp(1, 25);
            }
            if a.x < bounds.left
                || a.x >= bounds.right
                || a.y < bounds.top
                || a.y >= bounds.bottom
                || WindowFromPoint(POINT { x: a.x, y: a.y }) != list_hwnd
            {
                return Err("Icon point occluded or outside verified bounds".into());
            }
            let mut next = walker.GetFirstChildElement(&list).ok();
            let mut matched = false;
            let mut count = 0;
            while let Some(child) = next {
                count += 1;
                if count > 2048 {
                    return Err("Desktop icon enumeration limit".into());
                }
                let rect = native(child.CurrentBoundingRectangle())?;
                if a.x >= rect.left && a.x < rect.right && a.y >= rect.top && a.y < rect.bottom {
                    if matched || !native(self.ui.CompareElements(&child, &source))?.as_bool() {
                        return Err("Icon point ambiguous".into());
                    }
                    matched = true;
                }
                next = walker.GetNextSiblingElement(&child).ok();
            }
            if !matched {
                return Err("Icon point not verified".into());
            }
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let inside = |px: i32, py: i32| {
                px as i64 >= vx as i64
                    && py as i64 >= vy as i64
                    && (px as i64) < vx as i64 + vw as i64
                    && (py as i64) < vy as i64 + vh as i64
            };
            if vw <= 1
                || vh <= 1
                || !inside(a.x, a.y)
                || !inside(x, y)
                || (x as i64 - a.x as i64).abs() > 8192
                || (y as i64 - a.y as i64).abs() > 8192
            {
                return Err("Invalid desktop coordinates".into());
            }
            let keys = [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
            ];
            if keys.iter().any(|k| GetAsyncKeyState(*k as i32) < 0) {
                return Err("USER_INPUT_ACTIVE".into());
            }
            let selection = native(
                source.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                ),
            )?;
            native(selection.Select())?;
            let selected =
                native(
                    native(list.GetCurrentPatternAs::<IUIAutomationSelectionPattern>(
                        UIA_SelectionPatternId,
                    ))?
                    .GetCurrentSelection(),
                )?;
            if native(selected.Length())? != 1
                || !native(
                    self.ui
                        .CompareElements(&native(selected.GetElement(0))?, &source),
                )?
                .as_bool()
            {
                return Err("Single icon selection not confirmed".into());
            }
            let steps = 20;
            for n in 0..=steps {
                let px = a.x + (x - a.x) * n / steps;
                let py = a.y + (y - a.y) * n / steps;
                let hit = WindowFromPoint(POINT { x: px, y: py });
                if hit.is_null() || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                    return Err("DRAG_PATH_OUTSIDE_WINDOW".into());
                }
            }
            let send = |flags: u32| -> Result<()> {
                let event = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dwFlags: flags,
                            ..Default::default()
                        },
                    },
                };
                if flags != MOUSEEVENTF_LEFTUP {
                    crate::physical_input::check()?;
                }
                if crate::physical_input::send(&[event]) != 1 {
                    return Err("INPUT_INCOMPLETE".into());
                }
                Ok(())
            };
            let verify = || -> Result<()> {
                crate::physical_input::check()?;
                if !active() || GetForegroundWindow() != self.hwnd.0 {
                    return Err("TARGET_NOT_FOREGROUND_OR_REVOKED".into());
                }
                self.verify_window()?;
                if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_RBUTTON]
                    .iter()
                    .any(|k| GetAsyncKeyState(*k as i32) < 0)
                {
                    return Err("USER_INPUT_ACTIVE".into());
                }
                Ok(())
            };
            verify()?;
            if GetAsyncKeyState(VK_LBUTTON as i32) < 0 {
                return Err("USER_INPUT_ACTIVE".into());
            }
            if SetCursorPos(a.x, a.y) == 0 {
                return Err("CURSOR_MOVE_FAILED".into());
            }
            self.cursor
                .show(a.x, a.y, crate::agent_cursor::Motion::Drag);
            verify()?;
            send(MOUSEEVENTF_LEFTDOWN)?;
            let result = (|| -> Result<()> {
                std::thread::sleep(Duration::from_millis(90));
                let (mut last_x, mut last_y) = (a.x, a.y);
                for n in 1..=steps {
                    verify()?;
                    let mut cursor = POINT { x: 0, y: 0 };
                    if GetCursorPos(&mut cursor) == 0
                        || (cursor.x - last_x).abs() > 2
                        || (cursor.y - last_y).abs() > 2
                    {
                        return Err("USER_CURSOR_MOVED".into());
                    }
                    let px = a.x + (x - a.x) * n / steps;
                    let py = a.y + (y - a.y) * n / steps;
                    let hit = WindowFromPoint(POINT { x: px, y: py });
                    if hit.is_null() || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                        return Err("DRAG_PATH_OUTSIDE_WINDOW".into());
                    }
                    if SetCursorPos(px, py) == 0 {
                        return Err("CURSOR_MOVE_FAILED".into());
                    }
                    self.cursor.show(px, py, crate::agent_cursor::Motion::Drag);
                    (last_x, last_y) = (px, py);
                    std::thread::sleep(Duration::from_millis(25));
                }
                verify()?;
                let mut cursor = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut cursor) == 0
                    || (cursor.x as i64 - x as i64).abs() > 2
                    || (cursor.y as i64 - y as i64).abs() > 2
                {
                    return Err("USER_CURSOR_MOVED".into());
                }
                if !is_blank(x, y)? {
                    return Err("Drop destination changed".into());
                }
                Ok(())
            })();
            if result.is_err()
                && GetForegroundWindow() == self.hwnd.0
                && active()
                && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_RBUTTON]
                    .iter()
                    .all(|k| GetAsyncKeyState(*k as i32) >= 0)
            {
                let key = |flags| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_ESCAPE,
                            dwFlags: flags,
                            ..Default::default()
                        },
                    },
                };
                let cancel = [key(0), key(KEYEVENTF_KEYUP)];
                crate::physical_input::send(&cancel);
            }
            let release = send(MOUSEEVENTF_LEFTUP);
            if result.is_err() || release.is_err() {
                self.cursor.hide();
                return Err(format!(
                    "DRAG_INTERRUPTED: inspect result ({:?}; {:?})",
                    result, release
                ));
            }
            self.cursor.show(x, y, crate::agent_cursor::Motion::Click);
            Ok(
                serde_json::json!({"requested":true,"x":x,"y":y,"hardware_cursor":true,"visual_cursor":self.cursor.enabled(),"next":"Inspect icon position; do not retry automatically."}),
            )
        }
    }
    pub(super) fn drag(
        &self,
        source: &IUIAutomationElement,
        destination: Option<RefEntry>,
        point_args: Option<&serde_json::Value>,
    ) -> Result<()> {
        use windows_sys::Win32::{
            Foundation::POINT,
            UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
        };
        if !self.foreground_input {
            return Err("Foreground input not approved".into());
        }
        unsafe {
            if GetForegroundWindow() != self.hwnd.0 {
                return Err("TARGET_NOT_FOREGROUND".into());
            }
            for k in [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
            ] {
                if GetAsyncKeyState(k as i32) < 0 {
                    return Err("USER_INPUT_ACTIVE".into());
                }
            }
            let point =
                |element: &IUIAutomationElement| -> Result<windows::Win32::Foundation::POINT> {
                    let mut p = windows::Win32::Foundation::POINT::default();
                    if !native(element.GetClickablePoint(&mut p))?.as_bool() {
                        return Err("NO_CLICKABLE_POINT".into());
                    }
                    let actual = native(self.ui.ElementFromPoint(p))?;
                    if !allowed(&actual)
                        || !native(self.ui.CompareElements(&actual, element))?.as_bool()
                    {
                        return Err("POINT_CHANGED".into());
                    }
                    Ok(p)
                };
            let a = point(source)?;
            self.verify_point_element(a.x, a.y)?;
            let b = if let Some(destination) = destination {
                let target = destination.element;
                if !destination.actions.contains(&"drag_to")
                    || !allowed(&target)
                    || target.CurrentProcessId().ok() != Some(self.pid as i32)
                    || !target.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                    || target.CurrentControlType().ok().map(|v| v.0) != Some(destination.kind)
                    || name(&target) != destination.name
                {
                    return Err("STALE_DESTINATION".into());
                }
                point(&target)?
            } else {
                let bounds = self
                    .snapshot_bounds
                    .ok_or("Missing observed window bounds")?;
                if element_bounds(&self.root) != Some(bounds) {
                    return Err("WINDOW_MOVED".into());
                }
                let (x, y) = observed_point(point_args.ok_or("Missing destination")?, bounds)?;
                self.verify_point_element(x, y)?;
                windows::Win32::Foundation::POINT { x, y }
            };
            if a == b {
                return Err("Drag endpoints coincide".into());
            }
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw <= 1 || vh <= 1 {
                return Err("Invalid display geometry".into());
            }
            let mouse = |flags: u32, dx: i32, dy: i32| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flags,
                        dx,
                        dy,
                        ..Default::default()
                    },
                },
            };
            let mut input = Vec::new();
            for n in 0..=16 {
                let x = a.x + (b.x - a.x) * n / 16;
                let y = a.y + (b.y - a.y) * n / 16;
                let hit = WindowFromPoint(POINT { x, y });
                if hit.is_null() || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                    return Err("DRAG_PATH_OUTSIDE_WINDOW".into());
                }
                if x < vx || y < vy || x >= vx + vw || y >= vy + vh {
                    return Err("DRAG_PATH_OUTSIDE_DISPLAY".into());
                }
                let nx = ((x - vx) as i64 * 65535 / (vw - 1) as i64) as i32;
                let ny = ((y - vy) as i64 * 65535 / (vh - 1) as i64) as i32;
                input.push(mouse(
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    nx,
                    ny,
                ));
                if n == 0 {
                    input.push(mouse(MOUSEEVENTF_LEFTDOWN, 0, 0));
                }
            }
            input.push(mouse(MOUSEEVENTF_LEFTUP, 0, 0));
            if GetForegroundWindow() != self.hwnd.0 {
                return Err("TARGET_NOT_FOREGROUND".into());
            }
            crate::physical_input::check()?;
            let generation = crate::physical_input::generation();
            for event in &input {
                if generation != crate::physical_input::generation() {
                    crate::physical_input::release_owned();
                    return Err("DRAG_CANCELLED".into());
                }
                if let Err(e) = crate::physical_input::check() {
                    crate::physical_input::release_owned();
                    return Err(e);
                }
                if GetForegroundWindow() != self.hwnd.0
                    || crate::physical_input::send(std::slice::from_ref(event)) != 1
                {
                    crate::physical_input::release_owned();
                    return Err("DRAG_INCOMPLETE: inspect result".into());
                }
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        Ok(())
    }
}
