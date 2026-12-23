use super::*;
pub(super) async fn skill(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let args = req["params"]["arguments"].clone();
    let result = tokio::task::spawn_blocking(move || {
        let mode = s.mode.lock().map_err(|_| "Mode unavailable")?;
        if !s.active.load(Ordering::Acquire) {
            return Err("Server stopped".into());
        }
        crate::skills::manage(&s.workspace, *mode, &args)
    })
    .await
    .unwrap_or_else(|_| Err("Skill worker unavailable".into()));
    value_reply(id, result)
}
pub(super) async fn search(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let state = s.clone();
    let args = req["params"]["arguments"].clone();
    let selected_mode = match s.mode.lock() {
        Ok(m) => *m,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let result = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let path = if args["path"].is_null() {
            ""
        } else {
            args["path"].as_str().ok_or("Invalid path")?
        };
        let query = args["query"].as_str().ok_or("Missing query")?;
        let kind = args["kind"].as_str().unwrap_or("name");
        let limit = if args["limit"].is_null() {
            50
        } else {
            args["limit"]
                .as_u64()
                .filter(|n| (1..=100).contains(n))
                .ok_or("Invalid limit")? as usize
        };
        let (target, relative) = state.workspace.target_for_mode(selected_mode, path)?;
        let active = || {
            state.active.load(Ordering::Acquire)
                && state.mode.lock().is_ok_and(|m| *m == selected_mode)
        };
        let mut value = target.search_pattern(
            &relative,
            query,
            kind,
            limit,
            args["case_sensitive"] == true,
            args["regex"] == true,
            active,
        )?;
        #[cfg(windows)]
        if selected_mode == Mode::Unlock
            && std::path::Path::new(path).is_absolute()
            && let Some(matches) = value["matches"].as_array_mut()
        {
            for entry in matches {
                let full = target.root().join(entry["path"].as_str().unwrap_or(""));
                let raw = full.to_str().ok_or("Invalid result path")?;
                entry["path"] = json!(raw.strip_prefix(r"\\?\").unwrap_or(raw));
            }
        }
        if !active() {
            return Err("Search access revoked".into());
        }
        Ok(value.to_string())
    })
    .await
    .unwrap_or_else(|_| Err("Search worker unavailable".into()));
    let response = match result {
        Ok(v)
            if s.active.load(Ordering::Acquire)
                && s.mode.lock().is_ok_and(|m| *m == selected_mode) =>
        {
            json!({"content":[{"type":"text","text":v}]})
        }
        Ok(_) => {
            json!({"content":[{"type":"text","text":"Search access revoked"}],"isError":true})
        }
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, response)
}
fn is_discovery(name: &str) -> bool {
    #[cfg(windows)]
    {
        discovery::common(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}
pub(super) fn general(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let method = req["method"].as_str().unwrap_or("");
    let mode = match s.mode.lock() {
        Ok(m) => m,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    if !s.active.load(Ordering::Acquire) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let result = match method {
        "initialize" => {
            let version = req["params"]["protocolVersion"]
                .as_str()
                .filter(|v| supported_version(v))
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"locMCP","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => return catalog_reply(&id),
        "tools/call" => {
            let args = &req["params"]["arguments"];
            let path = args["path"].as_str();
            let target = |p: &str| s.workspace.target_for_mode(*mode, p);
            let mut observation = None;
            let consume = |w: &Workspace, p: &str| {
                s.observations
                    .lock()
                    .map_err(|_| "Observation store unavailable".to_string())?
                    .consume(*mode, w, p, args)
            };
            let r = match req["params"]["name"].as_str().unwrap_or("") {
                "task_manage" => s
                    .work
                    .lock()
                    .map_err(|_| "Task registry unavailable".to_string())
                    .and_then(|mut w| w.task(&s.workspace, *mode, args))
                    .map(|v| v.to_string()),
                "artifact_manage" => s
                    .work
                    .lock()
                    .map_err(|_| "Artifact registry unavailable".to_string())
                    .and_then(|mut w| {
                        if args["operation"] == "download_link" {
                            let mut query = args.clone();
                            query["operation"] = json!("get");
                            let a = w.artifact(&s.workspace, *mode, &query)?;
                            let id = a["id"].as_str().ok_or("Missing artifact ID")?;
                            let expires = a["expires_unix"]
                                .as_u64()
                                .ok_or("Missing expiration")?
                                .min(unix_now() + 600);
                            Ok(signed_artifact(&s, id, expires))
                        } else {
                            w.artifact(&s.workspace, *mode, args)
                        }
                    })
                    .map(|v| v.to_string()),
                name if name == "policy_status" || is_discovery(name) => {
                    #[cfg(windows)]
                    let (granted, screenshots, foreground_input, clipboard) = s
                        .agent
                        .lock()
                        .map(|a| {
                            let mut flags = (false, false, false, false);
                            for g in a.values().filter(|g| g.active()) {
                                flags.0 = true;
                                flags.1 |= g.screenshots();
                                flags.2 |= g.foreground_input();
                                flags.3 |= g.clipboard();
                            }
                            flags
                        })
                        .unwrap_or((false, false, false, false));
                    #[cfg(not(windows))]
                    let (granted, screenshots, foreground_input, clipboard) =
                        (false, false, false, false);
                    #[cfg(windows)]
                    let clipboard = *mode == Mode::Unlock
                        && (clipboard
                            || (s.mode_desktop.load(Ordering::Acquire)
                                && s.clipboard_access.load(Ordering::Acquire) & 1 == 1));
                    #[cfg(windows)]
                    let app_granted = s
                        .app
                        .lock()
                        .is_ok_and(|a| a.as_ref().is_some_and(|g| g.active()));
                    #[cfg(not(windows))]
                    let app_granted = false;
                    #[cfg(windows)]
                    let browser_granted = s
                        .browser
                        .lock()
                        .is_ok_and(|b| b.as_ref().is_some_and(|g| g.active()));
                    #[cfg(not(windows))]
                    let browser_granted = false;
                    #[cfg(windows)]
                    let mode_desktop = s.mode_desktop.load(Ordering::Acquire);
                    #[cfg(not(windows))]
                    let mode_desktop = false;

                    let mut available = Grants {
                        agent: granted,
                        screenshots,
                        input: foreground_input,
                        clipboard,
                        app: app_granted,
                        browser: browser_granted,
                        desktop: mode_desktop,
                    }
                    .available(*mode);
                    #[cfg(windows)]
                    let (monitor, shell) = if mode.can_control() && mode_desktop {
                        s.extras.current()
                    } else {
                        (false, false)
                    };
                    #[cfg(not(windows))]
                    let (monitor, shell) = (false, false);
                    if !shell {
                        available.retain(|n| n != "agent_surface_open");
                    }
                    available.extend([
                        json!("skill_manage"),
                        json!("policy_status"),
                        json!("task_manage"),
                        json!("artifact_manage"),
                    ]);
                    #[cfg(windows)]
                    if name != "policy_status" {
                        return value_reply(
                            id,
                            discovery::lookup(name, args, &available, req["_profile"].as_str()),
                        );
                    }
                    #[cfg(windows)]
                    if let Some(scope) = req["_profile"].as_str() {
                        available
                            .retain(|v| discovery::in_group(v.as_str().unwrap_or_default(), scope));
                    }
                    #[cfg(windows)]
                    let permissions = crate::system_status::permissions();
                    #[cfg(windows)]
                    let grants = s.extras.status(mode.can_control() && mode_desktop);
                    #[cfg(not(windows))]
                    let grants = Value::Null;
                    #[cfg(not(windows))]
                    let permissions = Value::Null;
                    let comparison = args["client_tools"].as_array().map(|client|{
                        let missing:Vec<_>=available.iter().filter(|n| !client.contains(n)).collect();
                        let unknown:Vec<_>=client.iter().filter(|n| !catalog().iter().any(|t|t["name"]==**n)).take(256).collect();
                        json!({"reported_count":client.len(),"available_count":available.len(),"missing":missing,"unknown":unknown})
                    });
                    Ok(json!({
                        "connector_comparison":comparison,
                        "server":server_capabilities(), "system_permissions":permissions,"desktop_permissions":grants,
                        "mode":mode.label(),"workspace":s.workspace.root(),"active":s.active.load(Ordering::Acquire),
                        "workspace_boundary_enforced_for_native_files":*mode!=Mode::Unlock,
                        "shell_allowed":mode.can_control(),"shell_sandboxed":false,
                        "browser_granted":browser_granted,"app_granted":app_granted,
                        "desktop_enabled":mode_desktop,"clipboard_allowed":clipboard,"monitor_capture_allowed":monitor,"system_surfaces_allowed":shell,"available_tools":available,
                        "task_artifact_mutation_allowed":mode.can_write(),
                        "note":"Per-session permissions still apply; policy_status always available."
                    }).to_string())
                }

                "workspace_info" => {
                    if !args["path"].is_null() && path.is_none() {
                        Err("Invalid path".into())
                    } else {
                        target(path.unwrap_or(""))
                            .and_then(|(w, p)| w.info(&p))
                            .map(|mut v| {
                                v["path"] = json!(path.unwrap_or(""));
                                v.to_string()
                            })
                    }
                }
                "workspace_write" => (|| -> Result<String, String> {
                    let path = path.ok_or("Missing path")?;
                    let op = args["operation"].as_str().ok_or("Missing operation")?;
                    let text = args["text"].as_str().ok_or("Missing text")?;
                    let expected = if args["expected"].is_null() {
                        None
                    } else {
                        Some(
                            args["expected"]
                                .as_str()
                                .ok_or("Invalid expected content")?,
                        )
                    };
                    let (w, p) = target(path)?;
                    let version = if op == "create" {
                        None
                    } else {
                        consume(&w, &p)?
                    };
                    w.write_text_observed(*mode, &p, op, text, expected, version.as_deref())?;
                    Ok(match op {
                        "create" => "File created",
                        "append" => "File appended",
                        _ => "File replaced",
                    }
                    .into())
                })(),
                "workspace_mkdir" => path
                    .ok_or("Missing path".to_owned())
                    .and_then(target)
                    .and_then(|(w, p)| w.mkdir(*mode, &p))
                    .map(|_| "Directory created".into()),
                #[cfg(windows)]
                "workspace_move" => match (args["source"].as_str(), args["destination"].as_str()) {
                    (Some(from), Some(to)) => (|| {
                        let (w, p) = target(from)?;
                        let version = consume(&w, &p)?;
                        s.workspace
                            .move_for_mode(*mode, from, to, version.as_deref())
                            .map(|_| "File moved".into())
                    })(),
                    _ => Err("Missing source or destination".into()),
                },
                "workspace_list" => target(path.unwrap_or(""))
                    .and_then(|(w, p)| w.list(&p))
                    .map(|x| x.join("\n")),
                "workspace_read" | "workspace_observe" => (|| {
                    let (w, p) = target(path.ok_or("Missing path")?)?;
                    let read = req["params"]["name"] == "workspace_read";
                    let (meta, content) = s
                        .observations
                        .lock()
                        .map_err(|_| "Observation store unavailable")?
                        .issue(&w, &p, read)?;
                    if read {
                        observation = Some(meta);
                        Ok(content.unwrap_or_default())
                    } else {
                        Ok(meta.to_string())
                    }
                })(),
                "workspace_edit" => match (
                    path,
                    args["expected"].as_str(),
                    args["replacement"].as_str(),
                ) {
                    (Some(p), Some(old), Some(new)) => target(p)
                        .and_then(|(w, p)| {
                            let version = consume(&w, &p)?;
                            let fragment = match args.get("scope").map(Value::as_str) {
                                None | Some(Some("file")) => false,
                                Some(Some("fragment")) => true,
                                _ => return Err("Invalid edit scope".into()),
                            };
                            w.replace_checked(*mode, &p, old, new, version.as_deref(), fragment)
                        })
                        .map(|_| "File edited".into()),
                    _ => Err("Missing path, expected or replacement".into()),
                },
                "workspace_create" => match (path, args["text"].as_str()) {
                    (Some(p), Some(t)) => target(p)
                        .and_then(|(w, p)| w.create(*mode, &p, t))
                        .map(|_| "File created".into()),
                    _ => Err("Missing path or text".into()),
                },
                _ => Err("Unknown or unavailable tool".into()),
            };
            match r {
                Ok(t) => {
                    if let Some(meta) = observation {
                        json!({"content":[{"type":"text","text":t},{"type":"text","text":meta.to_string()}],"structuredContent":meta})
                    } else {
                        json!({"content":[{"type":"text","text":t}]})
                    }
                }
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        _ => return Json(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
        )
        .into_response(),
    };
    rpc_reply(id, result)
}
