use super::*;
pub(super) async fn handle(s: Arc<Shared>, req: Value, id: Value) -> Response {
    let allowed = s.active.load(Ordering::Acquire) && s.mode.lock().is_ok_and(|m| m.can_control());
    let client = if allowed {
        s.browser
            .lock()
            .ok()
            .and_then(|b| b.as_ref().filter(|g| g.active()).map(|g| g.client()))
    } else {
        None
    };
    let result = if let Some(client) = client {
        let name = req["params"]["name"].as_str().unwrap().to_owned();
        let args = req["params"]["arguments"].clone();
        tokio::task::spawn_blocking(move || client.call(name, args))
            .await
            .unwrap_or_else(|_| Err("Browser worker unavailable".into()))
    } else {
        Err("Full mode and local browser approval required".into())
    };
    let result = match result {
        Ok(mut v)
            if req["params"]["name"] == "browser_session"
                && req["params"]["arguments"]["operation"] == "window_link" =>
        {
            let native = v
                .as_object_mut()
                .and_then(|obj| obj.remove("_owned_window"));
            if s.active.load(Ordering::Acquire)
                && s.mode_desktop.load(Ordering::Acquire)
                && s.mode.lock().is_ok_and(|m| m.can_control())
            {
                if let Some([handle, pid]) = native
                    .as_ref()
                    .and_then(Value::as_array)
                    .and_then(|v| <&[Value; 2]>::try_from(v.as_slice()).ok())
                {
                    let visible = crate::desktop::targets();
                    if let Some(target) = visible.iter().find(|t| {
                        Some(t.identity.handle as u64) == handle.as_u64()
                            && Some(t.identity.pid as u64) == pid.as_u64()
                    }) {
                        let identity = target.identity.clone();
                        let epoch = s.desktop_epoch.load(Ordering::Acquire);
                        if let Ok(mut ids) = s.window_ids.lock() {
                            let result = ids.refresh(epoch, visible);
                            if let Some((key, _)) = result.into_iter().find(|(key, _)| {
                                ids.lookup(epoch, key)
                                    .is_some_and(|target| target.identity == identity)
                            }) {
                                v["window_id"] = json!(key);
                            }
                        }
                    }
                }
                if v["window_id"].is_null() && v["code"].is_null() {
                    v["code"] = json!("WINDOW_NOT_FOUND");
                }
            } else {
                v["code"] = json!("DESKTOP_APPROVAL_REQUIRED");
            }
            json!({"content":[{"type":"text","text":v.to_string()}]})
        }
        Ok(mut v) if req["params"]["name"] == "browser_screenshot" && v["type"] == "image" => {
            let visual = v.as_object_mut().and_then(|o| o.remove("_visual"));
            let with_visual = |mut response: Value| {
                if let Some(meta) = visual.as_ref()
                    && let Some(content) = response["content"].as_array_mut()
                {
                    content.push(json!({"type":"text","text":meta.to_string()}));
                }
                response
            };
            with_visual(if req["params"]["arguments"]["publish"] == true {
                match publish_screenshot(&s, &v, "browser_screenshot.png") {
                    Ok(a) => json!({"content":[v,{"type":"text","text":a.to_string()}]}),
                    Err(e) => {
                        json!({"content":[v,{"type":"text","text":format!("Screenshot captured but artifact publication failed: {e}")}],"isError":true})
                    }
                }
            } else {
                json!({"content":[v]})
            })
        }
        Ok(mut v)
            if req["params"]["name"] == "browser_download"
                && (req["params"]["arguments"]["operation"] == "finish"
                    || (matches!(
                        req["params"]["arguments"]["operation"].as_str(),
                        Some("save" | "wait")
                    ) && v["saved"] == true))
                && req["params"]["arguments"]["publish"] == true =>
        {
            let published = (|| -> Result<Value, String> {
                let mode = *s.mode.lock().map_err(|_| "Mode unavailable")?;
                if !s.active.load(Ordering::Acquire) || !mode.can_control() {
                    return Err("Browser revoked".into());
                }
                let path = v["path"].as_str().ok_or("Missing exported path")?;
                s.work.lock().map_err(|_| "Registry unavailable")?.artifact(
                    &s.workspace,
                    mode,
                    &json!({"operation":"publish","path":path,"label":"Browser download"}),
                )
            })();
            match published {
                Ok(a) => {
                    v["artifact"] = a;
                    json!({"content":[{"type":"text","text":v.to_string()}]})
                }
                Err(e) => {
                    v["artifact_error"] = json!(e);
                    json!({"content":[{"type":"text","text":v.to_string()}],"isError":true})
                }
            }
        }
        Ok(v)
            if matches!(
                req["params"]["name"].as_str(),
                Some("browser_action" | "browser_action_batch")
            ) && v["ok"] == false =>
        {
            json!({"content":[{"type":"text","text":v.to_string()}],"isError":true})
        }
        Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
        Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
    };
    rpc_reply(id, result)
}
