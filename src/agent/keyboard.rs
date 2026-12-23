use super::*;
fn keyboard_key(value: &str, shortcut: bool) -> Result<(Option<u16>, u16, u32)> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let (modifier, key) = match value.split_once('+') {
        None if !shortcut => (None, value),
        Some(("Ctrl", key)) if shortcut => (Some(VK_CONTROL), key),
        Some(("Shift", key)) if shortcut => (Some(VK_SHIFT), key),
        _ => return Err("Unsupported key combination".into()),
    };
    let vk = match key {
        "Left" => VK_LEFT,
        "Right" => VK_RIGHT,
        "Home" => VK_HOME,
        "End" => VK_END,
        "A" | "Z" | "Y" | "F" | "S" | "H" | "B" | "I" | "U" if modifier == Some(VK_CONTROL) => {
            u16::from(key.as_bytes()[0])
        }
        _ if modifier == Some(VK_CONTROL) => return Err("Unsupported app shortcut".into()),
        "Up" => VK_UP,
        "Down" => VK_DOWN,
        "Tab" => VK_TAB,
        "PageUp" => VK_PRIOR,
        "PageDown" => VK_NEXT,
        _ if shortcut => return Err("Unsupported app shortcut".into()),
        "Enter" => VK_RETURN,
        "Escape" => VK_ESCAPE,
        "Space" => VK_SPACE,
        "Backspace" => VK_BACK,
        "Delete" => VK_DELETE,
        "F2" => VK_F2,
        "F3" => VK_F3,
        _ => return Err("Unsupported key".into()),
    };
    let extended = matches!(
        vk,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_DELETE | VK_PRIOR | VK_NEXT
    );
    Ok((
        modifier,
        vk,
        if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
    ))
}
#[test]
fn shortcut_scope_and_legacy_keys() {
    for key in [
        "Ctrl+A",
        "Ctrl+S",
        "Ctrl+Right",
        "Shift+Tab",
        "Shift+PageUp",
    ] {
        assert!(keyboard_key(key, true).is_ok());
    }
    for key in ["Space", "PageDown", "F2", "Tab", "Enter", "Left"] {
        assert!(keyboard_key(key, false).is_ok());
    }
    for key in [
        "Ctrl+C",
        "Ctrl+V",
        "Ctrl+Alt+Delete",
        "Win+R",
        "Alt+F4",
        "Shift+Delete",
    ] {
        assert!(keyboard_key(key, true).is_err());
        assert!(keyboard_key(key, false).is_err());
    }
}
impl Session {
    pub(super) fn physical(&self, item: &IUIAutomationElement, action: Action<'_>) -> Result<()> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::{
                GA_ROOT, GetAncestor, GetForegroundWindow, SetCursorPos, WindowFromPoint,
            },
        };
        if !self.foreground_input {
            return Err("Foreground input not approved".into());
        }
        let keyboard = match action {
            Action::Hotkey(value) | Action::PressKey(value) => {
                let shortcut = matches!(action, Action::Hotkey(_));
                match keyboard_key(value, shortcut) {
                    Ok(key) => Some((key, None)),
                    Err(_) if self.shortcuts.as_ref().is_some_and(|t| t.active()) => Some((
                        (None, 0, 0),
                        Some(crate::desktop_input::chord(value, shortcut)?),
                    )),
                    Err(_) => return Err("Unsupported key or extended shortcuts disabled".into()),
                }
            }
            _ => None,
        };
        unsafe {
            self.require_foreground_effect()?;
            for k in [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
            ] {
                if GetAsyncKeyState(k as i32) < 0 {
                    return Err("USER_INPUT_ACTIVE".into());
                }
            }
            let send = |inputs: &[INPUT]| -> Result<()> {
                if GetForegroundWindow() != self.hwnd.0 {
                    return Err("TARGET_NOT_FOREGROUND".into());
                }
                if inputs.iter().any(|e| e.r#type == INPUT_MOUSE) {
                    crate::physical_input::check()?;
                }
                if crate::physical_input::send(inputs) != inputs.len() {
                    return Err("INPUT_INCOMPLETE: verify target state before retry".into());
                }
                Ok(())
            };
            let key = |vk: u16, scan: u16, flags: u32| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            match action {
                Action::Click
                | Action::DoubleClick
                | Action::TripleClick
                | Action::RightClick
                | Action::Hover
                | Action::Wheel(_) => {
                    let mut pt = windows::Win32::Foundation::POINT::default();
                    if !native(item.GetClickablePoint(&mut pt))?.as_bool() {
                        return Err("NO_CLICKABLE_POINT".into());
                    }
                    let actual = native(self.ui.ElementFromPoint(pt))?;
                    if !allowed(&actual)
                        || !native(self.ui.CompareElements(&actual, item))?.as_bool()
                    {
                        return Err("POINT_CHANGED".into());
                    }
                    let hit = WindowFromPoint(POINT { x: pt.x, y: pt.y });
                    if hit.is_null() || GetAncestor(hit, GA_ROOT) != self.hwnd.0 {
                        return Err("POINT_OCCLUDED".into());
                    }
                    crate::physical_input::check()?;
                    if SetCursorPos(pt.x, pt.y) == 0 {
                        return Err("CURSOR_MOVE_FAILED".into());
                    }
                    let mouse = |flags| INPUT {
                        r#type: INPUT_MOUSE,
                        Anonymous: INPUT_0 {
                            mi: MOUSEINPUT {
                                dwFlags: flags,
                                ..Default::default()
                            },
                        },
                    };
                    match action {
                        Action::Hover => Ok(()),
                        Action::Wheel(delta) => {
                            if delta == 0 || !(-600..=600).contains(&delta) || delta % 120 != 0 {
                                return Err(
                                    "Wheel delta must be a nonzero multiple of 120, at most 600"
                                        .into(),
                                );
                            }
                            let focused = native(self.ui.GetFocusedElement())?;
                            if !allowed(&focused)
                                || focused.CurrentProcessId().ok() != Some(self.pid as i32)
                            {
                                return Err("FOCUS_CHANGED".into());
                            }
                            send(&[INPUT {
                                r#type: INPUT_MOUSE,
                                Anonymous: INPUT_0 {
                                    mi: MOUSEINPUT {
                                        dwFlags: MOUSEEVENTF_WHEEL,
                                        mouseData: delta as u32,
                                        ..Default::default()
                                    },
                                },
                            }])
                        }
                        Action::RightClick => {
                            send(&[mouse(MOUSEEVENTF_RIGHTDOWN), mouse(MOUSEEVENTF_RIGHTUP)])
                        }
                        _ => {
                            let n = match action {
                                Action::DoubleClick => 2,
                                Action::TripleClick => 3,
                                _ => 1,
                            };
                            let mut inputs = Vec::with_capacity(n * 2);
                            for _ in 0..n {
                                inputs.extend([
                                    mouse(MOUSEEVENTF_LEFTDOWN),
                                    mouse(MOUSEEVENTF_LEFTUP),
                                ]);
                            }
                            send(&inputs)
                        }
                    }
                }
                Action::TypeText(value) => {
                    if value.is_empty() || value.len() > 1024 || value.chars().any(char::is_control)
                    {
                        return Err("Expected 1–1024 bytes of printable text".into());
                    }
                    let focused = native(self.ui.GetFocusedElement())?;
                    if !allowed(&focused)
                        || !native(self.ui.CompareElements(&focused, item))?.as_bool()
                    {
                        return Err("FOCUS_CHANGED".into());
                    }
                    let generation = crate::physical_input::generation();
                    for unit in value.encode_utf16() {
                        if generation != crate::physical_input::generation() {
                            return Err("INPUT_CANCELLED: text may be partial".into());
                        }
                        let focused = native(self.ui.GetFocusedElement())?;
                        if !allowed(&focused)
                            || !native(self.ui.CompareElements(&focused, item))?.as_bool()
                        {
                            return Err("FOCUS_CHANGED: text may be partial".into());
                        }
                        send(&[
                            key(0, unit, KEYEVENTF_UNICODE),
                            key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                        ])?;
                    }
                    Ok(())
                }
                Action::Hotkey(_) | Action::PressKey(_) => {
                    let focused = native(self.ui.GetFocusedElement())?;
                    if !allowed(&focused)
                        || !native(self.ui.CompareElements(&focused, item))?.as_bool()
                    {
                        return Err("FOCUS_CHANGED".into());
                    }
                    let ((modifier, vk, flags), extended) = keyboard.ok_or("Missing key")?;
                    if let Some(keys) = extended {
                        return crate::desktop_input::send_keys(
                            &keys,
                            self.shortcuts.as_ref().ok_or("Missing grant")?,
                            self.hwnd.0,
                        );
                    }
                    let down = key(vk, 0, flags);
                    let up = key(vk, 0, flags | KEYEVENTF_KEYUP);
                    match modifier {
                        Some(m) => send(&[key(m, 0, 0), down, up, key(m, 0, KEYEVENTF_KEYUP)]),
                        None => send(&[down, up]),
                    }
                }
                _ => Err("Unsupported physical action".into()),
            }
        }
    }
}
