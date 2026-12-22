use super::*;
impl Session {
    pub(crate) fn drag_window(
        &mut self,
        args: &serde_json::Value,
        active: impl Fn() -> bool,
    ) -> Result<()> {
        use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
        if !self.foreground_input || !self.visible_cursor {
            return Err("Local window-control approval required".into());
        }
        self.refs.clear();
        self.captured = None;
        self.verify_window()?;
        let coord = |k: &str| -> Result<i32> {
            args[k]
                .as_i64()
                .filter(|v| (-32768..=32767).contains(v))
                .map(|v| v as i32)
                .ok_or_else(|| format!("Invalid {k}"))
        };
        let x = coord("x")?;
        let y = coord("y")?;
        unsafe {
            if IsWindowVisible(self.hwnd.0) == 0
                || IsIconic(self.hwnd.0) != 0
                || IsZoomed(self.hwnd.0) != 0
            {
                return Err("Restore approved window before dragging".into());
            }
            let mut rect: RECT = std::mem::zeroed();
            if GetWindowRect(self.hwnd.0, &mut rect) == 0 {
                return Err("Window bounds unavailable".into());
            }
            let start = (rect.left, rect.top);
            let dx = x - start.0;
            let dy = y - start.1;
            if dx.abs() > 8192 || dy.abs() > 8192 {
                return Err("Drag distance exceeds limit".into());
            }
            let grip = (rect.right - rect.left).clamp(40, 120) / 2;
            let visual = self.cursor.enabled();
            if visual {
                self.cursor.show(
                    start.0 + grip,
                    start.1 + 16,
                    crate::agent_cursor::Motion::Drag,
                );
            }
            let steps = if visual { 20 } else { 1 };
            for step in 1..=steps {
                if !active() {
                    self.cursor.hide();
                    return Err("AGENT_REVOKED: window may have moved partially".into());
                }
                self.verify_window()?;
                if IsIconic(self.hwnd.0) != 0 || IsZoomed(self.hwnd.0) != 0 {
                    return Err("Window state changed during drag".into());
                }
                let f = step as f32 / steps as f32;
                let smooth = f * f * (3. - 2. * f);
                let px = start.0 + (dx as f32 * smooth).round() as i32;
                let py = start.1 + (dy as f32 * smooth).round() as i32;
                if SetWindowPos(
                    self.hwnd.0,
                    std::ptr::null_mut(),
                    px,
                    py,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                ) == 0
                {
                    return Err("Window drag request failed; inspect state".into());
                }
                if visual {
                    self.cursor
                        .show(px + grip, py + 16, crate::agent_cursor::Motion::Drag);
                    std::thread::sleep(Duration::from_millis(24));
                }
            }
            if visual {
                self.cursor
                    .show(x + grip, y + 16, crate::agent_cursor::Motion::Click);
            }
        }
        Ok(())
    }
    pub fn window_info(&self) -> Result<serde_json::Value> {
        self.verify_window()?;
        serde_json::to_value(crate::window_control::State::read(self.hwnd.0)?)
            .map_err(|e| e.to_string())
    }

    pub fn window_action(&mut self, operation: &str, args: &serde_json::Value) -> Result<()> {
        let result = self.window_action_report(operation, args, || true)?;
        if result["verified"] != true {
            return Err("Window request delivered but not verified".into());
        }
        Ok(())
    }

