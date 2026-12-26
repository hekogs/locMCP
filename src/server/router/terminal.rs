use super::*;
#[cfg(windows)]
async fn terminal_interact(s: Arc<Shared>, args: Value) -> Result<Value, String> {
    use tokio::time::{Duration, Instant, sleep_until, timeout_at};
    let prompt = args
        .get("wait_for_prompt")
        .map(|v| {
            v.as_str()
                .filter(|p| !p.is_empty() && p.chars().count() <= 256 && !p.contains('\0'))
                .ok_or("Invalid wait_for_prompt")
        })
        .transpose()?;
    let timeout = args
        .get("timeout_ms")
        .map(|v| {
            v.as_u64()
                .filter(|n| (100..=30_000).contains(n))
                .ok_or("Invalid timeout_ms")
        })
        .transpose()?
        .unwrap_or(3000);
    if args.get("newline").is_some_and(|n| !n.is_boolean()) {
        return Err("Invalid newline".into());
    }
    let request = |op: &'static str, params: Value| {
        let state = s.clone();
        tokio::task::spawn_blocking(move || {
            if !state.active.load(Ordering::Acquire) {
                return Err("Server stopped".into());
            }
            state.terminals.call(op, params)
        })
    };
    let queued = request("terminal_interact", args.clone())
        .await
        .map_err(|_| "Input delivery unknown; inspect before retry")??;
    let offset = &queued["input_offset"];
    let read = json!({"session_id":args["session_id"],"room_key":args["room_key"],"offset":offset});
    let deadline = Instant::now() + Duration::from_millis(timeout);
    let mut result = json!({"next_offset":offset,"output":""});
    let status = loop {
        if Instant::now() >= deadline {
            break "timeout";
        }
        let current = match timeout_at(deadline, request("terminal_read", read.clone())).await {
            Ok(Ok(Ok(v))) => v,
            Err(_) => break "timeout",
            _ => {
                return Err(
                    "Input queued; subsequent read unavailable. Do not resend input.".into(),
                );
            }
        };
        result = current;
        if result["gap"] == true {
            break "gap";
        }
        let output = result["output"].as_str().unwrap_or("");
        if let Some(p) = prompt {
            if output.contains(p) {
                break "prompt";
            }
        } else if !output.is_empty() {
            break "output";
        }
        if result["next_offset"] != result["total_bytes"] {
            break "limit";
        }
        if result["eof"] == true {
            break "eof";
        }
        sleep_until((Instant::now() + Duration::from_millis(50)).min(deadline)).await;
    };
    if !s.active.load(Ordering::Acquire) || !s.mode.lock().is_ok_and(|m| m.can_control()) {
        return Err("Terminal access revoked after input was queued".into());
    }
    result["queued"] = json!(true);
    result["input_offset"] = offset.clone();
    result["status"] = json!(status);
    result["matched"] = json!(matches!(status, "prompt" | "output"));
    Ok(result)
}

pub(super) async fn elevated(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let state = s.clone();
    let name = req["params"]["name"].as_str().unwrap().to_owned();
    let args = req["params"]["arguments"].clone();
    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let authorized = || {
            state.active.load(Ordering::Acquire)
                && state.mode_desktop.load(Ordering::Acquire)
                && state.mode.lock().is_ok_and(|m| *m == Mode::Unlock)
        };
        if !authorized() {
            return Err("Unlock required".into());
        }
        let epoch = state.desktop_epoch.load(Ordering::Acquire);
        let mut broker = state
            .elevation
            .try_lock()
            .map_err(|_| "Elevation launch busy")?;
        if name == "terminal_elevated_status" {
            return broker.status(args["request_id"].as_str().ok_or("Missing request_id")?);
        }
        broker.start(
            state.workspace.root(),
            args["command"].as_str().ok_or("Missing command")?,
            || authorized() && state.desktop_epoch.load(Ordering::Acquire) == epoch,
        )
    })
    .await
    .unwrap_or_else(|_| Err("Elevation worker unavailable".into()));
    let result = match result {
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
pub(super) async fn interact(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let result = match terminal_interact(s, req["params"]["arguments"].clone()).await {
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"isError":true,"content":[{"type":"text","text":e}]}),
    };
    rpc_reply(id, result)
}
async fn session_call(s: &Arc<Shared>, name: String, args: Value) -> Result<Value, String> {
    let state = s.clone();
    tokio::task::spawn_blocking(move || {
        if !state.active.load(Ordering::Acquire) {
            return Err("Server stopped".into());
        }
        state.terminals.call(&name, args)
    })
    .await
    .unwrap_or_else(|_| Err("Terminal worker unavailable".into()))
}

async fn session_result(s: &Arc<Shared>, name: &str, args: Value) -> Result<Value, String> {
    use tokio::time::{Duration, Instant, sleep_until};
    let start = name == "terminal_start";
    let ms = match (name, args.get("wait_ms")) {
        ("terminal_start" | "terminal_read", Some(v)) => v
            .as_u64()
            .filter(|n| *n <= 30_000)
            .ok_or("wait_ms must be an integer from 0 to 30000")?,
        _ => 0,
    };
    if ms == 0 || (start && (args["visible"] == true || args["interactive"] == true)) {
        return session_call(s, name.into(), args).await;
    }
    let mut launch = if start {
        session_call(s, name.into(), args.clone()).await?
    } else {
        Value::Null
    };
    let read = if start {
        json!({"session_id":launch["session_id"],"room_key":args["room_key"],"offset":0})
    } else {
        args
    };
    let deadline = Instant::now() + Duration::from_millis(ms);
    // Sleep outside the shared worker. Each read rechecks session ownership and permissions.
    loop {
        let slice = match session_call(s, "terminal_read".into(), read.clone()).await {
            Ok(v) => v,
            Err(e) if start => {
                launch["read_error"] = json!(e);
                return Ok(launch);
            }
            Err(e) => return Err(e),
        };
        let complete = slice["eof"] == true && !slice["exit_code"].is_null();
        let ready = if start {
            complete || slice["next_offset"].as_u64().is_some_and(|n| n >= 16_384)
        } else {
            slice["eof"] == true
                || !slice["exit_code"].is_null()
                || slice["output"].as_str().is_some_and(|v| !v.is_empty())
        };
        if ready || slice["gap"] == true || slice["capture"] == false || Instant::now() >= deadline
        {
            if !start {
                return Ok(slice);
            }
            if let (Some(dst), Value::Object(fields)) = (launch.as_object_mut(), slice) {
                dst.extend(fields);
            }
            return Ok(launch);
        }
        sleep_until((Instant::now() + Duration::from_millis(50)).min(deadline)).await;
    }
}

pub(super) async fn session(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let name = req["params"]["name"].as_str().unwrap();
    let result = session_result(&s, name, req["params"]["arguments"].clone()).await;
    let result = match result {
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
pub(super) async fn diagnostic(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let state = s.clone();
    let operation = req["params"]["arguments"]["operation"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let result = tokio::task::spawn_blocking(move || {
        if !state.active.load(Ordering::Acquire)
            || !state.mode.lock().is_ok_and(|m| m.can_control())
        {
            return Err("Full mode required".into());
        }
        let output = crate::terminal::run(Mode::Full, state.workspace.root(), &operation)?;
        if !state.active.load(Ordering::Acquire)
            || !state.mode.lock().is_ok_and(|m| m.can_control())
        {
            return Err("Terminal access revoked".into());
        }
        serde_json::to_string(&output).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_else(|_| Err("Terminal worker unavailable".into()));
    let result = match result {
        Ok(v) => json!({"content":[{"type":"text","text":v}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
