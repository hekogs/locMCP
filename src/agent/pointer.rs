use super::*;
pub(super) fn observed_point(args: &serde_json::Value, bounds: [i32; 4]) -> Result<(i32, i32)> {
    let origin = match args.get("coordinate_space").map(|v| v.as_str()) {
        None | Some(Some("window")) => (bounds[0], bounds[1]),
        Some(Some("screen")) => (0, 0),
        _ => return Err("Expected window or screen coordinates".into()),
    };
    let coord = |key: &str, base: i32| {
        args[key]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .and_then(|v| base.checked_add(v))
            .ok_or("Invalid point")
    };
    let x = coord("x", origin.0)?;
    let y = coord("y", origin.1)?;
    if x < bounds[0] || x >= bounds[2] || y < bounds[1] || y >= bounds[3] {
        return Err("Point outside observed window".into());
    }
    Ok((x, y))
}

#[test]
fn coordinates_respect_negative_origins_and_window_scope() {
    let bounds = [-50, 20, 50, 120];
    for (x, y, space, ok) in [
        (0, 0, "window", true),
        (-50, 20, "screen", true),
        (50, 20, "screen", false),
        (0, 0, "display", false),
        (0, i32::MAX, "window", false),
    ] {
        let result = observed_point(
            &serde_json::json!({"x":x,"y":y,"coordinate_space":space}),
            bounds,
        );
        assert_eq!(result.ok(), ok.then_some((-50, 20)));
    }
}

impl Session {
    pub(crate) fn click_at(&mut self, args: &serde_json::Value) -> Result<serde_json::Value> {
        let resolve = (|| -> Result<String> {
            if args["reference"].as_str() != Some(self.snapshot_id.as_str())
                || self
                    .captured
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                || self.captured_epoch != crate::agent_bridge::observation_epoch()
            {
                return Err("STALE_REF".into());
            }
            self.verify_window()?;
            let bounds = self
                .snapshot_bounds
                .ok_or("Missing observed window bounds")?;
            if element_bounds(&self.root) != Some(bounds) {
                return Err("WINDOW_MOVED".into());
            }
            let (x, y) = observed_point(args, bounds)?;
            let contains = |b: [i32; 4]| x >= b[0] && x < b[2] && y >= b[1] && y < b[3];
            if !contains(bounds) {
                return Err("Point outside observed window".into());
            }
            let mut candidates: Vec<_> = self
                .refs
                .iter()
                .filter(|(_, e)| e.actions.contains(&"click") && (e.actions.contains(&"invoke") || (e.kind == UIA_CheckBoxControlTypeId.0 && e.actions.contains(&"check")) || (matches!(e.kind, k if k==UIA_RadioButtonControlTypeId.0 || k==UIA_TabItemControlTypeId.0) && e.actions.contains(&"select"))) && e.bounds.is_some_and(contains))
                .collect();
            candidates.sort_by_key(|(_, e)| std::cmp::Reverse(e.depth));
            let (reference, target) = candidates
                .first()
                .ok_or("No observed clickable element at point")?;
            unsafe {
                let walker = self.walker()?;
                let mut ancestry = vec![target.element.clone()];
                for _ in 0..64 {
                    let Some(last) = ancestry.last() else { break };
                    if native(self.ui.CompareElements(last, &self.root))?.as_bool() {
                        break;
                    }
                    ancestry.push(native(walker.GetParentElement(last))?);
                }
                for (_, e) in &candidates {
                    if e.bounds != element_bounds(&e.element)
                        || !e.element.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
                    {
                        return Err("POINT_CHANGED".into());
                    }
                    let mut within = false;
                    for ancestor in &ancestry {
                        if native(self.ui.CompareElements(ancestor, &e.element))?.as_bool() {
                            within = true;
                            break;
                        }
                    }
                    if !within {
                        return Err("POINT_AMBIGUOUS".into());
                    }
                }
            }
            Ok((*reference).clone())
        })();
        let reference = match resolve {
            Ok(r) => r,
            Err(e) if e == "No observed clickable element at point" && self.foreground_input => {
                return self.point_action(args);
            }
            Err(e) => {
                self.refs.clear();
                self.captured = None;
                return Err(e);
            }
        };
        let transport = self.act_with_route(&reference, Action::Click)?;
        Ok(
            serde_json::json!({"ok":true,"transport":transport,"resolved_reference":reference,"next":"Take a fresh snapshot."}),
        )
    }
    pub(super) fn verify_point_element(&self, x: i32, y: i32) -> Result<()> {
        unsafe {
            let mut item = native(
                self.ui
                    .ElementFromPoint(windows::Win32::Foundation::POINT { x, y }),
            )?;
            let walker = self.walker()?;
            for _ in 0..64 {
                if !allowed(&item)
                    || item.CurrentProcessId().ok() != Some(self.pid as i32)
                    || !item.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                {
                    return Err("POINT_UNAPPROVED".into());
                }
                if native(self.ui.CompareElements(&item, &self.root))?.as_bool() {
                    return Ok(());
                }
                item = native(walker.GetParentElement(&item))?;
            }
            Err("POINT_UNAPPROVED".into())
        }
    }