    pub(crate) fn window_action_report(
        &mut self,
        operation: &str,
        args: &serde_json::Value,
        active: impl Fn() -> bool,
    ) -> Result<serde_json::Value> {
        use crate::window_control::{Delivery, Operation, Request, State, report};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        if !self.foreground_input {
            return Err("Window control not approved".into());
        }
        let req = Request::parse(operation, args)?;
        let op = req.operation;
        self.verify_window()?;
        let before = State::read(self.hwnd.0)?;
        op.preflight(before, req.headed)?;
        if !active() {
            return Err("AGENT_REVOKED".into());
        }
        let foreground_before = unsafe { GetForegroundWindow() };
        if op.satisfied(before, before) {
            return Ok(report(
                operation,
                op,
                Delivery::AlreadySatisfied,
                Some(before),
                foreground_before,
                Some("already_satisfied"),
            ));
        }

        self.refs.clear();
        self.read_refs.clear();
        self.captured = None;
        self.verify_window()?;
        let current = State::read(self.hwnd.0)?;
        op.preflight(current, req.headed)?;
        if !active() {
            return Err("AGENT_REVOKED".into());
        }
        if matches!(op, Operation::Drag(..)) {
            self.drag_window(args, &active)?;
        } else {
            let hwnd = self.hwnd.0;
            unsafe {
                let delivered = match op {
                    Operation::Focus => SetForegroundWindow(hwnd),
                    Operation::Minimize => ShowWindowAsync(
                        hwnd,
                        if req.headed {
                            SW_MINIMIZE
                        } else {
                            SW_SHOWMINNOACTIVE
                        },
                    ),
                    Operation::Maximize => ShowWindowAsync(hwnd, SW_MAXIMIZE),
                    Operation::Restore => ShowWindowAsync(
                        hwnd,
                        if req.headed {
                            SW_RESTORE
                        } else {
                            SW_SHOWNOACTIVATE
                        },
                    ),
                    Operation::Close => {
                        if GetForegroundWindow() != hwnd {
                            return Err("TARGET_NOT_FOREGROUND".into());
                        }
                        PostMessageW(hwnd, WM_CLOSE, 0, 0)
                    }
                    Operation::Move(..) | Operation::Resize(..) | Operation::Bounds(..) => {
                        let (x, y, w, h, flags) = match op {
                            Operation::Move(x, y) => (x, y, 0, 0, SWP_NOSIZE),
                            Operation::Resize(w, h) => (0, 0, w, h, SWP_NOMOVE),
                            Operation::Bounds(x, y, w, h) => (x, y, w, h, 0),
                            _ => unreachable!(),
                        };
                        SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            x,
                            y,
                            w,
                            h,
                            flags | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                        )
                    }
                    Operation::Drag(..) => unreachable!(),
                };
                if delivered == 0 {
                    return Err("WINDOW_REQUEST_NOT_DELIVERED".into());
                }
            }
        }
        let deadline = Instant::now() + Duration::from_millis(req.verify_ms);
        let mut observed = None;
        loop {
            if !active() {
                return Ok(report(
                    operation,
                    op,
                    Delivery::Unverified,
                    None,
                    foreground_before,
                    Some("access_revoked_after_dispatch"),
                ));
            }
            if op == Operation::Close && unsafe { IsWindow(self.hwnd.0) } == 0 {
                return Ok(report(
                    operation,
                    op,
                    Delivery::Closed,
                    None,
                    foreground_before,
                    None,
                ));
            }
            if !self.window_alive() {
                return Ok(report(
                    operation,
                    op,
                    Delivery::Unverified,
                    None,
                    foreground_before,
                    Some("target_changed_after_dispatch"),
                ));
            }
            if let Ok(state) = State::read(self.hwnd.0) {
                observed = Some(state);
                if op.satisfied(current, state) {
                    let verified = self.verify_window().is_ok();
                    return Ok(report(
                        operation,
                        op,
                        if verified {
                            Delivery::Verified
                        } else {
                            Delivery::Unverified
                        },
                        verified.then_some(state),
                        foreground_before,
                        (!verified).then_some("target_changed_after_dispatch"),
                    ));
                }
            }
            if Instant::now() >= deadline {
                let observed = observed.filter(|_| self.verify_window().is_ok());
                return Ok(report(
                    operation,
                    op,
                    Delivery::Unverified,
                    observed,
                    foreground_before,
                    Some("readback_timeout"),
                ));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
