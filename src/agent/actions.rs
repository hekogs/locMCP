use super::*;
impl Session {
    pub(crate) fn semantic_batch(
        &mut self,
        steps: &serde_json::Value,
        active: impl Fn() -> bool,
    ) -> Result<serde_json::Value> {
        self.mixed_batch(steps, false, active)
    }
    pub(crate) fn mixed_batch(
        &mut self,
        steps: &serde_json::Value,
        allow_inspection: bool,
        active: impl Fn() -> bool,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        enum Step<'a> {
            Read { state: bool, property: &'a str },
            Act(Action<'a>),
        }
        let steps = steps.as_array().ok_or("Missing steps")?;
        if steps.is_empty() || steps.len() > 5 {
            return Err("Expected 1–5 semantic steps".into());
        }
        let mut planned = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for step in steps {
            let reference = step["reference"].as_str().ok_or("Missing reference")?;
            let op = step["action"].as_str().ok_or("Missing action")?;
            if allow_inspection && matches!(op, "get" | "is") {
                let state = op == "is";
                let property = match step.get("property") {
                    Some(v) => v.as_str().ok_or("Invalid property")?,
                    None if state => "visible",
                    None => "text",
                };
                if (state && !STATE_KEYS.contains(&property))
                    || (!state
                        && !matches!(
                            property,
                            "text"
                                | "value"
                                | "name"
                                | "title"
                                | "role"
                                | "bounds"
                                | "states"
                                | "automation_id"
                        ))
                {
                    return Err("Invalid batch property".into());
                }
                if !self.read_refs.contains_key(reference) {
                    return Err("STALE_REF".into());
                }
                planned.push((reference, Step::Read { state, property }));
                continue;
            }
            if !seen.insert(reference) {
                return Err("Each batch reference must be distinct".into());
            }
            let action = match op {
                "focus" if allow_inspection && self.foreground_input => Action::Focus,
                "invoke" => Action::Invoke,
                "clear" => Action::SetValue(""),
                "toggle" => Action::Toggle,
                "set_value" => {
                    let v = step["value"].as_str().ok_or("Missing value")?;
                    if v.len() > 4096 || v.contains('\0') {
                        return Err("VALUE_TOO_LONG".into());
                    }
                    Action::SetValue(v)
                }
                "check" => Action::Check(step["state"].as_bool().ok_or("Missing state")?),
                "expand" => Action::Expand(step["state"].as_bool().ok_or("Missing state")?),
                "select" => Action::Select,
                "scroll_into_view" => Action::ScrollIntoView,
                "scroll" => Action::Scroll(scroll_delta(step)?),
                "scroll_horizontal" => Action::ScrollHorizontal(scroll_delta(step)?),
                _ => return Err("Only semantic actions are supported in a batch".into()),
            };
            if !self
                .refs
                .get(reference)
                .is_some_and(|e| e.actions.contains(&op))
            {
                return Err("STALE_REF_OR_UNSUPPORTED_ACTION".into());
            }
            planned.push((reference, Step::Act(action)));
        }
        let captured = self.captured.take().ok_or("STALE_REF")?;
        if self.captured_epoch != crate::agent_bridge::observation_epoch() {
            self.refs.clear();
            return Err("STALE_REF".into());
        }
        let mut refs = std::mem::take(&mut self.refs);
        let mut results = Vec::with_capacity(planned.len());
        for (reference, step) in planned {
            if !active() {
                return Ok(
                    json!({"complete":false,"completed":results.len(),"error":"AGENT_REVOKED"}),
                );
            }
            self.captured = Some(captured);
            let outcome = match step {
                Step::Read {
                    state: true,
                    property,
                } => self.is_state(reference, property),
                Step::Read {
                    state: false,
                    property,
                } => self.get_property(reference, property),
                Step::Act(action) => {
                    self.refs.insert(
                        reference.to_owned(),
                        refs.remove(reference).ok_or("STALE_REF")?,
                    );
                    self.act_with_route(reference, action)
                        .map(|route| json!({"ok":true,"transport":route}))
                }
            };
            self.captured = None;
            match outcome {
                Ok(value) => results.push(value),
                Err(e) => {
                    return Ok(
                        json!({"complete":false,"completed":results.len(),"results":results,
                    "error":e,"note":"Failed step outcome may be uncertain. Inspect before retry."}),
                    );
                }
            }
        }
        Ok(
            json!({"complete":true,"completed":results.len(),"results":results,"next":"Take a fresh snapshot."}),
        )
    }
    pub fn act(&mut self, reference: &str, action: Action<'_>) -> Result<()> {
        self.act_with_route(reference, action).map(|_| ())
    }
    pub(crate) fn act_with_route(
        &mut self,
        reference: &str,
        action: Action<'_>,
    ) -> Result<&'static str> {
        let entry = self.refs.remove(reference);
        let destination = match action {
            Action::DragTo(r) => self.refs.remove(r),
            _ => None,
        };
        self.refs.clear();
        let fresh = self
            .captured
            .take()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if !fresh || self.captured_epoch != crate::agent_bridge::observation_epoch() {
            return Err("STALE_REF".into());
        }
        let entry = entry.ok_or("STALE_REF")?;
        self.verify_window()?;
        let item = entry.element;
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(self.hwnd.0) } != 0 {
            return Err("WINDOW_MINIMIZED: restore before interacting".into());
        }
        unsafe {
            if !allowed(&item)
                || item.CurrentProcessId().ok() != Some(self.pid as i32)
                || !item.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                || item.CurrentControlType().ok().map(|v| v.0) != Some(entry.kind)
                || name(&item) != entry.name
            {
                return Err("STALE_REF".into());
            }
            let walker = self.walker()?;
            let mut current = item.clone();
            let mut within = false;
            for _ in 0..64 {
                if native(self.ui.CompareElements(&current, &self.root))?.as_bool() {
                    within = true;
                    break;
                }
                match walker.GetParentElement(&current) {
                    Ok(p) => current = p,
                    Err(_) => break,
                }
            }
            if !within {
                let valid = self.raw_background
                    && entry.native_child.is_some_and(|raw| {
                        let h = raw as windows_sys::Win32::Foundation::HWND;
                        self.valid_child(h)
                            && item.CurrentNativeWindowHandle().ok() == Some(HWND(h))
                            && self.ui.ElementFromHandle(HWND(h)).is_ok_and(|e| {
                                self.ui
                                    .CompareElements(&e, &item)
                                    .is_ok_and(|v| v.as_bool())
                            })
                    });
                if !valid {
                    return Err("STALE_REF".into());
                }
            }
            if let Some(raw) = entry.native_child {
                let h = raw as windows_sys::Win32::Foundation::HWND;
                if !self.valid_child(h)
                    || item.CurrentNativeWindowHandle().ok() != Some(HWND(h))
                    || !self.ui.ElementFromHandle(HWND(h)).is_ok_and(|e| {
                        self.ui
                            .CompareElements(&e, &item)
                            .is_ok_and(|v| v.as_bool())
                    })
                {
                    return Err("STALE_REF".into());
                }
            }
            let required = match action {
                Action::Focus => "focus",
                Action::Invoke => "invoke",
                Action::SetValue(_) => "set_value",
                Action::Check(_) => "check",
                Action::Toggle => "toggle",
                Action::Expand(_) => "expand",
                Action::Select => "select",
                Action::ScrollIntoView => "scroll_into_view",
                Action::Click => "click",
                Action::DoubleClick => "double_click",
                Action::TripleClick => "triple_click",
                Action::RightClick => "right_click",
                Action::Hover => "hover",
                Action::DragTo(_) | Action::DragToPoint(_) => "drag_to",
                Action::Wheel(_) => "wheel",
                Action::Scroll(_) => "scroll",
                Action::ScrollHorizontal(_) => "scroll_horizontal",
                Action::Hotkey(_) => "hotkey",
                Action::TypeText(_) => "type_text",
                Action::PressKey(_) => "press_key",
            };
            if !entry.actions.contains(&required) {
                return Err("UNSUPPORTED_ACTION".into());
            }
            let action = match action {
                Action::Click
                    if entry.kind == UIA_CheckBoxControlTypeId.0
                        && entry.actions.contains(&"check") =>
                {
                    Action::Toggle
                }
                other => other,
            };
            match action {
                Action::Click
                    if (entry.kind == UIA_RadioButtonControlTypeId.0
                        || entry.kind == UIA_TabItemControlTypeId.0)
                        && entry.actions.contains(&"select") =>
                {
                    let p = native(
                        item.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                            UIA_SelectionItemPatternId,
                        ),
                    )?;
                    if !native(p.CurrentIsSelected())?.as_bool() {
                        native(p.Select())?;
                    }
                    if !native(p.CurrentIsSelected())?.as_bool() {
                        return Err("SELECTION_NOT_VERIFIED: inspect before retry".into());
                    }
                    return Ok("uia_selection");
                }
                Action::Click if entry.actions.contains(&"invoke") => {
                    self.invoke_visual(&item)?;
                    return Ok("uia_invoke");
                }
                Action::Wheel(delta) => {
                    valid_delta(delta)?;
                    if let Some(p) = self.scroll_container(&item, false)? {
                        self.scroll_pattern(&p, delta, false)?;
                        return Ok("uia_scroll");
                    }
                }
                Action::Scroll(delta) | Action::ScrollHorizontal(delta) => {
                    let horizontal = matches!(action, Action::ScrollHorizontal(_));
                    let p = self
                        .scroll_container(&item, horizontal)?
                        .ok_or("No supported scroll container")?;
                    self.scroll_pattern(&p, delta, horizontal)?;
                    return Ok("uia_scroll");
                }
                Action::TypeText(value) => {
                    if let Some(route) = self.background_type(&item, value)? {
                        return Ok(route);
                    }
                }
                _ => {}
            }
            let route = match action {
                Action::Focus => {
                    self.require_foreground_effect()?;
                    if !item.CurrentIsKeyboardFocusable().is_ok_and(|v| v.as_bool())
                        || !item.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
                        || !allowed(&item)
                    {
                        return Err("NOT_FOCUSABLE".into());
                    }
                    native(item.SetFocus())?;
                    self.verify_window()?;
                    let focused = native(self.ui.GetFocusedElement())?;
                    if windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
                        != self.hwnd.0
                        || !allowed(&focused)
                        || !native(self.ui.CompareElements(&focused, &item))?.as_bool()
                    {
                        return Err("FOCUS_NOT_VERIFIED: inspect before retry".into());
                    }
                    "uia_focus"
                }
                Action::DragTo(_) => {
                    self.drag(&item, Some(destination.ok_or("STALE_DESTINATION")?), None)?;
                    "foreground_input"
                }
                Action::DragToPoint(args) => {
                    self.drag(&item, None, Some(args))?;
                    "foreground_input"
                }
                Action::Click
                | Action::DoubleClick
                | Action::TripleClick
                | Action::RightClick
                | Action::Hover
                | Action::Wheel(_)
                | Action::Hotkey(_)
                | Action::TypeText(_)
                | Action::PressKey(_) => {
                    self.physical(&item, action)?;
                    "foreground_input"
                }
                Action::Invoke => {
                    self.invoke_visual(&item)?;
                    "uia_invoke"
                }
                Action::SetValue(value) => {
                    if value.len() > 4096 || value.contains('\0') {
                        return Err("VALUE_TOO_LONG_OR_INVALID".into());
                    }
                    let p = native(
                        item.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId),
                    )?;
                    if native(p.CurrentIsReadOnly())?.as_bool() {
                        return Err("READ_ONLY".into());
                    }
                    native(p.SetValue(&BSTR::from(value)))?;
                    if native(p.CurrentValue())? != value {
                        return Err("VALUE_NOT_VERIFIED: inspect before retry".into());
                    }
                    "uia_value"
                }
                Action::Toggle => {
                    let p = native(
                        item.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId),
                    )?;
                    let before = native(p.CurrentToggleState())?;
                    native(p.Toggle())?;
                    if native(p.CurrentToggleState())? == before {
                        return Err("CHECK_NOT_VERIFIED: inspect before retry".into());
                    }
                    "uia_toggle"
                }
                Action::Check(desired) => {
                    let p = native(
                        item.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId),
                    )?;
                    let state = native(p.CurrentToggleState())?;
                    if state == ToggleState_Indeterminate {
                        return Err("INDETERMINATE".into());
                    }
                    if (state == ToggleState_On) != desired {
                        native(p.Toggle())?;
                        if native(p.CurrentToggleState())?
                            != if desired {
                                ToggleState_On
                            } else {
                                ToggleState_Off
                            }
                        {
                            return Err("CHECK_NOT_VERIFIED: inspect before retry".into());
                        }
                    }
                    "uia_toggle"
                }
                Action::Expand(desired) => {
                    let p = native(
                        item.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        ),
                    )?;
                    let state = native(p.CurrentExpandCollapseState())?;
                    if desired && state != ExpandCollapseState_Expanded {
                        if entry.kind == UIA_ComboBoxControlTypeId.0
                            || entry.kind == UIA_MenuItemControlTypeId.0
                        {
                            self.require_foreground_effect()?;
                        }
                        native(p.Expand())?;
                    } else if !desired && state != ExpandCollapseState_Collapsed {
                        native(p.Collapse())?;
                    }
                    "uia_expand"
                }
                Action::Select => {
                    native(
                        native(
                            item.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                                UIA_SelectionItemPatternId,
                            ),
                        )?
                        .Select(),
                    )?;
                    "uia_selection"
                }
                Action::ScrollIntoView => {
                    if entry.kind == UIA_TreeItemControlTypeId.0 {
                        self.require_foreground_effect()?;
                    }
                    native(
                        native(item.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(
                            UIA_ScrollItemPatternId,
                        ))?
                        .ScrollIntoView(),
                    )?;
                    "uia_scroll_item"
                }
                Action::Scroll(_) | Action::ScrollHorizontal(_) => unreachable!(),
            };
            Ok(route)
        }
    }
}
