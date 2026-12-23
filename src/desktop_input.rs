use crate::{
    agent_cursor::{Control, Motion},
    desktop_extras::{Ticket, application},
};
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
type Result<T> = std::result::Result<T, String>;

pub(crate) fn chord(value: &str, hotkey: bool) -> Result<Vec<u16>> {
    if value.len() > 48 || !value.is_ascii() {
        return Err("Invalid shortcut".into());
    }
    let normalized = value.to_ascii_uppercase();
    let mut parts = normalized.split('+');
    let key = parts.next_back().unwrap_or_default();
    let mut keys = Vec::with_capacity(5);
    for part in parts {
        let vk = match part {
            "CTRL" => VK_CONTROL,
            "SHIFT" => VK_SHIFT,
            "ALT" => VK_MENU,
            "WIN" => return Err("Windows shortcuts are not window-scoped".into()),
            _ => return Err("Expected Ctrl, Shift or Alt".into()),
        };
        if keys.contains(&vk) {
            return Err("Duplicate modifier".into());
        }
        keys.push(vk);
    }
    if hotkey == keys.is_empty() {
        return Err("Use hotkey for a chord or press_key for a single key".into());
    }
    let vk = match key {
        "ENTER" => VK_RETURN,
        "TAB" => VK_TAB,
        "ESCAPE" => VK_ESCAPE,
        "BACKSPACE" => VK_BACK,
        "DELETE" => VK_DELETE,
        "INSERT" => VK_INSERT,
        "SPACE" => VK_SPACE,
        "PAGEUP" => VK_PRIOR,
        "PAGEDOWN" => VK_NEXT,
        "LEFT" => VK_LEFT,
        "RIGHT" => VK_RIGHT,
        "UP" => VK_UP,
        "DOWN" => VK_DOWN,
        "HOME" => VK_HOME,
        "END" => VK_END,
        s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => s.as_bytes()[0] as u16,
        s if s.starts_with('F') && !s.starts_with("F0") => {
            VK_F1
                + s[1..]
                    .parse::<u16>()
                    .ok()
                    .filter(|n| (1..=24).contains(n))
                    .ok_or("Expected F1 through F24")?
                - 1
        }
        _ => return Err("Unsupported key".into()),
    };
    let alt = keys.contains(&VK_MENU);
    let ctrl = keys.contains(&VK_CONTROL);
    if (alt && matches!(vk, VK_TAB | VK_ESCAPE | VK_F4 | VK_SPACE))
        || (ctrl && vk == VK_ESCAPE)
        || (alt && ctrl && vk == VK_DELETE)
    {
        return Err("Windows shortcuts are not window-scoped".into());
    }
    keys.push(vk);
    Ok(keys)
}
fn point(args: &Value, x: &str, y: &str) -> Result<POINT> {
    let number = |k: &str| {
        args[k]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or("Missing or invalid screen coordinate")
    };
    let p = POINT {
        x: number(x)?,
        y: number(y)?,
    };
    if unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONULL) }.is_null() {
        return Err("Point is not on a display".into());
    }
    Ok(p)
}
fn hit(p: POINT) -> Result<(HWND, u32)> {
    unsafe {
        let hwnd = GetAncestor(WindowFromPoint(p), GA_ROOT);
        let mut pid = 0;
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid == 0
            || pid == std::process::id()
            || IsWindowVisible(hwnd) == 0
        {
            return Err("No eligible desktop target".into());
        }
        Ok((hwnd, pid))
    }
}
fn target(p: POINT) -> Result<(HWND, u32)> {
    let t = hit(p)?;
    let app = application(t.1)
        .ok_or("Cannot identify target")?
        .to_ascii_lowercase();
    if matches!(
        app.as_str(),
        "locmcp.exe" | "logonui.exe" | "consent.exe" | "credentialuibroker.exe" | "winlogon.exe"
    ) {
        return Err("Protected target".into());
    }
    crate::agent::desktop_hit_check(p.x, p.y)?;
    if hit(p)? != t {
        return Err("Target changed".into());
    }
    Ok(t)
}
use crate::physical_input::{check as mouse_ready, send as inject};
mod events;
pub(crate) use events::{pointer, send_keys};
#[cfg(test)]
#[path = "desktop_input/simulation.rs"]
mod simulation;

#[test]
fn extended_chords() {
    for f in 1..=24 {
        assert_eq!(chord(&format!("F{f}"), false).unwrap(), [VK_F1 + f - 1]);
    }
    assert_eq!(
        chord("Ctrl+Alt+Shift+F24", true).unwrap(),
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_F24]
    );
    for bad in [
        "Alt+",
        "Ctrl+F25",
        "Ctrl+Ctrl+X",
        "Ctrl+Alt+Delete",
        "Win+R",
        "Alt+Tab",
        "Alt+Escape",
        "Alt+F4",
        "Alt+Space",
        "Ctrl+Escape",
        "Ctrl+Shift+Escape",
        "Win+F0",
        "F2",
        "Shift++",
        "Ctrl+Ä",
    ] {
        assert!(chord(bad, true).is_err(), "{bad}");
    }
}
