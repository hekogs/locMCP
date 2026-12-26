use super::*;
use crate::{agent_bridge::Client, agent_feedback::call};
use std::os::windows::process::CommandExt;
use std::process::Command;
pub(super) fn folder(x: &Access, a: &Value) -> R<Value> {
    x.server.extensions.guard.check()?;
    let (w, p) = x.target(string(a, "path")?)?;
    let dir = w.resolve_existing(&p)?;
    let select = a["select_file"] == true;
    if (select && !dir.is_file()) || (!select && !dir.is_dir()) {
        return Err("Expected a folder, or a regular file with select_file=true".into());
    }
    let raw = dir.to_str().ok_or("Unicode path required")?;
    let normal = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if normal.as_bytes().get(1) != Some(&b':') || !normal.as_bytes()[0].is_ascii_alphabetic() {
        return Err("Only local drives are supported".into());
    }
    let mut cmd = Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("No Windows directory")?)
            .join("explorer.exe"),
    );
    if select {
        cmd.raw_arg(format!(r#"/select,"{normal}""#));
    } else {
        cmd.arg(normal);
    }
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(json!({"requested":true,"path":normal,"select_file":select}))
}
pub(super) fn ps(script: &str) -> R<Value> {
    let exe =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing system path")?)
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let output = Command::new(exe)
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Windows operation failed or the target exited".into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "Windows returned no measurements".into())
}
fn pid(a: &Value) -> R<u32> {
    let p = num(a, "pid", 0, u32::MAX as u64)? as u32;
    if p == 0 {
        Err("Positive PID required".into())
    } else {
        Ok(p)
    }
}
pub(super) fn monitor(a: &Value) -> R<Value> {
    let script = r#"$ErrorActionPreference='Stop'; $proc=Get-Process -Id PID_VALUE;$start=$proc.TotalProcessorTime.TotalSeconds;$watch=[Diagnostics.Stopwatch]::StartNew();Start-Sleep -Milliseconds WAIT_MS;$proc.Refresh();if($proc.HasExited){throw 'Process exited'};$cpu=100*($proc.TotalProcessorTime.TotalSeconds-$start)/$watch.Elapsed.TotalSeconds/[Environment]::ProcessorCount;$gpu=$null;try{$rows=Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -OperationTimeoutSec 3 -Filter "Name LIKE 'pid_PID_VALUE[_]%'" ; if($rows){$gpu=($rows|Measure-Object -Property UtilizationPercentage -Maximum).Maximum}}catch{};[pscustomobject]@{pid=$proc.Id;cpu_percent=[math]::Round($cpu,2);working_set_bytes=$proc.WorkingSet64;gpu_busiest_engine_percent=$gpu}|ConvertTo-Json -Compress"#;
    ps(&script.replace("PID_VALUE", &pid(a)?.to_string()).replace(
        "WAIT_MS",
        &num(a, "duration_ms", 750, 5000)?.max(150).to_string(),
    ))
}
fn running(id: u32) -> R<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if h.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER {
                Ok(false)
            } else {
                Err("Process status denied".into())
            };
        }
        let mut code = 0;
        let valid = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        if valid == 0 {
            return Err("Cannot inspect process".into());
        }
        Ok(code == 259)
    }
}
async fn watch(x: &Access, a: &Value) -> R<Value> {
    let conditions = array(a, "conditions", 6)?;
    let deadline = Instant::now() + Duration::from_millis(num(a, "timeout_ms", 5000, 20000)?);
    let mut prev = vec![None; conditions.len()];
    let mut files = vec![None; conditions.len()];
    let mut since = vec![Instant::now(); conditions.len()];
    let any = match a["match"].as_str() {
        None | Some("all") => false,
        Some("any") => true,
        _ => return Err("Use any or all".into()),
    };
    loop {
        let mut results = Vec::new();
        for (i, item) in conditions.iter().enumerate() {
            x.check()?;
            let met = match string(item, "kind")? {
                "exists" | "changed" => {
                    let (w, p) = x.target(string(item, "path")?)?;
                    if item["kind"] == "exists" {
                        w.info(&p).is_ok()
                    } else {
                        !hash(&w.artifact_bytes(&p, 8 << 20)?)
                            .eq_ignore_ascii_case(string(item, "sha256")?)
                    }
                }
                "file_updated" | "file_stable" => {
                    let stable = item["kind"] == "file_stable";
                    let interval =
                        Duration::from_millis(num(item, "stable_ms", 600, 10000)?.max(150));
                    let (w, path) = x.target(string(item, "path")?)?;
                    let metadata = tokio::task::spawn_blocking(move || w.checked_metadata(&path))
                        .await
                        .map_err(|_| "File watch worker unavailable")?;
                    x.check()?;
                    match metadata {
                        Ok(meta) => {
                            if !meta.is_file() {
                                return Err("File watch requires a regular file".into());
                            }
                            let stamp = (
                                meta.len(),
                                meta.modified().map_err(|e| e.to_string())?,
                                meta.created().ok(),
                            );
                            if stable {
                                if files[i] != Some(stamp) {
                                    files[i] = Some(stamp);
                                    since[i] = Instant::now();
                                }
                                since[i].elapsed() >= interval
                            } else {
                                *files[i].get_or_insert(stamp) != stamp
                            }
                        }
                        Err(_) if stable => {
                            // A missing file or an active writer interrupts the quiet period.
                            files[i] = None;
                            false
                        }
                        Err(_) if files[i].is_some() => false,
                        Err(e) => return Err(e),
                    }
                }
                "exited" => !running(pid(item)?)?,
                "screen_changed" | "stable" => {
                    let c = x.client(string(item, "session_id")?)?;
                    let now = hash(&vision::grab(&c).await?);
                    let changed = prev[i].as_ref().is_some_and(|s| s != &now);
                    if changed || prev[i].is_none() {
                        since[i] = Instant::now();
                    }
                    if item["kind"] == "stable" {
                        prev[i] = Some(now);
                        since[i].elapsed()
                            >= Duration::from_millis(num(item, "stable_ms", 600, 10000)?.max(150))
                    } else {
                        prev[i].get_or_insert(now);
                        changed
                    }
                }
                _ => return Err("Unknown watch condition".into()),
            };
            results.push(met)
        }
        let matched = if any {
            results.contains(&true)
        } else {
            !results.contains(&false)
        };
        if matched || Instant::now() >= deadline {
            x.check()?;
            return Ok(json!({"matched":matched,"conditions":results}));
        }
        tokio::time::sleep(
            Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
        )
        .await;
    }
}
async fn layout(x: &Access, a: &Value) -> R<Value> {
    let ids = array(a, "session_ids", 8)?;
    let mut clients = Vec::new();
    let mut unique = std::collections::HashSet::new();
    for id in ids {
        let key = id.as_str().ok_or("Expected session ID")?;
        if !unique.insert(key) {
            return Err("Duplicate window".into());
        }
        let c = x.client(key)?;
        let info = call(&c, "agent_window_info".into(), json!({})).await?;
        if info["resizable"] != true || info["maximized"] == true || info["minimized"] == true {
            return Err("Restore all windows and select resizable windows".into());
        }
        clients.push(c)
    }
    let [l, t, r, b] = crate::monitors::list()?
        .into_iter()
        .find(|m| m.primary)
        .ok_or("No display")?
        .work_area;
    let count = clients.len() as i32;
    let cols = match a["layout"].as_str() {
        Some("rows") => 1,
        Some("columns") => count,
        None | Some("grid") => (count as f64).sqrt().ceil() as i32,
        _ => return Err("Invalid layout".into()),
    };
    let rows = (count + cols - 1) / cols;
    let (w, h) = ((r - l) / cols, (b - t) / rows);
    let mut results = Vec::new();
    for (i, c) in clients.iter().enumerate() {
        x.check()?;
        let i = i as i32;
        let v = call(
            c,
            "agent_window_action".into(),
            json!({"operation":"set_bounds","x":l+i%cols*w,"y":t+i/cols*h,"width":w,"height":h}),
        )
        .await?;
        let ok = v["verified"] == true;
        results.push(v);
        if !ok {
            break;
        }
    }
    Ok(
        json!({"complete":results.len()==clients.len()&&results.iter().all(|v|v["verified"]==true),"results":results}),
    )
}
async fn unique(c: &Client, selector: Value) -> R<Value> {
    let r = call(c, "agent_find".into(), selector).await?;
    if r["complete"] != true || r["nodes"].as_array().is_none_or(|v| v.len() != 1) {
        return Err("Need one unambiguous element in a complete search".into());
    }
    Ok(r["nodes"][0].clone())
}
async fn action(c: &Client, mut args: Value) -> R<Value> {
    if !args.is_object() {
        return Err("Action object required".into());
    }
    args["require_foreground"] = json!(true);
    call(c, "agent_action".into(), args).await
}
async fn smart(x: &Access, c: &Client, a: &Value) -> R<Value> {
    if !a["selector"].is_null() {
        let node = unique(c, a["selector"].clone()).await?;
        let verb = if node["actions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|s| s == "invoke"))
        {
            "invoke"
        } else {
            "click"
        };
        return action(c, json!({"action":verb,"reference":node["reference"]})).await;
    }
    let point = if !a["template"].is_null() {
        let v = vision::locate(x, c, a, false).await?;
        if v["centers"].as_array().is_none_or(|p| p.len() != 1) {
            return Err("Expected one template match".into());
        }
        v["centers"][0].clone()
    } else {
        json!([a["x"], a["y"]])
    };
    let snap = call(c, "agent_snapshot".into(), json!({"limit":200})).await?;
    action(c,json!({"action":"click_at","reference":snap["id"],"x":point[0],"y":point[1],"coordinate_space":"window"})).await
}
async fn dialog(c: &Client, a: &Value) -> R<Value> {
    let path = string(a, "path")?;
    let field = unique(c, json!({"role":"textfield","automation_id":"1148"})).await;
    let field = match field {
        Ok(v) => v,
        Err(_) => unique(c, json!({"role":"textfield","automation_id":"1001"})).await?,
    };
    let commit = unique(c, json!({"role":"button","automation_id":"1"})).await?;
    let check = |n: &Value| {
        matches!(
            n["name"].as_str().unwrap_or("").replace('&', "").as_str(),
            "Open" | "Save" | "Открыть" | "Сохранить"
        )
    };
    if !check(&commit) {
        return Err("Expected Open or Save dialog".into());
    }
    let field = unique(
        c,
        json!({"role":"textfield","automation_id":field["automation_id"]}),
    )
    .await?;
    action(
        c,
        json!({"action":"set_value","reference":field["reference"],"value":path}),
    )
    .await?;
    if a["confirm"] != true {
        return Ok(json!({"filled":true,"submitted":false}));
    }
    let button = unique(c, json!({"role":"button","automation_id":"1"})).await?;
    if !check(&button) || button["name"] != commit["name"] {
        return Err("Dialog changed".into());
    }
    action(
        c,
        json!({"action":"invoke","reference":button["reference"]}),
    )
    .await
}
pub(super) async fn run(x: &Access, n: &str, a: &Value) -> R<Value> {
    if n == "agent_watch" {
        return watch(x, a).await;
    }
    if n == "agent_window_layout" {
        return layout(x, a).await;
    }
    let mut seq = a["sequence"].clone();
    if n == "agent_macro" {
        let mut m = x
            .server
            .extensions
            .macros
            .lock()
            .map_err(|_| "Macro busy")?;
        m.retain(|_, (epoch, _)| *epoch == x.epoch);
        let op = string(a, "operation")?;
        if op == "list" {
            return Ok(json!({"names":m.keys().collect::<Vec<_>>()}));
        }
        let name = string(a, "name")?;
        if name.len() > 80 {
            return Err("Name too long".into());
        }
        match op {
            "save" => {
                if m.len() >= 16 || seq.to_string().len() > 65536 || m.contains_key(name) {
                    return Err("Macro exists or storage limit exceeded".into());
                }
                crate::agent_sequence::validate(&seq)?;
                m.insert(name.to_owned(), (x.epoch, seq));
                return Ok(json!({"saved":name,"lifetime":"current desktop session"}));
            }
            "remove" => return Ok(json!({"removed":m.remove(name).is_some()})),
            "run" => seq = m.get(name).ok_or("No such macro")?.1.clone(),
            _ => return Err("Invalid macro operation".into()),
        }
    }
    let c = x.client(string(a, "session_id")?)?;
    let result = match n {
        "agent_smart_click" => smart(x, &c, a).await,
        "agent_focus_guard" => {
            let state = call(&c, "agent_window_info".into(), json!({})).await?;
            if a["input"].is_null() {
                return Ok(state);
            }
            if state["foreground"] != true {
                return Err("TARGET_NOT_FOREGROUND".into());
            }
            action(&c, a["input"].clone()).await
        }
        "agent_file_dialog" => dialog(&c, a).await,
        "agent_step" | "agent_macro" => {
            let (batch, mut args) = if seq.is_null() {
                (false, a["input"].clone())
            } else {
                (true, json!({"sequence":seq}))
            };
            if !args.is_object() || args.get("scope").is_some() {
                return Err("Window input required".into());
            }
            if !a["expect"].is_null() {
                args["expect"] = a["expect"].clone()
            }
            args["observe_after"] = a.get("observe_after").cloned().unwrap_or(json!("tree"));
            crate::agent_feedback::run(
                &c,
                if batch {
                    "agent_action_batch"
                } else {
                    "agent_action"
                }
                .into(),
                args,
                c.screenshots(),
            )
            .await
        }
        _ => vision::run(x, &c, n, a).await,
    };
    if !c.active() {
        return Err("Session revoked; inspect before retry".into());
    }
    result
}
