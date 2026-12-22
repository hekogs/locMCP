use super::*;
impl Session {
    pub(super) fn require_foreground_effect(&self) -> Result<()> {
        use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
        if !self.foreground_input {
            return Err(
                "FOREGROUND_REQUIRED: existing local foreground authorization required".into(),
            );
        }
        self.verify_window()?;
        unsafe {
            if IsIconic(self.hwnd.0) != 0 {
                return Err("WINDOW_MINIMIZED: restore before interacting".into());
            }
            if [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
            ]
            .iter()
            .any(|k| GetAsyncKeyState(*k as i32) < 0)
            {
                return Err("USER_INPUT_ACTIVE".into());
            }
            if GetForegroundWindow() != self.hwnd.0
                && (SetForegroundWindow(self.hwnd.0) == 0 || GetForegroundWindow() != self.hwnd.0)
            {
                return Err("TARGET_NOT_FOREGROUND: Windows refused activation; bring the approved window forward manually".into());
            }
        }
        self.verify_window()
    }
    pub(super) fn invoke_visual(&self, item: &IUIAutomationElement) -> Result<()> {
        let point = self.cursor_point(item);
        if let Some((x, y)) = point {
            self.cursor.show(x, y, crate::agent_cursor::Motion::Hover);
        }
        unsafe {
            native(
                native(
                    item.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId),
                )?
                .Invoke(),
            )?;
        }
        if let Some((x, y)) = point {
            self.cursor.show(x, y, crate::agent_cursor::Motion::Click);
        }
        Ok(())
    }
    pub(super) fn scroll_container(
        &self,
        item: &IUIAutomationElement,
        horizontal: bool,
    ) -> Result<Option<IUIAutomationScrollPattern>> {
        unsafe {
            let walker = self.walker()?;
            let mut current = item.clone();
            for _ in 0..64 {
                if !allowed(&current) || current.CurrentProcessId().ok() != Some(self.pid as i32) {
                    return Err("SCROLL_SCOPE_CHANGED".into());
                }
                if let Ok(p) =
                    current.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                {
                    let supported = if horizontal {
                        native(p.CurrentHorizontallyScrollable())?
                    } else {
                        native(p.CurrentVerticallyScrollable())?
                    };
                    if supported.as_bool() {
                        return Ok(Some(p));
                    }
                }
                if native(self.ui.CompareElements(&current, &self.root))?.as_bool() {
                    return Ok(None);
                }
                current = native(walker.GetParentElement(&current))?;
            }
            Err("SCROLL_SCOPE_CHANGED".into())
        }
    }
    pub(super) fn scroll_pattern(
        &self,
        p: &IUIAutomationScrollPattern,
        delta: i32,
        horizontal: bool,
    ) -> Result<()> {
        valid_delta(delta)?;
        unsafe {
            let amount = if delta > 0 {
                ScrollAmount_SmallDecrement
            } else {
                ScrollAmount_SmallIncrement
            };
            let percent = || {
                if horizontal {
                    native(p.CurrentHorizontalScrollPercent())
                } else {
                    native(p.CurrentVerticalScrollPercent())
                }
            };
            let before = percent()?;
            if !before.is_finite() || !(0.0..=100.0).contains(&before) {
                return Err("Scroll position unavailable".into());
            }
            for _ in 0..delta.unsigned_abs() / 120 {
                let pos = percent()?;
                if !pos.is_finite() || !(0.0..=100.0).contains(&pos) {
                    return Err("SCROLL_POSITION_CHANGED".into());
                }
                if (delta > 0 && pos <= 0.0) || (delta < 0 && pos >= 100.0) {
                    break;
                }
                let (h, v) = if horizontal {
                    (amount, ScrollAmount_NoAmount)
                } else {
                    (ScrollAmount_NoAmount, amount)
                };
                native(p.Scroll(h, v))?;
                let after = percent()?;
                if !after.is_finite()
                    || !(0.0..=100.0).contains(&after)
                    || (delta > 0 && after >= pos)
                    || (delta < 0 && after <= pos)
                {
                    return Err("SCROLL_NOT_VERIFIED: inspect before retry".into());
                }
            }
        }
        Ok(())
    }
    pub(super) fn background_type(
        &self,
        item: &IUIAutomationElement,
        value: &str,
    ) -> Result<Option<&'static str>> {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        if value.is_empty() || value.len() > 1024 || value.chars().any(char::is_control) {
            return Err("Expected 1–1024 bytes of printable text".into());
        }
        unsafe {
            if item.CurrentControlType().ok() != Some(UIA_EditControlTypeId) {
                return Ok(None);
            }
            let Ok(p) = item.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            else {
                return Ok(None);
            };
            if native(p.CurrentIsReadOnly())?.as_bool() {
                return Err("READ_ONLY".into());
            }
            let before = native(p.CurrentValue())?.to_string();
            let hwnd = native(item.CurrentNativeWindowHandle())?.0;
            let mut class = [0u16; 64];
            let mut pid = 0;
            let n = if hwnd.is_null() {
                0
            } else {
                GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32)
            };
            if n > 0
                && String::from_utf16_lossy(&class[..n as usize]).eq_ignore_ascii_case("Edit")
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == self.pid
                && GetAncestor(hwnd, GA_ROOT) == self.hwnd.0
            {
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                if style & (0x20 | 0x800) != 0 {
                    return Err("Password or read-only edit denied".into());
                }
                let old: Vec<u16> = before.encode_utf16().collect();
                if old.len() > 4096 {
                    return Err("Native edit exceeds bounded insertion limit".into());
                }
                let mut selection = 0usize;
                if SendMessageTimeoutW(
                    hwnd,
                    0x00b0,
                    0,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    500,
                    &mut selection,
                ) == 0
                {
                    return Err("Native edit selection unavailable".into());
                }
                let start = selection & 0xffff;
                let end = (selection >> 16) & 0xffff;
                if start > end || end > old.len() {
                    return Err("Invalid native edit selection".into());
                }
                let mut expected = old[..start].to_vec();
                expected.extend(value.encode_utf16());
                expected.extend_from_slice(&old[end..]);
                let expected = String::from_utf16(&expected)
                    .map_err(|_| "Selection splits Unicode character")?;
                let text: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
                self.verify_window()?;
                let mut pid2 = 0;
                if GetWindowThreadProcessId(hwnd, &mut pid2) == 0
                    || pid2 != self.pid
                    || GetAncestor(hwnd, GA_ROOT) != self.hwnd.0
                    || !allowed(item)
                    || native(p.CurrentIsReadOnly())?.as_bool()
                    || native(p.CurrentValue())? != before
                {
                    return Err("Native edit changed".into());
                }
                let mut current = 0usize;
                if SendMessageTimeoutW(
                    hwnd,
                    0x00b0,
                    0,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    500,
                    &mut current,
                ) == 0
                    || current != selection
                {
                    return Err("Native selection changed".into());
                }
                let mut ignored = 0usize;
                if SendMessageTimeoutW(
                    hwnd,
                    0x00c2,
                    1,
                    text.as_ptr() as isize,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    500,
                    &mut ignored,
                ) == 0
                {
                    return Err("Native edit outcome uncertain: inspect before retry".into());
                }
                if native(p.CurrentValue())? != expected {
                    return Err("Native edit result not verified: inspect before retry".into());
                }
                return Ok(Some("native_edit"));
            }
            if before.is_empty() {
                native(p.SetValue(&BSTR::from(value)))?;
                if native(p.CurrentValue())? != value {
                    return Err("Text insertion not verified: inspect before retry".into());
                }
                return Ok(Some("uia_value"));
            }
            Ok(None)
        }
    }
    pub(super) fn cursor_point(&self, item: &IUIAutomationElement) -> Option<(i32, i32)> {
        if !self.visible_cursor || !self.cursor.enabled() {
            return None;
        }
        use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::*};
        unsafe {
            if IsWindowVisible(self.hwnd.0) == 0
                || IsIconic(self.hwnd.0) != 0
                || !item.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
            {
                return None;
            }
            let mut p = windows::Win32::Foundation::POINT::default();
            if !item.GetClickablePoint(&mut p).is_ok_and(|v| v.as_bool()) {
                return None;
            }
            let hit = WindowFromPoint(POINT { x: p.x, y: p.y });
            if hit.is_null() || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                return None;
            }
            Some((p.x, p.y))
        }
    }
}
