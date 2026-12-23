use super::*;
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path},
};
const LIMIT: usize = 64 << 20;
fn path<'a>(a: &'a Value, k: &str) -> R<&'a str> {
    let p = string(a, k)?;
    if !Path::new(p)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        || p.chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || p.contains(':')
        || Path::new(p).components().count() > 64
    {
        return Err("Use a relative workspace path".into());
    }
    Ok(p)
}
fn child(root: &str, rel: &str) -> String {
    if root.is_empty() {
        rel.into()
    } else if rel.is_empty() {
        root.into()
    } else {
        format!("{root}/{rel}")
    }
}
fn directory(a: &Value, k: &str) -> R<String> {
    if a[k] == "" || a[k] == "." {
        Ok(String::new())
    } else {
        Ok(path(a, k)?.into())
    }
}
type Tree = BTreeMap<String, Option<Vec<u8>>>;
fn scan(x: &Access, root: &str, remaining: &mut usize) -> R<Tree> {
    let w = &x.server.workspace;
    let mut tree = Tree::new();
    let mut pending = vec![String::new()];
    while let Some(rel) = pending.pop() {
        x.check()?;
        let p = child(root, &rel);
        if w.info(&p)?["kind"] == "file" {
            let data = w.artifact_bytes(&p, *remaining)?;
            *remaining -= data.len();
            tree.insert(rel, Some(data));
        } else {
            let (dir, _locks) = w.pinned_directory(&p)?;
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                if tree.len() + pending.len() >= 500 {
                    return Err("Tree exceeds 500 entries".into());
                }
                let name = entry
                    .map_err(|e| e.to_string())?
                    .file_name()
                    .into_string()
                    .map_err(|_| "Invalid filename")?;
                pending.push(child(&rel, &name));
            }
            tree.insert(rel, None);
        }
    }
    Ok(tree)
}
fn compare(x: &Access, a: &Value) -> R<Value> {
    let mut budget = LIMIT;
    let mut read = |key| {
        let p = directory(a, key)?;
        if x.server.workspace.info(&p)?["kind"] != "directory" {
            return Err("Expected directory".to_owned());
        }
        scan(x, &p, &mut budget)
    };
    let left = read("left")?;
    let right = read("right")?;
    let mut changed = Vec::new();
    let mut same = 0;
    for k in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        if k.is_empty() {
            continue;
        }
        let digest = |v: Option<&Option<Vec<u8>>>| {
            v.map(|v| {
                v.as_ref()
                    .map_or_else(|| "directory".to_owned(), |b| hash(b))
            })
        };
        let l = digest(left.get(k));
        let r = digest(right.get(k));
        if l == r {
            same += 1;
        } else {
            changed.push(json!({"path":k,"left":l,"right":r}));
        }
    }
    Ok(json!({"same":same,"differences":changed}))
}
fn duplicates(x: &Access, a: &Value) -> R<Value> {
    let p = directory(a, "path")?;
    if x.server.workspace.info(&p)?["kind"] != "directory" {
        return Err("Expected directory".into());
    }
    let mut groups = BTreeMap::new();
    let mut budget = LIMIT;
    for (name, bytes) in scan(x, &p, &mut budget)? {
        if let Some(bytes) = bytes {
            groups
                .entry((bytes.len(), hash(&bytes)))
                .or_insert_with(Vec::new)
                .push(child(&p, &name));
        }
    }
    let duplicates: Vec<_> = groups
        .into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|((size, h), files)| json!({"size_bytes":size,"sha256":h,"files":files}))
        .collect();
    Ok(json!({"groups":duplicates}))
}
fn copy(x: &Access, a: &Value) -> R<Value> {
    let src = path(a, "source")?;
    let dst = path(a, "destination")?;
    if Path::new(&dst.to_lowercase()).starts_with(src.to_lowercase()) {
        return Err("Cannot copy into the source".into());
    }
    let w = &x.server.workspace;
    if w.output_exists(dst)? {
        return Err("Destination already exists".into());
    }
    let mut budget = LIMIT;
    let tree = scan(x, src, &mut budget)?;
    for (i, (name, data)) in tree.iter().enumerate() {
        let p = child(dst, name);
        x.check()
            .and_then(|_| match data {
                Some(b) => w.create_output(x.mode, &p, b, LIMIT),
                None => w.mkdir(x.mode, &p),
            })
            .map_err(|e| format!("Stopped at {p} after {i} entries. Check destination: {e}"))?;
    }
    Ok(json!({"destination":dst,"entries":tree.len(),"bytes":LIMIT-budget}))
}
fn metadata(x: &Access, a: &Value) -> R<Value> {
    let p = path(a, "path")?;
    let w = &x.server.workspace;
    let mut v = w.info(p)?;
    if v["kind"] == "file" && v["size_bytes"].as_u64().is_some_and(|s| s <= LIMIT as u64) {
        let bytes = w.artifact_bytes(p, LIMIT)?;
        let (enc, body) = if bytes.len().is_multiple_of(2)
            && (bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]))
        {
            let le = bytes[0] == 255;
            let u: Vec<_> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| {
                    if le {
                        u16::from_le_bytes(c)
                    } else {
                        u16::from_be_bytes(c)
                    }
                })
                .collect();
            (
                if le { "UTF-16LE BOM" } else { "UTF-16BE BOM" },
                String::from_utf16(&u).ok(),
            )
        } else {
            let t = std::str::from_utf8(&bytes)
                .ok()
                .filter(|t| !t.contains('\0'));
            (
                if t.is_none() {
                    "binary or unknown"
                } else if bytes.starts_with(&[239, 187, 191]) {
                    "UTF-8 BOM"
                } else {
                    "UTF-8"
                },
                t.map(str::to_owned),
            )
        };
        v["encoding"] = json!(enc);
        if let Some(t) = body {
            let pairs = t.matches("\r\n").count();
            v["line_endings"] = json!({"crlf":pairs,"lf":t.matches('\n').count()-pairs,"cr":t.matches('\r').count()-pairs});
        }
    }
    Ok(v)
}
fn replace(x: &Access, a: &Value) -> R<Value> {
    let needle = string(a, "find")?;
    let replacement = a["replace"]
        .as_str()
        .filter(|s| s.len() <= 4096)
        .ok_or("Invalid replacement")?;
    let apply = a["apply"] == true;
    let mut edits = Vec::new();
    let mut files = Vec::new();
    let mut total = 0;
    for item in array(a, "files", 20)? {
        x.check()?;
        let p = path(item, "path")?;
        let w = &x.server.workspace;
        let (id, before) = if apply {
            (json!(string(item, "observation_id")?), w.read(p)?)
        } else {
            let (obs, t) = x
                .server
                .observations
                .lock()
                .map_err(|_| "Busy")?
                .issue(w, p, true)?;
            (obs["observation_id"].clone(), t.ok_or("Expected text")?)
        };
        let count = before.matches(needle).count();
        let len = before.len() - count * needle.len() + count * replacement.len();
        total += before.len() + len;
        if len > 1 << 20 || total > 8 << 20 || before.contains('\0') {
            return Err("Invalid text or change set too large".into());
        }
        if count == 0 || needle == replacement {
            continue;
        }
        let after = before.replace(needle, replacement);
        files.push(json!({"path":p,"observation_id":id,"matches":count,"before_sha256":hash(before.as_bytes()),"after_sha256":hash(after.as_bytes())}));
        edits.push(json!({"path":p,"expected":before,"text":after,"observation_id":id}));
    }
    if !edits.is_empty() {
        files::change(x, &json!({"edits":edits,"apply":apply}), false)?;
    }
    let mut result = json!({"applied":apply&&!edits.is_empty(),"files":files});
    if !apply && !files.is_empty() {
        let targets: Vec<_> = files
            .iter()
            .map(|v| json!({"path":v["path"],"observation_id":v["observation_id"]}))
            .collect();
        result["apply_args"] =
            json!({"apply":true,"files":targets,"find":needle,"replace":replacement});
    }
    Ok(result)
}
fn consume(x: &Access, p: &str, item: &Value) -> R<String> {
    x.server
        .observations
        .lock()
        .map_err(|_| "Busy")?
        .consume(x.mode, &x.server.workspace, p, item)?
        .ok_or_else(|| "Fresh observation_id required".into())
}
fn sync_files(x: &Access, a: &Value) -> R<Value> {
    let apply = a["apply"] == true;
    let w = &x.server.workspace;
    let mut files = Vec::new();
    let mut plan = Vec::new();
    let mut budget = LIMIT;
    let mut destinations = BTreeSet::new();
    for item in array(a, "files", 20)? {
        x.check()?;
        let src = path(item, "source")?;
        let dst = path(item, "destination")?;
        let data = w.artifact_bytes(src, budget)?;
        budget -= data.len();
        let h = hash(&data);
        if apply && item["source_sha256"] != h {
            return Err("Preview required or source changed".into());
        }
        let exists = w.output_exists(dst)?;
        let key = if exists {
            w.observed_path(dst)?
        } else {
            w.root().join(dst)
        };
        if !destinations.insert(key.to_string_lossy().to_lowercase()) {
            return Err("Duplicate destination".into());
        }
        let mut row = json!({"source":src,"destination":dst,"source_sha256":h,"action":"create"});
        let mut version = None;
        if exists {
            let prior = w.artifact_bytes(dst, budget)?;
            budget -= prior.len();
            if data == prior {
                row["action"] = json!("unchanged");
                files.push(row);
                continue;
            }
            row["action"] = json!("update");
            if apply {
                let observed = consume(x, dst, item)?;
                if observed != w.observe_file(dst, false)?.1 {
                    return Err("Destination changed".into());
                }
                version = Some(observed);
            } else {
                row["observation_id"] = x
                    .server
                    .observations
                    .lock()
                    .map_err(|_| "Busy")?
                    .issue(w, dst, false)?
                    .0["observation_id"]
                    .clone();
            }
        } else if item.get("observation_id").is_some() {
            return Err("Destination disappeared".into());
        }
        files.push(row);
        plan.push((dst, data, version));
    }
    if apply {
        for (i, (dst, data, version)) in plan.iter().enumerate() {
            x.check()
                .and_then(|_| match version {
                    None => w.create_output(x.mode, dst, data, LIMIT),
                    Some(v) => w.sync_observed(x.mode, dst, data, v),
                })
                .map_err(|e| format!("Stopped at {dst} after {i} writes: {e}"))?;
        }
    }
    let mut result = json!({"applied":apply&&!plan.is_empty(),"files":files});
    if !apply && !plan.is_empty() {
        let targets: Vec<_> = files
            .iter_mut()
            .filter(|v| v["action"] != "unchanged")
            .map(|v| {
                v.as_object_mut().unwrap().remove("action");
                v.clone()
            })
            .collect();
        result["apply_args"] = json!({"apply":true,"files":targets});
    }
    Ok(result)
}

