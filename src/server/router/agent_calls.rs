use super::*;
#[cfg(windows)]
async fn desktop_wait(s: Arc<Shared>, args: &Value) -> Result<Value, String> {
    use crate::agent_wait::{Event, Mode as WaitMode, Wait};
    use std::time::Duration;
    use tokio::time::{Instant, sleep_until, timeout_at};

    let wait = Wait::parse(args)?;
    let _permit = s.window_waits.try_acquire().map_err(|_| "WAIT_BUSY")?;
    let start = Instant::now();
    let deadline = start + wait.timeout();
    let epoch = s.desktop_epoch.load(Ordering::Acquire);
    let allowed = || {
        s.active.load(Ordering::Acquire)
            && s.desktop_epoch.load(Ordering::Acquire) == epoch
            && (!wait.windows() || s.mode_desktop.load(Ordering::Acquire))
            && s.mode.lock().is_ok_and(|m| m.can_control())
    };
    let finish = |matched: bool, known: bool, details: Value| {
        json!({"condition":wait.condition.name(),"matched":matched,
            "status":if matched {"matched"} else {"timeout"},
            "code":if matched {None} else {Some("WAIT_TIMEOUT")},
            "known":known,"elapsed_ms":start.elapsed().as_millis(),"details":details})
    };
    if !allowed() {
        return Err("WAIT_ACCESS_DENIED; Full/Unlock and approved desktop access required".into());
    }
    let selected = if let Some(id) = wait.window_id.as_deref() {
        Some(
            s.window_ids
                .lock()
                .map_err(|_| "Window ID registry unavailable")?
                .known(epoch, id)
                .ok_or("STALE_WINDOW_ID; call agent_windows again")?,
        )
    } else {
        None
    };
    let client = if let Some(session_id) = wait.session_id.as_deref() {
        Some(
            s.agent
                .lock()
                .map_err(|_| "Agent lock unavailable")?
                .get(session_id)
                .filter(|g| g.active())
                .ok_or("WAIT_SESSION_UNAVAILABLE")?
                .client(),
        )
    } else {
        None
    };
    let probe_args = wait.probe_args();
    let mut window_baseline: Option<Vec<crate::desktop::Target>> = None;
    let mut state_baseline: Option<bool> = None;
    let mut last_known = false;
    let mut last_count = None;
    let interval = Duration::from_millis(100);
    loop {
        if !allowed() || client.as_ref().is_some_and(|client| !client.active()) {
            return Err("WAIT_REVOKED".into());
        }
        if Instant::now() >= deadline {
            break;
        }
        if wait.windows() {
            let closed_watch = if wait.event == Some(Event::WindowClosed) {
                window_baseline.clone().unwrap_or_default()
            } else {
                Vec::new()
            };
            let sample = timeout_at(
                deadline,
                tokio::task::spawn_blocking(move || {
                    let _guard = crate::agent_bridge::DESKTOP_ACTION.try_lock().ok()?;
                    let (visible, complete) = crate::desktop::sample_targets();
                    let closed = closed_watch
                        .into_iter()
                        .find(|target| !target.still_exists());
                    Some((visible, closed, complete))
                }),
            )
            .await;
            let (visible, closed, complete) = match sample {
                Err(_) => break,
                Ok(Err(_)) => return Err("Desktop wait worker unavailable".into()),
                Ok(Ok(None)) => {
                    sleep_until((Instant::now() + interval).min(deadline)).await;
                    continue;
                }
                Ok(Ok(Some(sample))) => sample,
            };
            if !allowed() {
                return Err("WAIT_REVOKED".into());
            }
            last_known = true;
            let matches_target = |window: &crate::desktop::Target| {
                if let Some(selected) = &selected {
                    window.identity == selected.identity
                } else {
                    wait.title_matches(&window.info.title)
                }
            };
            if let Some(closed) = closed {
                return Ok(finish(
                    true,
                    true,
                    json!({"event":"window_closed","title":closed.info.title}),
                ));
            }
            let found = match wait.event {
                None => visible
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| matches_target(item))
                    .map(|(i, _)| i)
                    .take(16)
                    .collect::<Vec<_>>(),
                Some(event) => match window_baseline.as_ref() {
                    None => {
                        let baseline = if event == Event::WindowClosed {
                            let tracked = match &selected {
                                Some(target) if !target.still_exists() => {
                                    return Err("WAIT_TARGET_NOT_FOUND".into());
                                }
                                Some(target) => vec![target.clone()],
                                None => visible
                                    .iter()
                                    .filter(|window| matches_target(window))
                                    .cloned()
                                    .collect::<Vec<_>>(),
                            };
                            if tracked.is_empty() {
                                return Err("WAIT_TARGET_NOT_FOUND".into());
                            }
                            tracked
                        } else {
                            visible.clone()
                        };
                        window_baseline = Some(baseline);
                        Vec::new()
                    }
                    Some(baseline) => visible
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| {
                            let previous =
                                baseline.iter().find(|old| old.identity == item.identity);
                            match event {
                                Event::WindowOpened => matches_target(item) && previous.is_none(),
                                Event::WindowTitleChanged => previous.is_some_and(|old| {
                                    old.info.title != item.info.title
                                        && (matches_target(old) || matches_target(item))
                                }),
                                _ => false,
                            }
                        })
                        .map(|(i, _)| i)
                        .take(16)
                        .collect(),
                },
            };
            if wait.condition == WaitMode::Window && wait.expected == Some(false) {
                last_known = complete || !found.is_empty();
                if complete && found.is_empty() {
                    return Ok(finish(true, true, json!({"visible":false,"windows":[]})));
                }
            } else if !found.is_empty() {
                let issued = s
                    .window_ids
                    .lock()
                    .map_err(|_| "Window ID registry unavailable")?
                    .refresh(epoch, visible);
                if !allowed() {
                    return Err("WAIT_REVOKED".into());
                }
                let windows: Vec<_> = found
                    .into_iter()
                    .filter_map(|i| issued.get(i))
                    .map(|(id, info)| json!({"window_id":id,"title":info.title,"class":info.class}))
                    .collect();
                let unique = (windows.len() == 1).then(|| &windows[0]["window_id"]);
                return Ok(finish(
                    true,
                    true,
                    json!({"event":wait.event.map(Event::name),"window_id":unique,"windows":windows}),
                ));
            }
        } else {
            let connection = client.clone().ok_or("WAIT_SESSION_REQUIRED")?;
            let args = probe_args.clone();
            let probe = timeout_at(
                deadline,
                tokio::task::spawn_blocking(move || {
                    connection.call("__agent_wait_probe".into(), args)
                }),
            )
            .await;
            let probe = match probe {
                Err(_) => break,
                Ok(Err(_)) => return Err("Desktop wait worker unavailable".into()),
                Ok(Ok(Err(e)))
                    if matches!(
                        e.as_str(),
                        "GUI coordinator busy; retry with a fresh observation"
                            | "AGENT_BUSY_OR_CLOSED"
                    ) =>
                {
                    sleep_until((Instant::now() + interval).min(deadline)).await;
                    continue;
                }
                Ok(Ok(result)) => result?,
            };
            if !allowed() || client.as_ref().is_some_and(|client| !client.active()) {
                return Err("WAIT_REVOKED".into());
            }
            last_known = probe["known"] == true;
            last_count = probe["count"].as_u64();
            if let Some(event) = wait.event {
                if let Some(state) = probe["state"].as_bool() {
                    let matched = event.matches_transition(state_baseline, state);
                    if matched {
                        return Ok(finish(
                            true,
                            true,
                            json!({"event":event.name(),"state":state}),
                        ));
                    }
                    state_baseline = Some(state);
                }
            } else if probe["matched"] == true {
                return Ok(finish(
                    true,
                    true,
                    json!({"count":last_count,"state":probe["state"]}),
                ));
            }
        }
        sleep_until((Instant::now() + interval).min(deadline)).await;
    }
    if !allowed() || client.as_ref().is_some_and(|client| !client.active()) {
        return Err("WAIT_REVOKED".into());
    }
    let details = if wait.condition == WaitMode::Text {
        json!({"count":last_count})
    } else {
        json!({})
    };
    Ok(finish(false, last_known, details))
}

