use super::*;
#[cfg(windows)]
mod agent_calls;
#[cfg(windows)]
mod browser;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
pub(super) mod extra;
#[cfg(windows)]
mod terminal;
mod workspace;
fn supported_version(v: &str) -> bool {
    matches!(v, "2025-03-26" | "2025-06-18" | "2025-11-25")
}
pub(super) async fn rpc(State(s): State<Arc<Shared>>, request: Request) -> Response {
    let headers = request.headers();
    if headers.get("host").and_then(|v| v.to_str().ok()) != Some(s.host.as_str())
        || headers.contains_key("origin")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
    if auth.and_then(|v| v.strip_prefix("Bearer ")) != Some(s.token.as_str()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !s.active.load(Ordering::Acquire) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if let Some(version) = headers.get("mcp-protocol-version")
        && !version.to_str().ok().is_some_and(supported_version)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(_permit) = s.requests.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    #[cfg(windows)]
    let group = request
        .uri()
        .path()
        .strip_prefix("/mcp/")
        .map(str::to_owned);
    let Json(req) = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        Json::<Value>::from_request(request, &s),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(rejection)) => return rejection.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    if !s.active.load(Ordering::Acquire) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let epoch = s.rpc_epoch.load(Ordering::Acquire);
    let operation = audit_operation(&req);
    let mode = match s.mode.lock() {
        Ok(m) => m.label(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let event = match s.audit.begin(operation, mode) {
        Ok(event) => event,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    #[cfg(windows)]
    let _indicator =
        (req["method"] == "tools/call" && req.get("id").is_some() && req["jsonrpc"] == "2.0")
            .then(|| crate::activity_hud::begin(operation, &req["params"]["arguments"]));
    #[cfg(windows)]
    let response = {
        let mut req = req;
        if req["method"] == "tools/call"
            && let Some(args) = req["params"]["arguments"].as_object_mut()
        {
            args.remove("activity_label");
            args.remove("activity_progress");
        }
        if let Some(scope) = group.as_deref()
            && req.get("id").is_some()
            && req["jsonrpc"] == "2.0"
        {
            if !discovery::GROUPS.contains(&scope) {
                StatusCode::NOT_FOUND.into_response()
            } else if req["method"] == "tools/list" {
                rpc_reply(req["id"].clone(), json!({"tools":discovery::subset(scope)}))
            } else if req["method"] == "tools/call" && !discovery::in_group(operation, scope) {
                value_reply(
                    req["id"].clone(),
                    Err("Tool outside this catalog. Use /mcp or its category endpoint.".into()),
                )
            } else {
                req["_profile"] = json!(scope);
                dispatch_recorded(s.clone(), req, operation).await
            }
        } else {
            if let Some(obj) = req.as_object_mut() {
                obj.remove("_profile");
            }
            dispatch_recorded(s.clone(), req, operation).await
        }
    };
    #[cfg(not(windows))]
    let response = dispatch(s.clone(), req).await;
    let success = response.status().is_success()
        && response
            .extensions()
            .get::<RpcOutcome>()
            .is_some_and(|o| o.0);
    if success && response.status() == StatusCode::OK && epoch & 1 == 0 {
        let _ = s
            .rpc_epoch
            .compare_exchange(epoch, epoch | 1, Ordering::AcqRel, Ordering::Acquire);
    }
    event.finish(success);
    response
}
#[derive(Clone, Copy)]
pub(super) struct RpcOutcome(pub(super) bool);
fn rpc_reply(id: Value, result: Value) -> Response {
    let success = result["isError"] != true;
    let mut response = Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response();
    response.extensions_mut().insert(RpcOutcome(success));
    response
}
pub(super) fn audit_operation(req: &Value) -> &'static str {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    match req["method"].as_str() {
        Some("initialize") => "initialize",
        Some("ping") => "ping",
        Some("tools/list") => "tools/list",
        Some("tools/call") => {
            let names = NAMES.get_or_init(|| {
                catalog()
                    .iter()
                    .filter_map(|v| v["name"].as_str().map(str::to_owned))
                    .collect()
            });
            names
                .iter()
                .find(|n| Some(n.as_str()) == req["params"]["name"].as_str())
                .map(String::as_str)
                .unwrap_or("unknown_tool")
        }
        Some("notifications/initialized") => "notifications/initialized",
        _ => "unknown_method",
    }
}
fn value_reply(id: Value, result: Result<Value, String>) -> Response {
    rpc_reply(
        id,
        match result {
            Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
            Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
        },
    )
}

#[cfg(windows)]
async fn dispatch_recorded(s: Arc<Shared>, mut req: Value, tool: &'static str) -> Response {
    if req["method"] != "tools/call"
        || req.get("id").is_none()
        || req["jsonrpc"] != "2.0"
        || matches!(tool, "agent_trace" | "agent_session")
        || req["params"]["arguments"].get("agent_session_id").is_none()
    {
        return dispatch(s, req).await;
    }
    let id = req["id"].clone();
    let key = req["params"]["arguments"]
        .as_object_mut()
        .and_then(|args| args.remove("agent_session_id"))
        .unwrap_or_default();
    let Some(key) = key.as_str().filter(|s| s.len() == 32) else {
        return value_reply(id, Err("Invalid agent_session_id".into()));
    };
    if !s.mode.lock().is_ok_and(|m| m.can_control()) {
        return value_reply(
            id,
            Err("Full or Unlock required for agent_session_id".into()),
        );
    }
    let mut call = match s.activity.begin(key, tool) {
        Ok(c) => c,
        Err(e) => return value_reply(id, Err(e)),
    };
    let response = dispatch(s, req).await;
    call.success = response.status().is_success()
        && response
            .extensions()
            .get::<RpcOutcome>()
            .is_some_and(|v| v.0);
    response
}

async fn dispatch(s: Arc<Shared>, req: Value) -> Response {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req["method"].as_str().unwrap_or("");
    if req["jsonrpc"] != "2.0" || !req.is_object() {
        return Json(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Invalid request"}}),
        )
        .into_response();
    }
    if req.get("id").is_none() {
        let mut response = StatusCode::ACCEPTED.into_response();
        response.extensions_mut().insert(RpcOutcome(true));
        return response;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_cursor" {
        return agent_calls::cursor(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_session" {
        return agent_calls::session(s, req, id).await;
    }
    if method == "tools/call" && req["params"]["name"] == "skill_manage" {
        return workspace::skill(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" {
        use crate::DesktopPermission::*;
        let name = req["params"]["name"].as_str().unwrap_or_default();
        let args = &req["params"]["arguments"];
        if discovery::common(name) {
            return workspace::general(s, req, id);
        }
        if extra::registered(name) {
            return extra::handle(s.clone(), name, args.clone(), id).await;
        }
        if matches!(
            name,
            "agent_action"
                | "agent_action_batch"
                | "agent_window_action"
                | "agent_app"
                | "agent_surface_open"
        ) && let Err(e) = s.extensions.guard.check()
        {
            return value_reply(id, Err(e));
        }
        let scoped = matches!(name, "agent_action" | "agent_surfaces");
        if scoped
            && args
                .get("scope")
                .is_some_and(|v| v != "window" && v != "desktop")
        {
            return value_reply(id, Err("Expected window or desktop scope".into()));
        }
        if name == "agent_action"
            && args["scope"] != "desktop"
            && (args.get("from_x").is_some() || args.get("from_y").is_some())
        {
            return value_reply(
                id,
                Err("Use explicit desktop scope for cross-window drag".into()),
            );
        }
        let close =
            name == "agent_app" && (args.get("pid").is_some() || args.get("window_id").is_some());
        if close || scoped && args["scope"] == "desktop" {
            let right = match name {
                "agent_action" => Pointer,
                "agent_app" => Close,
                _ => Discover,
            };
            let ticket = s.extras.ticket(right);
            let drag = s.extras.ticket(Drag);
            let args = args.clone();
            let epoch = s.desktop_epoch.load(Ordering::Acquire);
            let result=tokio::task::spawn_blocking(move || ->Result<Value,String>{
                let _guard=crate::agent_bridge::DESKTOP_ACTION.try_lock().map_err(|_|"GUI coordinator busy")?;
                let authorized=||ticket.active() && (!matches!(right,Pointer) || args["action"]!="drag_to" || drag.active())
                    && s.active.load(Ordering::Acquire) && s.mode_desktop.load(Ordering::Acquire)
                    && s.desktop_epoch.load(Ordering::Acquire)==epoch && s.mode.lock().is_ok_and(|m|m.can_control());
                if !authorized(){return Err("Desktop operation is not allowed in the current profile. See policy_status.desktop_permissions.".into())}
                match right{
                    Pointer=>crate::desktop_input::pointer(&args,&s.cursor,authorized),
                    Discover=>{
                        if args.as_object().is_none_or(|o|o.len()!=1){return Err("Desktop surface discovery only accepts scope".into())}
                        let list=crate::desktop_extras::discover()?;
                        if !authorized(){return Err("Desktop discovery revoked".into())}
                        Ok(list)
                    }
                    Close=>{
                        if args["operation"]!="close" || args.as_object().is_none_or(|o|o.len()!=3){
                            return Err("External close requires exactly operation=close, pid and window_id".into())
                        }
                        let key=args["window_id"].as_str().ok_or("Missing window_id")?;
                        let target=s.window_ids.lock().ok().and_then(|ids|ids.lookup(epoch,key))
                            .filter(|t|args["pid"].as_u64()==Some(t.identity.pid as u64))
                            .ok_or("Refresh agent_apps and use matching pid and window_id")?;
                        crate::desktop_extras::external_close(target,authorized)
                    }
                    _=>unreachable!(),
                }
            }).await.unwrap_or_else(|_|Err("Desktop worker unavailable".into()));
            return value_reply(id, result);
        }
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_wait" {
        return agent_calls::wait(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && req["params"]["name"] == "agent_screenshot"
        && req["params"]["arguments"].get("monitor_id").is_some()
    {
        return agent_calls::screenshot(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && matches!(
            req["params"]["name"].as_str(),
            Some(
                "agent_windows"
                    | "agent_apps"
                    | "agent_surface_open"
                    | "agent_open"
                    | "agent_close"
            )
        )
    {
        return desktop::windows(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_sessions" {
        return agent_calls::sessions(s, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && matches!(
            req["params"]["name"].as_str(),
            Some(
                "agent_snapshot"
                    | "agent_surfaces"
                    | "agent_action"
                    | "agent_screenshot"
                    | "agent_ocr"
                    | "agent_find"
                    | "agent_get"
                    | "agent_is"
                    | "agent_window_info"
                    | "agent_monitors"
                    | "agent_trace"
                    | "agent_inspect_batch"
                    | "agent_action_batch"
                    | "agent_window_action"
                    | "agent_clipboard_read"
                    | "agent_clipboard_write"
                    | "agent_clipboard_clear"
            )
        )
    {
        return agent_calls::control(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && matches!(
            req["params"]["name"].as_str(),
            Some(
                "browser_session"
                    | "browser_pages"
                    | "browser_navigate"
                    | "browser_history"
                    | "browser_wait"
                    | "browser_viewport"
                    | "browser_diagnostics"
                    | "browser_download"
                    | "browser_dialog"
                    | "browser_action_batch"
                    | "browser_snapshot"
                    | "browser_action"
                    | "browser_screenshot"
                    | "browser_frames"
                    | "browser_find"
                    | "browser_get"
                    | "browser_is"
                    | "browser_read_text"
                    | "browser_upload_preview"
            )
        )
    {
        return browser::handle(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_desktop_bindings" {
        return desktop::bindings(s, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_desktop_manage" {
        return desktop::manage(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "agent_app" {
        return desktop::app(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && matches!(
            req["params"]["name"].as_str(),
            Some("terminal_elevated_start" | "terminal_elevated_status")
        )
    {
        return terminal::elevated(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "terminal_interact" {
        return terminal::interact(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call"
        && matches!(
            req["params"]["name"].as_str(),
            Some(
                "terminal_start"
                    | "terminal_list"
                    | "terminal_read"
                    | "terminal_input"
                    | "terminal_eof"
                    | "terminal_resize"
                    | "terminal_stop"
                    | "terminal_close"
            )
        )
    {
        return terminal::session(s, req, id).await;
    }
    #[cfg(windows)]
    if method == "tools/call" && req["params"]["name"] == "terminal_run" {
        return terminal::diagnostic(s, req, id).await;
    }
    if method == "tools/call" && req["params"]["name"] == "workspace_search" {
        return workspace::search(s, req, id).await;
    }
    workspace::general(s, req, id)
}
