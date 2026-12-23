use super::*;
use std::io::{Cursor, Read, Write};

fn checkpoint(x: &Access, id: &str, path: &str) -> R<String> {
    x.server
        .extensions
        .checkpoints
        .lock()
        .map_err(|_| "Busy")?
        .get(id)
        .filter(|(m, _)| *m == x.mode)
        .and_then(|(_, data)| data.get(path))
        .cloned()
        .ok_or("Unknown checkpoint, mode or file".into())
}

pub(super) fn change(x: &Access, a: &Value, restore: bool) -> R<Value> {
    let apply = a["apply"] == true;
    let mut changes = Vec::new();
    let mut paths = Vec::new();
    let mut size = 0;
    for item in array(a, if restore { "files" } else { "edits" }, 20)? {
        let name = string(item, "path")?;
        let (w, p) = x.target(name)?;
        let (current, version, text) = w.observe_file(&p, true)?;
        let before = text.ok_or("Expected text")?;
        if paths.contains(&current) {
            return Err("Duplicate target".into());
        }
        paths.push(current);
        let after = if restore {
            checkpoint(x, string(a, "checkpoint_id")?, name)?
        } else {
            if item["expected"].as_str() != Some(&before) {
                return Err(format!("Conflict in {name}"));
            }
            item["text"].as_str().ok_or("Missing text")?.to_owned()
        };
        size += before.len() + after.len();
        if after.len() > 1 << 20 || size > 8 << 20 {
            return Err("Change set too large".into());
        }
        if apply {
            let observed = x
                .server
                .observations
                .lock()
                .map_err(|_| "Busy")?
                .consume(x.mode, &w, &p, item)?;
            if observed.is_some_and(|v| v != version) {
                return Err("File changed".into());
            }
        }
        changes.push((w, p, before, after, version));
    }
    let summary:Vec<_>=changes.iter().map(|(_,p,b,t,_)|json!({"path":p,"before":hash(b.as_bytes()),"after":hash(t.as_bytes())})).collect();
    if apply {
        for (i, (w, p, b, t, v)) in changes.iter().enumerate() {
            if let Err(error) = x
                .check()
                .and_then(|_| w.edit_observed(x.mode, p, b, t, Some(v)))
            {
                let mut failed = Vec::new();
                for (w, p, b, t, _) in changes[..i].iter().rev() {
                    if x.check().and_then(|_| w.edit(x.mode, p, t, b)).is_err() {
                        failed.push(p)
                    }
                }
                return Err(format!(
                    "Stopped at {p}: {error}. Verify this file. Rollback failures: {failed:?}"
                ));
            }
        }
    }
    Ok(json!({"applied":apply,"changes":summary}))
}
fn safe_member(raw: &str) -> R<String> {
    let name = raw.replace('\\', "/");
    if name.is_empty()
        || name.len() > 2048
        || name.split('/').count() > 32
        || name.split('/').any(|p| {
            p.is_empty()
                || p.ends_with(['.', ' '])
                || p.contains([':', '\0'])
                || p.eq_ignore_ascii_case(".git")
        })
    {
        return Err("Invalid archive path".into());
    }
    Ok(name)
}
fn archive(x: &Access, a: &Value) -> R<Value> {
    let path = string(a, "path")?;
    let mut left = 32 << 20;
    let mut names = std::collections::HashSet::new();
    let err = |e: zip::result::ZipError| e.to_string();
    match string(a, "operation")? {
        "create" => {
            if !path.to_ascii_lowercase().ends_with(".zip") {
                return Err("Expected .zip".into());
            }
            let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for entry in array(a, "paths", 256)? {
                let n = safe_member(entry.as_str().ok_or("File path required")?)?;
                if !names.insert(n.to_lowercase()) {
                    return Err("Duplicate member".into());
                }
                let (w, p) = x.target(&n)?;
                let bytes = w.artifact_bytes(&p, left)?;
                left -= bytes.len();
                out.start_file(n, zip::write::SimpleFileOptions::default())
                    .map_err(err)?;
                out.write_all(&bytes).map_err(|e| e.to_string())?;
            }
            x.write(path, &out.finish().map_err(err)?.into_inner())
        }
        "extract" => {
            let (w, p) = x.target(path)?;
            let bytes = w.artifact_bytes(&p, 64 << 20)?;
            let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
            if z.len() > 256 {
                return Err("Too many members".into());
            }
            z.validate_header_consistency().map_err(err)?;
            let (dest, base) = x.target(string(a, "destination")?)?;
            let mut files = Vec::new();
            let mut dirs = std::collections::BTreeSet::new();
            for i in 0..z.len() {
                let entry = z.by_index(i).map_err(err)?;
                if entry.is_symlink() || entry.size() > left as u64 {
                    return Err("Invalid member or ZIP exceeds 32 MiB".into());
                }
                let raw = entry.name().map_err(err)?.into_owned();
                let is_dir = entry.is_dir();
                let n = safe_member(if is_dir {
                    raw.trim_end_matches(['/', '\\'])
                } else {
                    &raw
                })?;
                if !names.insert(n.to_lowercase()) {
                    return Err("Duplicate path".into());
                }
                for (at, _) in n.match_indices('/') {
                    dirs.insert(n[..at].to_owned());
                }
                if is_dir {
                    dirs.insert(n);
                    continue;
                }
                let mut data = Vec::new();
                entry
                    .take(left as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(|e| e.to_string())?;
                if data.len() > left {
                    return Err("Archive size exceeded".into());
                }
                left -= data.len();
                files.push((n, data));
            }
            if dirs.len() > 512
                || files
                    .iter()
                    .any(|(n, _)| dirs.iter().any(|d| d.eq_ignore_ascii_case(n)))
            {
                return Err("Invalid directory structure".into());
            }
            x.check()?;
            dest.mkdir(x.mode, &base)?;
            for d in dirs {
                x.check()?;
                dest.mkdir(x.mode, &format!("{base}/{d}"))?;
            }
            for (n, b) in &files {
                x.check()?;
                dest.create_output(x.mode, &format!("{base}/{n}"), b, 32 << 20)?;
            }
            Ok(json!({"files":files.len(),"destination":base}))
        }
        _ => Err("Expected create or extract".into()),
    }
}
fn diagnostics(text: &str) -> Value {
    let mut rows = Vec::new();
    let mut truncated = false;
    for line in text.lines() {
        if rows.len() >= 200 {
            truncated = true;
            break;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line)
            && v["reason"] == "compiler-message"
        {
            let m = &v["message"];
            let p = &m["spans"][0];
            rows.push(json!({"level":m["level"],"message":m["message"],"code":m["code"]["code"],"path":p["file_name"],"line":p["line_start"]}));
            continue;
        }
        let lower = line.to_lowercase();
        if let Some(k) = [
            "test result:",
            "failed",
            "error",
            "warning",
            "ошибка",
            "предупреждение",
        ]
        .into_iter()
        .find(|k| lower.contains(k))
        {
            rows.push(json!({"level":k,"message":line.chars().take(1024).collect::<String>()}))
        }
    }
    json!({"diagnostics":rows,"truncated":truncated})
}
pub(super) fn run(x: &Access, n: &str, a: &Value) -> R<Value> {
    match n {
        "workspace_tree" => {
            let (w, root) = x.target(a["path"].as_str().unwrap_or(""))?;
            let mut stack = vec![(root, 0)];
            let depth = num(a, "depth", 4, 12)?;
            let mut entries = Vec::new();
            let mut truncated = false;
            while let Some((p, d)) = stack.pop() {
                x.check()?;
                let items = w.list(&p)?;
                truncated |= items.len() == 500;
                for item in items {
                    let name = item.trim_end_matches('/');
                    if [
                        ".git",
                        "target",
                        "node_modules",
                        ".venv",
                        "__pycache__",
                        "dist",
                    ]
                    .contains(&name)
                        || a["exclude"]
                            .as_array()
                            .is_some_and(|v| v.iter().any(|s| s == name))
                    {
                        continue;
                    }
                    let path = if p.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{p}/{name}")
                    };
                    let dir = item.ends_with('/');
                    if dir && d < depth {
                        stack.push((path.clone(), d + 1))
                    }
                    entries.push(json!({"path":path,"directory":dir}));
                    if entries.len() >= 1000 {
                        truncated = true;
                        stack.clear();
                        break;
                    }
                }
            }
            Ok(json!({"entries":entries,"truncated":truncated}))
        }
        "workspace_checkpoint" => {
            let mut data = BTreeMap::new();
            let mut total = 0;
            for path in array(a, "paths", 20)? {
                let name = path.as_str().ok_or("Expected path")?;
                let (w, p) = x.target(name)?;
                let t = w.read(&p)?;
                total += t.len();
                if total > 4 << 20 {
                    return Err("Checkpoint exceeds 4 MiB".into());
                }
                data.insert(name.to_owned(), t);
            }
            let mut store = x.server.extensions.checkpoints.lock().map_err(|_| "Busy")?;
            if store.len() >= 8 {
                return Err("Eight checkpoints retained. Disconnect to clear.".into());
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            store.insert(id.clone(), (x.mode, data));
            Ok(json!({"checkpoint_id":id,"bytes":total,"lifetime":"server session"}))
        }
        "workspace_restore" | "workspace_patch" => change(x, a, n == "workspace_restore"),
        "workspace_diff" => {
            let name = string(a, "path")?;
            let (w, p) = x.target(name)?;
            let current = w.read(&p)?;
            let (old, new) = if let Some(text) = a["text"].as_str() {
                (current, text.to_string())
            } else {
                (checkpoint(x, string(a, "checkpoint_id")?, name)?, current)
            };
            let mut left = old.split_inclusive('\n');
            let mut right = new.split_inclusive('\n');
            let mut lines = Vec::new();
            let mut count = 0;
            for i in 1.. {
                let (b, t) = (left.next(), right.next());
                if b.is_none() && t.is_none() {
                    break;
                }
                if b != t {
                    count += 1;
                    if lines.len() < 100 {
                        let clip = |s: &str| s.chars().take(500).collect::<String>();
                        lines.push(json!({"line":i,"before":b.map(clip),"after":t.map(clip)}))
                    }
                }
            }
            Ok(json!({"changed_lines":count,"lines":lines}))
        }
        "workspace_hash" => {
            let (w, p) = x.target(string(a, "path")?)?;
            let digest = hash(&w.artifact_bytes(&p, 64 << 20)?);
            Ok(
                json!({"sha256":digest,"matches":a["sha256"].as_str().map(|h|digest.eq_ignore_ascii_case(h))}),
            )
        }
        "workspace_archive" => archive(x, a),
        "project_diagnostics" => Ok(diagnostics(a["text"].as_str().ok_or("Missing output")?)),
        _ => Err("Unsupported command".into()),
    }
}
