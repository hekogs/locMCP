use super::*;
pub(super) async fn windows(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let state = s.clone();
    let name = req["params"]["name"].as_str().unwrap().to_owned();
    let args = req["params"]["arguments"].clone();
    let result=tokio::task::spawn_blocking(move || ->Result<Value,String>{
            let _guard=crate::agent_bridge::DESKTOP_ACTION.try_lock().map_err(|_|"GUI coordinator busy")?;
            let authorized=||state.active.load(Ordering::Acquire)&&state.mode_desktop.load(Ordering::Acquire)&&state.mode.lock().is_ok_and(|m|m.can_control());
            if !authorized(){return Err("Full or Unlock mode required".into());}
            if name=="agent_surface_open" {
                let grant = state.extras.shell.load(Ordering::Acquire);
                if grant & 1 == 0 {return Err("Opening Windows panels requires Unlock mode".into());}
                return crate::desktop_extras::open(args["surface"].as_str().ok_or("Missing surface")?,
                    || authorized() && state.extras.shell.load(Ordering::Acquire)==grant);
            }
            if matches!(name.as_str(),"agent_windows"|"agent_apps") {
                let epoch = state.desktop_epoch.load(Ordering::Acquire);
                let targets = crate::desktop::targets();
                if !authorized() || state.desktop_epoch.load(Ordering::Acquire) != epoch {
                    return Err("Access revoked".into());
                }
                let pids = targets.iter().map(|w|w.identity.pid).collect::<Vec<_>>();
                let windows = state.window_ids.lock().map_err(|_| "Window ID registry unavailable")?
                    .refresh(epoch, targets).into_iter().map(|(id, w)| {
                        json!({"window_id":id,"title":w.title,"class":w.class})
                    }).collect::<Vec<_>>();
                if !authorized() || state.desktop_epoch.load(Ordering::Acquire) != epoch {
                    return Err("Access revoked".into());
                }
                let response = if name=="agent_apps" {
                    crate::desktop_extras::apps(pids.into_iter().zip(windows))
                } else { json!({"windows":windows}) };
                if !authorized() || state.desktop_epoch.load(Ordering::Acquire) != epoch {
                    return Err("Access revoked".into());
                }
                return Ok(response);
            }
            if name=="agent_close"{
                let id=args["session_id"].as_str().ok_or("Missing session_id")?;
                let mut grants=state.agent.lock().map_err(|_|"Agent lock unavailable")?;
                if let Some(mut grant)=grants.remove(id){state.retire(grant.retire());}else{return Err("Unknown session".into());}
                return Ok(json!({"closed":true}));
            }
            let _setup=state.desktop_open.try_lock().map_err(|_|"Agent setup busy")?;
            let epoch=state.desktop_epoch.load(Ordering::Acquire);
            let current=*state.mode.lock().map_err(|_|"Mode unavailable")?;
            let args = args.as_object().ok_or("Supply exactly one of window_id or title")?;
            let (target, selected_id) = match (args.get("window_id"), args.get("title")) {
                (Some(id), None) => {
                    let id = id.as_str().filter(|id| id.len() == 34 && id.starts_with("w-"))
                        .ok_or("Invalid window_id; use agent_windows")?;
                    let target = state.window_ids.lock().map_err(|_| "Window ID registry unavailable")?
                        .lookup(epoch, id).ok_or("STALE_WINDOW_ID; call agent_windows again")?;
                    (target, Some(id))
                }
                (None, Some(title)) => {
                    let title = title.as_str().filter(|t| !t.is_empty() && t.len() <= 2048)
                        .ok_or("Missing or invalid window title")?;
                    (crate::desktop::target_by_title(title)?, None)
                }
                _ => return Err("Supply exactly one of window_id or title".into()),
            };
            let window = (target.identity.handle, target.identity.pid);
            let title = target.info.title.clone();
            let response = |id: &str, g: &crate::agent_bridge::Grant| {
                let mut result = json!({"session_id":id,"title":title,
                    "screenshots":g.screenshots(),"foreground_input":g.foreground_input(),"clipboard":g.clipboard()});
                if let Some(selected) = selected_id {
                    result["window_id"] = json!(selected);
                }
                result
            };
            {
                let mode = state.mode.lock().map_err(|_| "Mode unavailable")?;
                if !state.active.load(Ordering::Acquire) || !state.mode_desktop.load(Ordering::Acquire)
                    || !mode.can_control() || *mode != current || state.desktop_epoch.load(Ordering::Acquire) != epoch
                {
                    return Err("Access revoked".into());
                }
                let mut grants = state.agent.lock().map_err(|_| "Agent lock unavailable")?;
                grants.retain(|_, g| g.active());
                if let Some((id, grant)) = grants.iter().find(|(_, g)| g.window() == window) {
                    return Ok(response(id, grant));
                }
                if grants.len() >= 4 {
                    return Err("Maximum four window sessions; close an existing session".into());
                }
            }
            if !authorized() || state.desktop_epoch.load(Ordering::Acquire) != epoch {
                return Err("Access revoked".into());
            }
            let grant = crate::agent_bridge::Grant::open_discovered(target, state.mode.clone(), true, true, state.clipboard_access.clone(), state.cursor.clone())?;
            let mode = state.mode.lock().map_err(|_| "Mode unavailable")?;
            let mut grants = state.agent.lock().map_err(|_| "Agent lock unavailable")?;
            if !state.active.load(Ordering::Acquire) || !state.mode_desktop.load(Ordering::Acquire)
                || *mode != current || state.desktop_epoch.load(Ordering::Acquire) != epoch
            {
                return Err("Access revoked during setup".into());
            }
            grants.retain(|_, g| g.active());
            if let Some((id, existing)) = grants.iter().find(|(_, g)| g.window() == window) {
                return Ok(response(id, existing));
            }
            if grants.len() >= 4 {
                return Err("Maximum four window sessions".into());
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            let result = response(&id, &grant);
            grants.insert(id, grant);
            Ok(result)
        }).await.unwrap_or_else(|_|Err("Desktop worker unavailable".into()));
    let result = match result {
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
pub(super) async fn bindings(s: Arc<Shared>, id: Value) -> Response {
    let state = s.clone();
    let result=tokio::task::spawn_blocking(move || -> Result<Value,String>{
            if !state.active.load(Ordering::Acquire)||!state.mode.lock().is_ok_and(|m|m.can_control()){return Err("Full or Unlock required".into());}
            let ids=state.bound_desktops.lock().map_err(|_|"Desktop binding state unavailable")?.clone();
            let inventory=crate::virtual_desktops::discover();
            let bindings:Vec<_>=ids.iter().map(|id|{
                let d=inventory.as_ref().ok().and_then(|ds|ds.iter().find(|d|d.id==*id));
                let supported=d.is_some_and(|d|d.number>1)&&crate::explorer_target::supported(id).is_ok();
                let pool_state=if supported{crate::explorer_target::Reservation::pool_state(id)}else{"unavailable"};
                json!({"id":id,"number":d.map(|d|d.number),"name":d.and_then(|d|d.name.as_ref()),"available":d.is_some_and(|d|d.number>1),"control_enabled":supported,"state":pool_state})
            }).collect();
            if !state.active.load(Ordering::Acquire)||!state.mode.lock().is_ok_and(|m|m.can_control()){return Err("Access revoked".into());}
            Ok(json!({"bindings":bindings,"inventory_available":inventory.is_ok(),"desktop_type":"explorer_virtual","control_enabled":bindings.iter().any(|b|b["control_enabled"]==true)}))
        }).await.unwrap_or_else(|_|Err("Desktop inventory unavailable".into()));
    rpc_reply(
        id,
        match result {
            Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
            Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
        },
    )
}
pub(super) async fn manage(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let state = s.clone();
    let args = req["params"]["arguments"].clone();
    let stop_control = args["operation"] == "stop";
    let result = tokio::task::spawn_blocking(move || {
        if !state.active.load(Ordering::Acquire) {
            return Err("Endpoint stopped".into());
        }
        state
            .desktop_manager
            .call(state.workspace.root(), state.mode.clone(), &args)
    })
    .await
    .unwrap_or_else(|_| Err("Desktop manager unavailable".into()));
    if stop_control && result.is_ok() {
        crate::physical_input::cancel();
        crate::activity_hud::clear();
    }
    rpc_reply(
        id,
        match result {
            Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
            Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
        },
    )
}
pub(super) async fn app(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let allowed = s.active.load(Ordering::Acquire) && s.mode.lock().is_ok_and(|m| m.can_control());
    let client = if allowed {
        s.app
            .lock()
            .ok()
            .and_then(|a| a.as_ref().filter(|g| g.active()).map(|g| g.client()))
    } else {
        None
    };
    let result = if let Some(client) = client {
        let op = req["params"]["arguments"]["operation"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let session_id = req["params"]["arguments"]["session_id"]
            .as_str()
            .map(str::to_owned);
        let args = req["params"]["arguments"].clone();
        tokio::task::spawn_blocking(move || client.call(op, session_id, args))
            .await
            .unwrap_or_else(|_| Err("Application worker unavailable".into()))
    } else {
        Err("Locally approved application and Full mode required".into())
    };
    let result = match result {
        Ok(v) if v["type"] == "image" => json!({"content":[v]}),
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
