use super::*;

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum LineEdit {
    Replace {
        start_line: usize,
        end_line: Option<usize>,
        text: String,
    },
    Delete {
        start_line: usize,
        end_line: Option<usize>,
    },
    InsertAfter {
        start_line: usize,
        text: String,
    },
}

fn apply_lines(original: &str, edits: &Value) -> Result<String, String> {
    let edits = edits
        .as_array()
        .filter(|a| (1..=20).contains(&a.len()))
        .ok_or("Expected 1 to 20 line edits")?;
    let body = original.strip_prefix('\u{feff}').unwrap_or(original);
    let mut offsets = vec![original.len() - body.len()];
    for line in body.split_inclusive('\n') {
        offsets.push(offsets.last().unwrap() + line.len());
    }
    let eol = if body
        .split_once('\n')
        .is_some_and(|(s, _)| s.ends_with('\r'))
    {
        "\r\n"
    } else {
        "\n"
    };
    let mut spans = Vec::new();
    for item in edits {
        let op: LineEdit =
            serde_json::from_value(item.clone()).map_err(|e| format!("Invalid line edit: {e}"))?;
        let (start, end, mut text, insert) = match op {
            LineEdit::Replace {
                start_line,
                end_line,
                text,
            } => (start_line, end_line.unwrap_or(start_line), text, false),
            LineEdit::Delete {
                start_line,
                end_line,
            } => (
                start_line,
                end_line.unwrap_or(start_line),
                String::new(),
                false,
            ),
            LineEdit::InsertAfter { start_line, text } => (start_line, start_line, text, true),
        };
        if start > end
            || end >= offsets.len()
            || (!insert && start == 0)
            || (insert && text.is_empty())
        {
            return Err("Invalid original line range or empty insertion".into());
        }
        let from = offsets[if insert { start } else { start - 1 }];
        let to = offsets[end];
        if insert && start > 0 && !original[..from].ends_with('\n') {
            text.insert_str(0, eol);
        }
        if !text.is_empty()
            && !text.ends_with('\n')
            && (to < original.len() || original.ends_with('\n'))
        {
            text.push_str(eol);
        }
        spans.push((from, to, text));
    }
    spans.sort_by_key(|s| (s.0, s.1));
    let mut result = String::new();
    let mut at = 0;
    let mut last_insert = None;
    for (from, to, text) in spans {
        if from < at || (from == to && last_insert == Some(from)) {
            return Err("Overlapping edits or duplicate insertions".into());
        }
        if from == to {
            last_insert = Some(from);
        }
        result.push_str(&original[at..from]);
        result.push_str(&text);
        at = to;
    }
    result.push_str(&original[at..]);
    Ok(result)
}

enum ReadRange {
    Lines(usize, usize),
    Tail(usize),
    Chars(usize, usize),
}

impl ReadRange {
    fn parse(args: &Value) -> Result<Option<Self>, String> {
        let number = |key: &str| -> Result<Option<usize>, String> {
            args.get(key)
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|&n| n > 0)
                        .ok_or_else(|| format!("{key} must be a positive integer"))
                })
                .transpose()
        };
        let lines = (number("start_line")?, number("end_line")?);
        let chars = (number("start_char")?, number("end_char")?);
        let tail = number("tail_lines")?;
        let (start, end) = match (lines, chars, tail) {
            ((None, None), (None, None), None) => return Ok(None),
            ((None, None), (None, None), Some(n)) => return Ok(Some(Self::Tail(n))),
            (bounds, (None, None), None) | ((None, None), bounds, None) => bounds,
            _ => return Err("Choose line bounds, tail_lines or character bounds".into()),
        };
        let start = start.unwrap_or(1);
        let end = end.unwrap_or(usize::MAX);
        if start > end {
            return Err("Range start exceeds end".into());
        }
        Ok(Some(if chars == (None, None) {
            Self::Lines(start, end)
        } else {
            Self::Chars(start, end)
        }))
    }

    fn extract(self, text: &str, meta: &mut Value) -> String {
        // Inclusive line splitting keeps CRLF and the exact final newline for fragment edits.
        let lines = || text.split_inclusive('\n');
        let (unit, first, last, total) = match self {
            Self::Chars(a, b) => ("char", a, b, text.chars().count()),
            Self::Lines(a, b) => ("line", a, b, lines().count()),
            Self::Tail(n) => {
                let total = lines().count();
                ("line", total.saturating_sub(n) + 1, total, total)
            }
        };
        let start = (first - 1).min(total);
        let end = last.min(total);
        let offset = |n: usize| {
            if n == total {
                text.len()
            } else if unit == "char" {
                text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
            } else {
                lines().take(n).map(str::len).sum()
            }
        };
        meta["range"] = json!({"unit":unit,"start":(start<end).then_some(start+1),
            "end":(start<end).then_some(end),"total":total});
        text[offset(start)..offset(end)].to_owned()
    }
}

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
        let mut value = target.search_with_options(
            &relative,
            query,
            kind,
            limit,
            args["case_sensitive"] == true,
            args["regex"] == true,
            &args,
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
                    let range = if read { ReadRange::parse(args)? } else { None };
                    let cursor = args
                        .get("cursor")
                        .map(|v| v.as_str().filter(|s| s.len() == 32).ok_or("Invalid cursor"))
                        .transpose()?;
                    let incremental = args
                        .get("incremental")
                        .map(|v| v.as_bool().ok_or("Invalid incremental"))
                        .transpose()?
                        .unwrap_or(cursor.is_some());
                    if (cursor.is_some() && (!incremental || range.is_some()))
                        || (incremental
                            && (!read || !matches!(range, None | Some(ReadRange::Tail(_)))))
                    {
                        return Err(
                            "Use incremental=true with optional tail_lines, then cursor alone"
                                .into(),
                        );
                    }
                    let (mut meta, content) = {
                        let mut store = s
                            .observations
                            .lock()
                            .map_err(|_| "Observation store unavailable")?;
                        if incremental {
                            store.issue_read(&w, &p, true, true, cursor)?
                        } else {
                            store.issue(&w, &p, read)?
                        }
                    };
                    if read {
                        let text = content.unwrap_or_default();
                        let result = match range {
                            Some(range) => range.extract(&text, &mut meta),
                            None => text,
                        };
                        observation = Some(meta);
                        Ok(result)
                    } else {
                        Ok(meta.to_string())
                    }
                })(),
                "workspace_edit" if args.get("edits").is_some() => {
                    (|| -> Result<String, String> {
                        if ["expected", "replacement", "scope"]
                            .iter()
                            .any(|k| args.get(*k).is_some())
                        {
                            return Err("Do not mix line edits and literal replacements".into());
                        }
                        let (w, p) = target(path.ok_or("Missing path")?)?;
                        let version =
                            consume(&w, &p)?.ok_or("Line edits require observation_id")?;
                        let original = w.read(&p)?;
                        let updated = apply_lines(&original, &args["edits"])?;
                        w.edit_observed(*mode, &p, &original, &updated, Some(&version))?;
                        Ok("File edited".into())
                    })()
                }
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
