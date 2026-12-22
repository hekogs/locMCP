use super::*;
pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn artifact_mac(token: &str, id: &str, expiry: u64) -> hmac::Hmac<sha2::Sha256> {
    use hmac::Mac;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(token.as_bytes()).expect("HMAC key");
    mac.update(format!("locmcp-artifact-v1:{id}:{expiry}").as_bytes());
    mac
}
pub(super) fn signed_artifact(s: &Shared, id: &str, expires: u64) -> Value {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use hmac::Mac;
    let signature =
        URL_SAFE_NO_PAD.encode(artifact_mac(&s.token, id, expires).finalize().into_bytes());
    json!({"download_url":format!("http://{}/artifact/{}?expires={}&sig={}",s.host,id,expires,signature),"download_expires_unix":expires,"local_only":true})
}
#[derive(serde::Deserialize)]
pub(super) struct DownloadQuery {
    expires: u64,
    sig: String,
}
pub(super) async fn download_artifact(
    State(s): State<Arc<Shared>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::extract::Query(q): axum::extract::Query<DownloadQuery>,
    headers: axum::http::HeaderMap,
) -> Response {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use hmac::Mac;
    if headers.get("host").and_then(|v| v.to_str().ok()) != Some(s.host.as_str())
        || headers.contains_key("origin")
        || !s.active.load(Ordering::Acquire)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let now = unix_now();
    if id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || q.expires <= now
        || q.expires > now + 600
        || q.sig.len() != 43
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(sig) = URL_SAFE_NO_PAD.decode(&q.sig) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if artifact_mac(&s.token, &id, q.expires)
        .verify_slice(&sig)
        .is_err()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(permit) = s.downloads.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let mode = match s.mode.lock() {
        Ok(m) => m.label(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let event = match s.audit.begin("artifact_download", mode) {
        Ok(e) => e,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let w = s.workspace.clone();
    let file_id = id.clone();
    let opened =
        tokio::task::spawn_blocking(move || crate::work_registry::open_download(&w, &file_id))
            .await;
    let Ok(Ok((file, size))) = opened else {
        event.finish(false);
        return StatusCode::NOT_FOUND.into_response();
    };
    if !s.active.load(Ordering::Acquire) {
        event.finish(false);
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(2);
    let active = s.clone();
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let _permit = permit;
        let mut file = tokio::fs::File::from_std(file);
        let mut buffer = vec![0u8; 65536];
        let mut remaining = size;
        while remaining > 0 && active.active.load(Ordering::Acquire) {
            let limit = remaining.min(buffer.len());
            let n = match file.read(&mut buffer[..limit]).await {
                Ok(n) if n > 0 => n,
                _ => break,
            };
            remaining -= n;
            if tokio::time::timeout(
                std::time::Duration::from_secs(5),
                tx.send(Ok(axum::body::Bytes::copy_from_slice(&buffer[..n]))),
            )
            .await
            .is_err()
            {
                break;
            }
            if tx.is_closed() {
                break;
            }
        }
    });
    let stream =
        futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|v| (v, rx)) });
    event.finish(true);
    axum::http::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/octet-stream")
        .header(
            "content-disposition",
            format!("attachment; filename=\"artifact-{id}.bin\""),
        )
        .header("content-length", size)
        .header("cache-control", "no-store")
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "sandbox")
        .body(axum::body::Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
#[cfg(windows)]
pub(super) fn publish_screenshot(s: &Shared, v: &Value, label: &str) -> Result<Value, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mode = *s.mode.lock().map_err(|_| "Mode unavailable")?;
    if !s.active.load(Ordering::Acquire) || !mode.can_control() {
        return Err("Screenshot publication requires active Full/Unlock".into());
    }
    if v["mimeType"] != "image/png" {
        return Err("Expected PNG screenshot".into());
    }
    let data = v["data"]
        .as_str()
        .filter(|d| d.len() <= 5 * 1024 * 1024)
        .ok_or("Invalid screenshot data")?;
    let data = STANDARD
        .decode(data)
        .map_err(|_| "Invalid screenshot encoding")?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Invalid PNG".into());
    }
    s.work
        .lock()
        .map_err(|_| "Registry unavailable")?
        .publish_generated(&s.workspace, mode, &data, label)
}

#[cfg(windows)]
pub(super) fn export_trace(
    s: &Shared,
    epoch: u64,
    page: Value,
    format: Value,
) -> Result<Value, String> {
    let rows = page["entries"].as_array().ok_or("Missing trace entries")?;
    let (label, bytes) = match format.as_str() {
        Some("json") => (
            "agent_trace.json",
            serde_json::to_vec_pretty(&page).map_err(|e| e.to_string())?,
        ),
        Some("jsonl") => {
            let mut bytes = Vec::new();
            for row in rows {
                serde_json::to_writer(&mut bytes, row).map_err(|e| e.to_string())?;
                bytes.push(b'\n');
            }
            ("agent_trace.jsonl", bytes)
        }
        Some("html") => ("agent_trace.html", crate::agent_trace::html(&page)?),
        _ => return Err("Expected json, jsonl or html".into()),
    };
    let mode = s.mode.lock().map_err(|_| "Mode unavailable")?;
    if !mode.can_control()
        || !s.active.load(Ordering::Acquire)
        || s.desktop_epoch.load(Ordering::Acquire) != epoch
    {
        return Err("Trace export revoked".into());
    }
    let artifact = s
        .work
        .lock()
        .map_err(|_| "Registry unavailable")?
        .publish_generated(&s.workspace, *mode, &bytes, label)?;
    Ok(
        json!({"artifact":artifact,"format":format,"count":rows.len(),"dropped":page["dropped"],
        "gap":page["gap"],"next_after_seq":page["next_after_seq"],"has_more":page["has_more"]}),
    )
}