pub(super) async fn cursor(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let args = &req["params"]["arguments"];
    let result = match s.mode.lock() {
        Ok(mode) if mode.can_control() && s.active.load(Ordering::Acquire) => {
            if args.get("session_id").is_some() {
                Err("Cursor settings apply to this connection. Omit window session_id.".into())
            } else {
                s.cursor.request(args["operation"].as_str().unwrap_or(""))
            }
        }
        _ => Err("Full or Unlock required".into()),
    };
    value_reply(id, result)
}
pub(super) async fn session(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let result = match s.mode.lock() {
        Ok(mode) if mode.can_control() && s.active.load(Ordering::Acquire) => {
            s.activity.manage(&req["params"]["arguments"])
        }
        _ => Err("Full or Unlock required".into()),
    };
    value_reply(id, result)
}
pub(super) async fn wait(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let result = match desktop_wait(s.clone(), &req["params"]["arguments"]).await {
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
pub(super) async fn screenshot(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let args = &req["params"]["arguments"];
    let fail = |reason: &str| {
        rpc_reply(
            id.clone(),
            json!({"isError":true,"content":[{"type":"text","text":reason}]}),
        )
    };
    let Some(monitor) = args["monitor_id"].as_str().filter(|s| !s.is_empty()) else {
        return fail("Invalid monitor_id. Use agent_monitors.");
    };
    if args.get("session_id").is_some() {
        return fail("Choose either monitor_id or a window session_id.");
    }
    let grant = s.extras.monitor.load(Ordering::Acquire);
    let authorized = move |server: &Shared| {
        grant & 1 == 1
            && server.active.load(Ordering::Acquire)
            && server.mode_desktop.load(Ordering::Acquire)
            && server.extras.monitor.load(Ordering::Acquire) == grant
            && server.mode.lock().is_ok_and(|m| m.can_control())
    };
    if !authorized(&s) {
        return fail("Monitor capture requires active Full or Unlock desktop access.");
    }
    let monitor = monitor.to_owned();
    let state = s.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let bmp = {
            let _guard = crate::agent_bridge::DESKTOP_ACTION
                .try_lock()
                .map_err(|_| "GUI coordinator busy")?;
            if !authorized(&state) {
                return Err("Monitor capture revoked".into());
            }
            crate::capture::capture_monitor(&monitor)?
        };
        let png = crate::capture::bmp_to_png(&bmp)?;
        Ok(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png)}))
    })
    .await
    .unwrap_or_else(|_| Err("Capture worker unavailable".into()));
    let image = match result {
        Ok(v) => v,
        Err(e) => return fail(&e),
    };
    if !authorized(&s) {
        return fail("Monitor capture revoked");
    }
    let mut content = vec![image];
    if args["publish"] == true {
        match publish_screenshot(&s, &content[0], "agent_monitor.png") {
            Ok(a) => content.push(json!({"type":"text","text":a.to_string()})),
            Err(e) => return fail(&e),
        }
    }
    if !authorized(&s) {
        return fail("Monitor capture revoked");
    }
    rpc_reply(id, json!({"content":content}))
}
pub(super) async fn sessions(s: Arc<Shared>, id: Value) -> Response {
    let result = if s.active.load(Ordering::Acquire) && s.mode.lock().is_ok_and(|m| m.can_control())
    {
        let entries=s.agent.lock().map(|a|a.iter().filter(|(_,g)|g.active()).map(|(id,g)|json!({"session_id":id,"title":g.title(),"screenshots":g.screenshots(),"foreground_input":g.foreground_input(),"clipboard":g.clipboard()})).collect::<Vec<_>>()).unwrap_or_default();
        json!({"content":[{"type":"text","text":json!({"sessions":entries}).to_string()}]})
    } else {
        json!({"content":[{"type":"text","text":"Full mode required"}],"isError":true})
    };
    rpc_reply(id, result)
}
pub(super) async fn control(s: Arc<Shared>, req: Value, id: Value) -> Response {
    if !s.active.load(Ordering::Acquire) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if req["params"]["name"]
        .as_str()
        .is_some_and(|n| n.starts_with("agent_clipboard_"))
        && !s.mode.lock().is_ok_and(|m| *m == Mode::Unlock)
    {
        return value_reply(
            id,
            Err("Clipboard access not approved: Unlock required".into()),
        );
    }
    let ocr = req["params"]["name"] == "agent_ocr";
    let window_action = req["params"]["name"] == "agent_window_action";
    if window_action
        && req["params"]["arguments"]["operation"] == "close"
        && !s.mode.lock().is_ok_and(|m| *m == Mode::Unlock)
    {
        return value_reply(id, Err("Closing a window through agent_window_action requires Unlock. Use agent_app for an owned application.".into()));
    }
    let ui_read = matches!(
        req["params"]["name"].as_str(),
        Some(
            "agent_snapshot"
                | "agent_find"
                | "agent_get"
                | "agent_is"
                | "agent_surfaces"
                | "agent_action"
                | "agent_action_batch"
        )
    );
    let ocr_session = if ocr {
        match req["params"]["arguments"]["session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            Some(id) => Some(id),
            None => {
                return rpc_reply(
                    id,
                    json!({
                        "content":[{"type":"text","text":"agent_ocr requires an explicit window session_id"}],
                        "isError":true
                    }),
                );
            }
        }
    } else {
        None
    };
    let epoch = s.desktop_epoch.load(Ordering::Acquire);
    let allowed = s.mode.lock().is_ok_and(|m| m.can_control());
    let window_id = if window_action {
        req["params"]["arguments"].get("window_id")
    } else {
        None
    };
    let target = if let Some(value) = window_id {
        let invalid = |message: &str| {
            rpc_reply(
                id.clone(),
                json!({"content":[{"type":"text","text":message}],"isError":true}),
            )
        };
        if !allowed || !s.mode_desktop.load(Ordering::Acquire) {
            return invalid("Full/Unlock desktop access required for window_id");
        }
        if req["params"]["arguments"].get("session_id").is_some() {
            return invalid("Supply window_id or session_id, not both");
        }
        let Some(window_id) = value
            .as_str()
            .filter(|s| s.len() == 34 && s.starts_with("w-"))
        else {
            return invalid("Invalid window_id; use agent_windows");
        };
        let Some(target) = s
            .window_ids
            .lock()
            .ok()
            .and_then(|r| r.lookup(epoch, window_id))
        else {
            return invalid("STALE_WINDOW_ID; call agent_windows again");
        };
        Some((target.identity.handle, target.identity.pid))
    } else {
        None
    };
    let client = if allowed && s.desktop_epoch.load(Ordering::Acquire) == epoch {
        s.agent.lock().ok().and_then(|a| {
            if let Some(target) = target {
                return a
                    .values()
                    .find(|g| g.active() && g.window() == target && g.foreground_input())
                    .map(|g| g.client());
            }
            let requested = &req["params"]["arguments"]["session_id"];
            if let Some(id) = requested.as_str() {
                return a.get(id).filter(|g| g.active()).map(|g| g.client());
            }
            if !requested.is_null() {
                return None;
            }
            let mut active = a.values().filter(|g| g.active());
            let first = active.next()?;
            if active.next().is_some() {
                None
            } else {
                Some(first.client())
            }
        })
    } else {
        None
    };
    let trace = req["params"]["name"] == "agent_trace";
    let args = &req["params"]["arguments"];
    let result = if trace && args.get("agent_session_id").is_some() {
        if !allowed {
            Err("Full or Unlock required".into())
        } else {
            s.activity.trace(args)
        }
    } else if req["params"]["name"] == "agent_monitors"
        && req["params"]["arguments"].get("session_id").is_none()
        && allowed
        && s.mode_desktop.load(Ordering::Acquire)
    {
        crate::monitors::list().and_then(|m| serde_json::to_value(m).map_err(|e| e.to_string()))
    } else if let Some(mut client) = client {
        client.pause = Some(s.extensions.guard.clone());
        if s.mode_desktop.load(Ordering::Acquire) {
            client.shortcuts = Some(s.extras.ticket(crate::DesktopPermission::Shortcuts));
        }
        let name = req["params"]["name"].as_str().unwrap().to_owned();
        let args = req["params"]["arguments"].clone();
        if matches!(name.as_str(), "agent_action" | "agent_action_batch")
            && (name == "agent_action_batch"
                || args.get("expect").is_some()
                || args.get("observe_after").is_some())
        {
            let result =
                crate::agent_feedback::run(&client, name, args, client.screenshots()).await;
            if !client.active() {
                Err("Window session revoked; delivery uncertain".into())
            } else {
                result
            }
        } else {
            match tokio::task::spawn_blocking(move || client.call(name, args)).await {
                Ok(r) => r,
                Err(_) => Err("Agent worker unavailable".into()),
            }
        }
    } else if target.is_some() {
        Err("No approved window-control session for this ID; use agent_open first".into())
    } else {
        Err("Full mode and an approved session required; specify session_id when several are active".into())
    };
    if trace {
        if !s.active.load(Ordering::Acquire)
            || s.desktop_epoch.load(Ordering::Acquire) != epoch
            || !s.mode.lock().is_ok_and(|m| m.can_control())
        {
            return value_reply(id, Err("Trace access revoked".into()));
        }
        if args["operation"] == "export" {
            let export = match result {
                Ok(v) => v,
                Err(e) => return value_reply(id, Err(e)),
            };
            let format = args.get("format").cloned().unwrap_or(json!("json"));
            let output =
                tokio::task::spawn_blocking(move || export_trace(&s, epoch, export, format))
                    .await
                    .unwrap_or_else(|_| Err("Trace export unavailable".into()));
            return value_reply(id, output);
        }
        return value_reply(id, result);
    }
    let result = match result {
        Ok(v) if window_action => {
            let allowed = s.active.load(Ordering::Acquire)
                && s.desktop_epoch.load(Ordering::Acquire) == epoch
                && s.mode.lock().is_ok_and(|m| m.can_control());
            if allowed {
                json!({"content":[{"type":"text","text":v.to_string()}]})
            } else {
                json!({"content":[{"type":"text","text":"Window access revoked; inspect the window before retrying"}],"isError":true})
            }
        }
        Ok(_)
            if ui_read
                && (!s.active.load(Ordering::Acquire)
                    || s.desktop_epoch.load(Ordering::Acquire) != epoch
                    || !s.mode.lock().is_ok_and(|m| m.can_control())) =>
        {
            json!({"content":[{"type":"text","text":"UI observation revoked"}],"isError":true})
        }
        Ok(_)
            if ocr_session.is_some_and(|session| {
                !s.active.load(Ordering::Acquire)
                    || s.desktop_epoch.load(Ordering::Acquire) != epoch
                    || !s.mode.lock().is_ok_and(|m| m.can_control())
                    || !s.agent.lock().is_ok_and(|a| {
                        a.get(session)
                            .is_some_and(|g| g.active() && g.screenshots())
                    })
            }) =>
        {
            json!({"content":[{"type":"text","text":"OCR session revoked"}],"isError":true})
        }
        Ok(mut v)
            if matches!(
                req["params"]["name"].as_str(),
                Some("agent_action" | "agent_action_batch")
            ) && (req["params"]["name"] == "agent_action_batch"
                || req["params"]["arguments"].get("expect").is_some()
                || req["params"]["arguments"].get("observe_after").is_some()) =>
        {
            let image = v.as_object_mut().and_then(|o| o.remove("after_image"));
            let failed = v["complete"] == false
                || v["verified"] == false
                || v.get("snapshot_error").is_some()
                || v.get("screenshot_error").is_some();
            let mut content = vec![json!({"type":"text","text":v.to_string()})];
            content.extend(image);
            json!({"content":content,"isError":failed})
        }
        Ok(v) if req["params"]["name"] == "agent_clipboard_read" && v["type"] == "image" => {
            json!({"content":[v]})
        }
        Ok(v) if req["params"]["name"] == "agent_screenshot" && v["type"] == "image" => {
            if req["params"]["arguments"]["publish"] == true {
                match publish_screenshot(&s, &v, "agent_screenshot.png") {
                    Ok(a) => json!({"content":[v,{"type":"text","text":a.to_string()}]}),
                    Err(e) => {
                        json!({"content":[v,{"type":"text","text":format!("Screenshot captured but artifact publication failed: {e}")}],"isError":true})
                    }
                }
            } else {
                json!({"content":[v]})
            }
        }
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