    pub(crate) fn point_action(&mut self, args: &serde_json::Value) -> Result<serde_json::Value> {
        use windows_sys::Win32::{
            Foundation::{POINT, RECT},
            UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
        };
        let fresh = self
            .captured
            .take()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        self.refs.clear();
        if !fresh
            || args["reference"].as_str() != Some(self.snapshot_id.as_str())
            || self.captured_epoch != crate::agent_bridge::observation_epoch()
        {
            return Err("STALE_REF".into());
        }
        if !self.foreground_input {
            return Err("Foreground input not approved".into());
        }
        let bounds = self
            .snapshot_bounds
            .ok_or("Missing observed window bounds")?;
        let (x, y) = observed_point(args, bounds)?;
        let op = args["action"].as_str().ok_or("Missing action")?;
        let delta = if op == "point_wheel" {
            Some(scroll_delta(args)?)
        } else {
            None
        };
        if !matches!(
            op,
            "click_at"
                | "point_click"
                | "point_double_click"
                | "point_right_click"
                | "point_hover"
                | "point_wheel"
        ) {
            return Err("Unsupported point operation".into());
        }
        self.require_foreground_effect()?;
        unsafe {
            let verify_hit = || -> Result<()> {
                self.verify_window()?;
                if GetForegroundWindow() != self.hwnd.0
                    || element_bounds(&self.root) != Some(bounds)
                {
                    return Err("POINT_CHANGED".into());
                }
                let mut r: RECT = std::mem::zeroed();
                if GetWindowRect(self.hwnd.0, &mut r) == 0
                    || x < r.left
                    || x >= r.right
                    || y < r.top
                    || y >= r.bottom
                {
                    return Err("POINT_OUTSIDE_WINDOW".into());
                }
                let h = WindowFromPoint(POINT { x, y });
                if h.is_null() || GetAncestor(h, GA_ROOT) != self.hwnd.0 {
                    return Err("POINT_OCCLUDED".into());
                }
                self.verify_point_element(x, y)
            };
            let user_input = || {
                [
                    VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
                    VK_MBUTTON,
                ]
                .iter()
                .any(|k| GetAsyncKeyState(*k as i32) < 0)
            };
            verify_hit()?;
            if user_input() {
                return Err("USER_INPUT_ACTIVE".into());
            }
            if SetCursorPos(x, y) == 0 {
                return Err("CURSOR_MOVE_FAILED".into());
            }
            verify_hit()?;
            let mut current: POINT = std::mem::zeroed();
            if GetCursorPos(&mut current) == 0 || current.x != x || current.y != y || user_input() {
                return Err("USER_INPUT_ACTIVE".into());
            }
            if op == "point_hover" {
                self.cursor.show(x, y, crate::agent_cursor::Motion::Hover);
                return Ok(
                    serde_json::json!({"ok":true,"transport":"foreground_point","hardware_cursor":true}),
                );
            }
            let mouse = |flags, data| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flags,
                        mouseData: data,
                        ..Default::default()
                    },
                },
            };
            let (inputs, release) = if let Some(delta) = delta {
                (vec![mouse(MOUSEEVENTF_WHEEL, delta as u32)], None)
            } else if op == "point_right_click" {
                (
                    vec![
                        mouse(MOUSEEVENTF_RIGHTDOWN, 0),
                        mouse(MOUSEEVENTF_RIGHTUP, 0),
                    ],
                    Some(MOUSEEVENTF_RIGHTUP),
                )
            } else {
                let mut v = vec![mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)];
                if op == "point_double_click" {
                    v.extend([mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)]);
                }
                (v, Some(MOUSEEVENTF_LEFTUP))
            };
            if GetForegroundWindow() != self.hwnd.0 {
                return Err("TARGET_NOT_FOREGROUND".into());
            }
            let n = SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            if n != inputs.len() as u32 {
                if n > 0
                    && let Some(f) = release
                {
                    let up = mouse(f, 0);
                    let _ = SendInput(1, &up, std::mem::size_of::<INPUT>() as i32);
                }
                return Err("INPUT_INCOMPLETE: verify target before retry".into());
            }
            self.cursor.show(x, y, crate::agent_cursor::Motion::Click);
        }
        Ok(
            serde_json::json!({"ok":true,"transport":"foreground_point","hardware_cursor":true,"next":"Inspect target before another action."}),
        )
    }
}
