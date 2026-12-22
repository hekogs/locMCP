use super::*;
pub(crate) fn send_keys(keys: &[u16], ticket: &Ticket, hwnd: HWND) -> Result<()> {
    let event = |&vk: &u16, up: bool| {
        let ext = matches!(
            vk,
            VK_LEFT
                | VK_RIGHT
                | VK_UP
                | VK_DOWN
                | VK_HOME
                | VK_END
                | VK_DELETE
                | VK_INSERT
                | VK_PRIOR
                | VK_NEXT
                | VK_LWIN
        );
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: if ext { KEYEVENTF_EXTENDEDKEY } else { 0 }
                        | if up { KEYEVENTF_KEYUP } else { 0 },
                    ..Default::default()
                },
            },
        }
    };
    let input: Vec<_> = keys
        .iter()
        .map(|v| event(v, false))
        .chain(keys.iter().rev().map(|v| event(v, true)))
        .collect();
    let size = size_of::<INPUT>() as i32;
    idle(false)?;
    unsafe {
        if !ticket.active() || GetForegroundWindow() != hwnd {
            return Err("Shortcut permission or focus changed".into());
        }
        let n = SendInput(input.len() as u32, input.as_ptr(), size) as usize;
        if n != input.len() {
            let held = n.min(input.len() - n);
            if held > 0 {
                SendInput(held as u32, input[input.len() - held..].as_ptr(), size);
            }
            return Err("Incomplete shortcut. Verify the target before retrying.".into());
        }
    }
    Ok(())
}
fn idle(dragging: bool) -> Result<()> {
    if (1..=254)
        .any(|k| !(dragging && k == VK_LBUTTON as i32) && unsafe { GetAsyncKeyState(k) } < 0)
    {
        return Err("USER_INPUT_ACTIVE".into());
    }
    Ok(())
}
fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn deliver(input: &[INPUT]) -> usize {
    unsafe {
        SendInput(
            input.len() as u32,
            input.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}
fn at(p: POINT) -> bool {
    let mut current = POINT::default();
    unsafe { GetCursorPos(&mut current) != 0 && current.x == p.x && current.y == p.y }
}
fn position(p: POINT) -> Result<()> {
    if unsafe { SetCursorPos(p.x, p.y) } == 0 || !at(p) {
        return Err("Cursor position changed".into());
    }
    Ok(())
}
struct DragGuard(bool);
impl Drop for DragGuard {
    fn drop(&mut self) {
        if self.0 {
            let esc = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_ESCAPE,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            let up = mouse(MOUSEEVENTF_LEFTUP, 0);
            let n = deliver(&[esc(0), esc(KEYEVENTF_KEYUP), up]);
            if n == 1 {
                deliver(&[esc(KEYEVENTF_KEYUP)]);
            }
            if n < 3 {
                deliver(&[up]);
            }
        }
    }
}
fn drag(
    from: POINT,
    to: POINT,
    dest: (HWND, u32),
    cursor: &Control,
    active: &impl Fn() -> bool,
) -> Result<()> {
    if deliver(&[mouse(MOUSEEVENTF_LEFTDOWN, 0)]) != 1 {
        return Err("Mouse down failed".into());
    }
    let mut guard = DragGuard(true);
    let mut prev = from;
    const STEPS: i64 = 24;
    for i in 1..=STEPS {
        std::thread::sleep(std::time::Duration::from_millis(12));
        idle(true)?;
        if !active()
            || !at(prev)
            || hit(to)? != dest
            || unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0
        {
            return Err("Drag interrupted. Inspect both windows.".into());
        }
        let lerp = |a: i32, b: i32| (a as i64 + (b as i64 - a as i64) * i / STEPS) as i32;
        let p = POINT {
            x: lerp(from.x, to.x),
            y: lerp(from.y, to.y),
        };
        position(p)?;
        cursor.show(p.x, p.y, Motion::Drag);
        prev = p;
    }
    if hit(to)? != dest || !at(to) || !active() || deliver(&[mouse(MOUSEEVENTF_LEFTUP, 0)]) != 1 {
        return Err("Drop unconfirmed. Check both windows.".into());
    }
    guard.0 = false;
    Ok(())
}
pub(crate) fn pointer(args: &Value, cursor: &Control, active: impl Fn() -> bool) -> Result<Value> {
    let action = args["action"].as_str().ok_or("Missing action")?;
    if args["coordinate_space"] != "screen"
        || args.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "scope"
                    | "action"
                    | "x"
                    | "y"
                    | "from_x"
                    | "from_y"
                    | "delta"
                    | "coordinate_space"
                    | "agent_session_id"
            )
        })
    {
        return Err("Use screen coordinates without a window reference or session".into());
    }
    let end = point(args, "x", "y")?;
    let start = if action == "drag_to" {
        point(args, "from_x", "from_y")?
    } else {
        end
    };
    if action != "drag_to" && (args.get("from_x").is_some() || args.get("from_y").is_some())
        || action != "point_wheel" && args.get("delta").is_some()
    {
        return Err("Unexpected pointer arguments".into());
    }
    let mut input = Vec::new();
    let right = action == "point_right_click";
    let up = mouse(
        if right {
            MOUSEEVENTF_RIGHTUP
        } else {
            MOUSEEVENTF_LEFTUP
        },
        0,
    );
    match action {
        "point_click" | "click_at" | "point_right_click" | "point_double_click" => {
            let down = mouse(
                if right {
                    MOUSEEVENTF_RIGHTDOWN
                } else {
                    MOUSEEVENTF_LEFTDOWN
                },
                0,
            );
            input.extend([down, up]);
            if action == "point_double_click" {
                input.extend([down, up]);
            }
        }
        "point_wheel" => input.push(mouse(MOUSEEVENTF_WHEEL, crate::agent::scroll_delta(args)?)),
        "point_hover" | "drag_to" => {}
        _ => return Err("Unsupported desktop pointer action".into()),
    }
    idle(false)?;
    let source = target(start)?;
    let dest = if action == "drag_to" {
        target(end)?
    } else {
        source
    };
    idle(false)?;
    if !active() || hit(start)? != source {
        return Err("Desktop target or permission changed".into());
    }
    let _invalid = crate::agent_bridge::InvalidateOnDrop(true);
    position(start)?;
    idle(false)?;
    if !active() || hit(start)? != source || hit(end)? != dest || !at(start) {
        return Err("Desktop target or permission changed".into());
    }
    if action == "drag_to" {
        drag(start, end, dest, cursor, &active)?;
    } else if !input.is_empty() {
        let sent = deliver(&input);
        if sent != input.len() {
            if sent % 2 == 1 {
                deliver(&[up]);
            }
            return Err("Incomplete mouse input. Inspect before retrying.".into());
        }
    }
    cursor.show(
        end.x,
        end.y,
        if action == "point_hover" {
            Motion::Hover
        } else {
            Motion::Click
        },
    );
    Ok(
        json!({"scope":"desktop","action":action,"delivered":true,"x":end.x,"y":end.y,
        "next":"Inspect the desktop to verify the result before another action."}),
    )
}