fn recycle(x: &Access, a: &Value) -> R<Value> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let p = path(a, "path")?;
    if a["confirm"] != true {
        return Err("Set confirm=true and confirm locally".into());
    }
    let w = &x.server.workspace;
    let version = consume(x, p, a)?;
    let (actual, v, _) = w.observe_file(p, false)?;
    if v != version {
        return Err("File changed".into());
    }
    let full = actual
        .to_str()
        .ok_or("Invalid file name")?
        .strip_prefix(r"\\?\")
        .ok_or("Local paths only")?
        .to_owned();
    if full.len() >= 260
        || !full.as_bytes()[0].is_ascii_alphabetic()
        || full.as_bytes().get(1..3) != Some(b":\\")
    {
        return Err("Short local drive paths only".into());
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let root = wide(&full[..3]);
    if unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) } != 3 {
        return Err("Fixed local drive required".into());
    }
    let question = wide(&format!(
        "Переместить файл в корзину?\nMove this file to the Recycle Bin?\n\n{full}"
    ));
    let started = Instant::now();
    if cfg!(test)
        || unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                question.as_ptr(),
                wide("locMCP").as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_TOPMOST,
            )
        } != IDYES
        || started.elapsed() > Duration::from_secs(60)
    {
        return Err("Cancelled or confirmation expired".into());
    }
    x.check()?;
    let parent = Path::new(p)
        .parent()
        .and_then(Path::to_str)
        .ok_or("Invalid parent")?;
    let _pinned = w.pinned_directory(parent)?;
    let (current, v, _) = w.observe_file(p, false)?;
    if actual != current || v != version {
        return Err("File changed during confirmation".into());
    }
    recycle_shell(&wide(&full), &root).map_err(|e| e.to_string())?;
    Ok(json!({"recycled":true,"path":p}))
}
fn recycle_shell(path: &[u16], root: &[u16]) -> windows::core::Result<()> {
    use windows::{
        Win32::{System::Com::*, UI::Shell::*},
        core::PCWSTR,
    };
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = Com;
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info)?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOFX_EARLYFAILURE
                | FOF_ALLOWUNDO
                | FOF_NO_UI
                | FOF_WANTNUKEWARNING,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        op.DeleteItem(&item, None)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x800704c7u32 as i32,
            )));
        }
        Ok(())
    }
}
pub(super) fn run(x: &Access, n: &str, a: &Value) -> R<Value> {
    match n {
        "workspace_metadata" => metadata(x, a),
        "workspace_copy" => copy(x, a),
        "workspace_compare" => compare(x, a),
        "workspace_find_duplicates" => duplicates(x, a),
        "workspace_replace_all" => replace(x, a),
        "workspace_sync" => sync_files(x, a),
        "workspace_delete" => recycle(x, a),
        _ => Err("Unknown operation".into()),
    }
}
