use crate::policy::{Mode, Workspace};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, String>;
const LIMIT: usize = 128;
const ROOM_LIMIT: usize = 32;
const STORE_LIMIT: usize = 8 * 1024 * 1024;
const FILE_LIMIT: usize = 64 * 1024 * 1024;
const ARTIFACT_BUDGET: usize = 512 * 1024 * 1024;
const CHUNK_LIMIT: usize = 256 * 1024;
#[derive(Default)]
pub(crate) struct Registry;
#[derive(Serialize, Deserialize)]
struct Artifact {
    owner: String,
    meta: Value,
}
type Artifacts = BTreeMap<String, Artifact>;
const ARTIFACT_INDEX: &str = "00000000000000000000000000000000.json";
#[derive(Serialize, Deserialize)]
struct Room {
    label: String,
    #[serde(default)]
    room_id: String,
    #[serde(default)]
    additional_keys: Vec<String>,
    tasks: BTreeMap<String, Value>,
}
#[derive(Default, Serialize, Deserialize)]
struct Store {
    rooms: BTreeMap<String, Room>,
}
fn field<'a>(args: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.contains('\0'))
        .ok_or_else(|| format!("Invalid {key}"))
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn write(mode: Mode) -> Result<()> {
    if mode.can_write() {
        Ok(())
    } else {
        Err("Write or higher required".into())
    }
}
fn safe_dir(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.to_string()),
    }
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err("Unsafe task directory".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("Redirected task directory".into());
        }
    }
    Ok(())
}
fn store(workspace: &Workspace) -> Result<(Workspace, String)> {
    scoped_store(workspace, "task-rooms-v1")
}
pub(crate) fn scoped_store(workspace: &Workspace, folder: &str) -> Result<(Workspace, String)> {
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
        .join("locMCP");
    #[cfg(not(windows))]
    let base = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?).join(".locmcp");
    safe_dir(&base)?;
    let dir = base.join(folder);
    safe_dir(&dir)?;
    let root = workspace.root().to_str().ok_or("Non-Unicode workspace")?;
    let key = hash(root.as_bytes());
    Ok((
        Workspace::internal_store(&dir)?,
        format!("{}.json", &key[..32]),
    ))
}
fn room_key(args: &Value) -> Result<String> {
    let key = field(args, "room_key", 64)?;
    if key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid room capability".into());
    }
    Ok(hash(key.as_bytes()))
}
fn task_op(tasks: &mut BTreeMap<String, Value>, mode: Mode, args: &Value) -> Result<(Value, bool)> {
    match args["operation"].as_str().unwrap_or("") {
        "list" => Ok((json!({"tasks":tasks.values().collect::<Vec<_>>()}), false)),
        "get" => Ok((
            tasks
                .get(field(args, "id", 64)?)
                .cloned()
                .ok_or("Unknown task")?,
            false,
        )),
        "create" => {
            write(mode)?;
            if tasks.len() >= LIMIT {
                return Err("Task limit reached; remove completed tasks".into());
            }
            let id = id();
            let mut steps = Vec::new();
            if !args["steps"].is_null() {
                let raw = args["steps"]
                    .as_array()
                    .filter(|v| v.len() <= 64)
                    .ok_or("Invalid steps")?;
                for step in raw {
                    steps.push(json!({"id":uuid::Uuid::new_v4().simple().to_string(),"title":field(step,"title",256)?,"status":"pending","evidence":[]}));
                }
            }
            let task = json!({"id":id,"title":field(args,"title",256)?,"status":"pending","note":"","revision":0,"updated_unix":now(),"checkpoints":[],"steps":steps,"final_review":null});
            tasks.insert(id, task.clone());
            Ok((task, true))
        }
        "update" | "checkpoint" | "resume" => {
            write(mode)?;
            let op = args["operation"].as_str().unwrap();
            let task = tasks
                .get_mut(field(args, "id", 64)?)
                .ok_or("Unknown task")?;
            if task["revision"].as_u64() != args["revision"].as_u64() {
                return Err("Task revision conflict; get current task first".into());
            }
            let status = if op == "resume" {
                "running"
            } else if op == "checkpoint" && args["status"].is_null() {
                task["status"].as_str().unwrap_or("pending")
            } else {
                field(args, "status", 32)?
            };
            if !matches!(
                status,
                "pending" | "running" | "blocked" | "completed" | "failed" | "cancelled"
            ) {
                return Err("Invalid task status".into());
            }
            if op == "resume"
                && !matches!(
                    task["status"].as_str(),
                    Some("running" | "pending" | "blocked" | "failed")
                )
            {
                return Err("Task cannot be resumed in its current state".into());
            }
            if status == "completed" {
                return Err(
                    "Use final_review and complete; direct completion is not allowed".into(),
                );
            }
            if task["status"] == "completed" {
                return Err("Completed task is immutable".into());
            }
            let note = if args["note"].is_null() {
                task["note"].as_str().unwrap_or("").to_owned()
            } else {
                args["note"]
                    .as_str()
                    .filter(|v| v.len() <= 4096 && !v.contains('\0'))
                    .ok_or("Invalid note")?
                    .to_owned()
            };
            let rev = task["revision"]
                .as_u64()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("Revision exhausted")?;
            task["status"] = json!(status);
            task["final_review"] = Value::Null;
            task["note"] = json!(note);
            task["revision"] = json!(rev);
            task["updated_unix"] = json!(now());
            if op == "checkpoint" {
                let summary = field(args, "summary", 4096)?;
                let checkpoints = task["checkpoints"]
                    .as_array_mut()
                    .ok_or("Invalid checkpoint history")?;
                if checkpoints.len() >= 32 {
                    checkpoints.remove(0);
                }
                checkpoints.push(json!({"revision":rev,"summary":summary,"time_unix":now()}));
            }
            Ok((task.clone(), true))
        }
        "step_update" | "final_review" | "complete" => {
            write(mode)?;
            let op = args["operation"].as_str().unwrap();
            let task = tasks
                .get_mut(field(args, "id", 64)?)
                .ok_or("Unknown task")?;
            let old = task["revision"].as_u64().ok_or("Invalid task revision")?;
            if args["revision"].as_u64() != Some(old) {
                return Err("Task revision conflict".into());
            }
            if task["status"] == "completed" {
                return Err("Completed task is immutable".into());
            }
            let mut next = task.clone();
            let revision = old.checked_add(1).ok_or("Revision exhausted")?;
            if next["steps"].is_null() {
                next["steps"] = json!([]);
            }
            if op == "step_update" {
                let step_id = field(args, "step_id", 64)?;
                let status = field(args, "step_status", 32)?;
                if !matches!(
                    status,
                    "pending" | "running" | "blocked" | "completed" | "failed"
                ) {
                    return Err("Invalid step status".into());
                }
                let evidence = string_list(args, "evidence")?;
                if status == "completed" && evidence.is_empty() {
                    return Err("Completed step requires evidence".into());
                }
                let step = next["steps"]
                    .as_array_mut()
                    .and_then(|v| v.iter_mut().find(|s| s["id"] == step_id))
                    .ok_or("Unknown step")?;
                step["status"] = json!(status);
                step["evidence"] = json!(evidence);
                next["final_review"] = Value::Null;
            } else if op == "final_review" {
                let status = field(args, "review_status", 16)?;
                if !matches!(status, "pass" | "failed") {
                    return Err("Invalid review status".into());
                }
                let risks = string_list(args, "open_risks")?;
                let missing = string_list(args, "missing_checks")?;
                let evidence = string_list(args, "evidence")?;
                if status == "pass"
                    && (!risks.is_empty()
                        || !missing.is_empty()
                        || evidence.is_empty()
                        || !steps_done(&next))
                {
                    return Err("Review cannot pass: incomplete steps, missing evidence/checks or open risks".into());
                }
                next["final_review"] = json!({"status":status,"summary":field(args,"summary",4096)?,"evidence":evidence,"open_risks":risks,"missing_checks":missing,"reviewed_unix":now(),"reviewed_revision":revision});
            } else {
                if next["final_review"]["status"] != "pass"
                    || next["final_review"]["reviewed_revision"].as_u64() != Some(old)
                    || !steps_done(&next)
                {
                    return Err(
                        "Task requires a current passing final review and completed steps".into(),
                    );
                }
                next["status"] = json!("completed");
            }
            next["revision"] = json!(revision);
            next["updated_unix"] = json!(now());
            *task = next.clone();
            Ok((next, true))
        }
        "remove" => {
            write(mode)?;
            tasks.remove(field(args, "id", 64)?).ok_or("Unknown task")?;
            Ok((json!({"removed":true}), true))
        }
        _ => Err("Invalid task operation".into()),
    }
}
fn string_list(args: &Value, key: &str) -> Result<Vec<String>> {
    if args[key].is_null() {
        return Ok(Vec::new());
    }
    args[key]
        .as_array()
        .filter(|v| v.len() <= 64)
        .ok_or_else(|| format!("Invalid {key}"))?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid {key}"))
        })
        .collect()
}
fn steps_done(task: &Value) -> bool {
    task["steps"].as_array().is_some_and(|v| {
        v.iter().all(|s| {
            s["status"] == "completed" && s["evidence"].as_array().is_some_and(|e| !e.is_empty())
        })
    })
}
impl Registry {
    pub(crate) fn clear_connection(&mut self) {}
    pub fn task(&mut self, workspace: &Workspace, mode: Mode, args: &Value) -> Result<Value> {
        let op = args["operation"].as_str().unwrap_or("");
        let compact = args
            .get("compact")
            .map(|v| v.as_bool().ok_or("Invalid compact"))
            .transpose()?
            .unwrap_or(false);
        if op == "list" && args["room_key"].is_null() {
            return Ok(
                json!({"tasks":[],"note":"Create or reattach a private room and provide its room_key."}),
            );
        }
        if !op.starts_with("room_")
            && !op.starts_with("context_")
            && op != "create"
            && args["room_key"].is_null()
        {
            return Err("A private room_key is required".into());
        }
        let (store, name) = store(workspace)?;
        store.state_transaction(&name,STORE_LIMIT,|old|{
            let mut state:Store=match old{Some(bytes)=>serde_json::from_slice(&bytes).map_err(|_|"Task store invalid; no overwrite")?,None=>Store::default()};
            let (mut result,changed)=match op{
                "create" if args["room_key"].is_null()=>{
                    write(mode)?;
                    if state.rooms.len()>=ROOM_LIMIT{return Err("Workspace room limit reached (32)".into());}
                    let label=if args["label"].is_null(){field(args,"title",256)?}else{field(args,"label",256)?}.to_owned();
                    let key=format!("{}{}",id(),id());
                    let room_id=id();
                    let mut room=Room{label:label.clone(),room_id:room_id.clone(),additional_keys:Vec::new(),tasks:BTreeMap::new()};
                    let (mut task,_)=task_op(&mut room.tasks,mode,args)?;
                    task["room_key"]=json!(key);
                    task["room_id"]=json!(room_id);
                    task["label"]=json!(label);
                    state.rooms.insert(hash(key.as_bytes()),room);
                    (task,true)
                }
                "room_create"|"context_create"=>{
                    write(mode)?;
                    if state.rooms.len()>=ROOM_LIMIT{return Err("Workspace room limit reached (32)".into());}
                    let label=field(args,"label",256)?.to_owned();
                    let key=format!("{}{}",id(),id());
                    let digest=hash(key.as_bytes());
                    let room_id=id();
                    state.rooms.insert(digest,Room{label:label.clone(),room_id:room_id.clone(),additional_keys:Vec::new(),tasks:BTreeMap::new()});
                    (json!({"room_key":key,"room_id":room_id,"label":label,"note":"Save this capability privately; provide it on every room call. No automatic execution."}),true)
                }
                "context_discover"=>{
                    let mut migrated=false;
                    for room in state.rooms.values_mut(){if room.room_id.is_empty(){room.room_id=id();migrated=true;}}
                    (json!({"rooms":state.rooms.values().map(|r|json!({"room_id":r.room_id,"label":r.label,"task_count":r.tasks.len()})).collect::<Vec<_>>()}),migrated)
                }
                "context_reattach"=>{
                    write(mode)?;
                    let room_id=args["room_id"].as_str();let task_id=args["task_id"].as_str();
                    if room_id.is_some()==task_id.is_some(){return Err("Provide exactly one room_id or task_id".into());}
                    let label=field(args,"label",256)?;
                    let room=state.rooms.values_mut().find(|r|r.label==label&&((room_id.is_some_and(|v|!v.is_empty()&&r.room_id==v))||task_id.is_some_and(|v|r.tasks.contains_key(v)))).ok_or("Unknown recovery target or label")?;
                    if room.room_id.is_empty(){room.room_id=id();}
                    let key=format!("{}{}",id(),id());
                    if room.additional_keys.len()>=7{room.additional_keys.remove(0);}
                    room.additional_keys.push(hash(key.as_bytes()));
                    (json!({"room_key":key,"room_id":room.room_id,"label":room.label,"tasks":room.tasks.values().collect::<Vec<_>>()}),true)
                }
                _=>{
                    let key=room_key(args)?;
                    let primary=state.rooms.iter().find(|(k,r)|**k==key||r.additional_keys.contains(&key)).map(|(k,_)|k.clone()).ok_or("Unknown room or capability")?;
                    let room=state.rooms.get_mut(&primary).ok_or("Unknown room")?;
                    match op{
                        "room_reattach"=>{
                            if field(args,"label",256)?!=room.label{return Err("Room label mismatch".into());}
                            (json!({"label":room.label,"tasks":room.tasks.values().collect::<Vec<_>>(),"note":"Review checkpoints and verify filesystem before resuming; no process is restarted."}),false)
                        }
                        "room_remove"=>{
                            write(mode)?;
                            if field(args,"label",256)?!=room.label{return Err("Room label mismatch".into());}
                            state.rooms.remove(&primary);
                            (json!({"removed":true}),true)
                        }
                        _=>{let (mut result,changed)=task_op(&mut room.tasks,mode,args)?;result["room_id"]=json!(room.room_id);(result,changed)}
                    }
                }
            };
            if compact && matches!(op,"update"|"checkpoint"|"resume"|"step_update"|"final_review"|"complete") {
                if op=="step_update" {
                    result["step_id"]=args["step_id"].clone();
                    result["step_status"]=args["step_status"].clone();
                }
                if let Some(obj)=result.as_object_mut(){
                    obj.retain(|k,_|matches!(k.as_str(),"id"|"room_id"|"revision"|"status"|"updated_unix"|"step_id"|"step_status"|"final_review"));
                }
            }
            result["lifetime"]=json!("workspace_persistent");
            let bytes=if changed{Some(serde_json::to_vec(&state).map_err(|e|e.to_string())?)}else{None};
            Ok((result,bytes))
        })
    }
    pub fn artifact(&mut self, workspace: &Workspace, mode: Mode, args: &Value) -> Result<Value> {
        self.artifact_action(workspace, mode, args, None)
    }
    pub(crate) fn publish_generated(
        &mut self,
        workspace: &Workspace,
        mode: Mode,
        data: &[u8],
        label: &str,
    ) -> Result<Value> {
        self.artifact_action(
            workspace,
            mode,
            &json!({"operation":"publish","label":label,"path":label}),
            Some(data),
        )
    }
    fn artifact_action(
        &mut self,
        workspace: &Workspace,
        mode: Mode,
        args: &Value,
        generated: Option<&[u8]>,
    ) -> Result<Value> {
        let (store, owner) = artifact_store(workspace)?;
        sweep_store(&store)?;
        let result = store.state_transaction(ARTIFACT_INDEX,STORE_LIMIT,|old|{
            let mut all:Artifacts=match old{Some(bytes)=>serde_json::from_slice(&bytes).map_err(|_|"Invalid artifact index; no overwrite")?,None=>BTreeMap::new()};
            for (id,a) in &all{
                if !valid_id(id)||a.meta["id"]!=*id||a.meta["size_bytes"].as_u64().is_none_or(|n|n>FILE_LIMIT as u64)||a.meta["expires_unix"].as_u64().is_none(){return Err("Invalid artifact index".into());}
            }
            let op=args["operation"].as_str().unwrap_or("");
            let mut changed=false;
            let value=match op{
                "list"=>json!({"artifacts":all.values().filter(|a|a.owner==owner).map(|a|&a.meta).collect::<Vec<_>>(),"lifetime":"workspace_persistent","immutable_snapshot":true}),
                "publish"|"register"=>{
                    write(mode)?;
                    if all.len()>=LIMIT{return Err("Artifact limit reached".into());}
                    let path=field(args,"path",4096)?;let label=field(args,"label",256)?;
                    let seconds=if args["retention_seconds"].is_null(){86400}else{args["retention_seconds"].as_u64().filter(|n|(60..=604800).contains(n)).ok_or("Invalid retention_seconds")?};
                    let used=all.values().map(|a|a.meta["size_bytes"].as_u64().unwrap() as usize).sum::<usize>();
                    let id=id();
                    let budget=FILE_LIMIT.min(ARTIFACT_BUDGET.saturating_sub(used));
                    let (mut metadata,(size,digest))=if let Some(data)=generated {
                        let metadata=match label {
                            "agent_trace.json" => json!({"source":"agent_trace","mime_type":"application/json"}),
                            "agent_trace.html" => json!({"source":"agent_trace","mime_type":"text/html"}),
                            "agent_trace.jsonl" => json!({"source":"agent_trace","mime_type":"application/x-ndjson"}),
                            _ => json!({"source":"generated_screenshot","mime_type":"image/png"}),
                        };
                        (metadata,store.store_generated_artifact(&format!("{id}.blob"),data,budget)?)
                    } else {
                        (workspace.info(path)?,workspace.copy_artifact(path,&store,&format!("{id}.blob"),budget)?)
                    };
                    metadata["size_bytes"]=json!(size);
                    let meta=json!({"id":id,"path":path,"label":label,"metadata":metadata,"size_bytes":size,"sha256":digest,"expires_unix":now()+seconds,"immutable_snapshot":true,"lifetime":"workspace_persistent"});
                    all.insert(id,Artifact{owner:owner.clone(),meta:meta.clone()});changed=true;meta
                }
                "get"|"read"|"remove"|"delete"|"transfer"=>{
                    let id=field(args,"id",64)?;
                    let a=all.get(id).filter(|a|a.owner==owner && a.meta["expires_unix"].as_u64().is_some_and(|n|n>now())).ok_or("Unknown or expired artifact")?;
                    let size=a.meta["size_bytes"].as_u64().unwrap() as usize;
                    let digest=a.meta["sha256"].as_str().ok_or("Invalid artifact digest")?;
                    match op{
                        "get"=>{store.verified_artifact_chunk(&format!("{id}.blob"),size,digest,0,0)?;a.meta.clone()}
                        "transfer"=>{store.verified_artifact_chunk(&format!("{id}.blob"),size,digest,0,0)?;json!({"artifact":a.meta,"transport":"authenticated_mcp","read_tool":"artifact_manage","operation":"read","encoding":"base64","chunk_bytes":65536,"max_chunk_bytes":CHUNK_LIMIT,"offset":0,"size_bytes":size,"sha256":digest})}
                        "read"=>{
                            let offset=if args["offset"].is_null(){0}else{usize::try_from(args["offset"].as_u64().ok_or("Invalid offset")?).map_err(|_|"Invalid offset")?};
                            let length=if args["length"].is_null(){65536}else{args["length"].as_u64().filter(|n|(1..=CHUNK_LIMIT as u64).contains(n)).ok_or("Invalid length")? as usize};
                            let chunk=store.verified_artifact_chunk(&format!("{id}.blob"),size,digest,offset,length)?;
                            let end=offset+chunk.len();let encoding=args["encoding"].as_str().unwrap_or("base64");
                            let data=match encoding{"base64"=>STANDARD.encode(&chunk),"utf8"=>std::str::from_utf8(&chunk).map_err(|_|"Chunk is not complete UTF-8; use base64")?.to_owned(),_=>return Err("Invalid encoding".into())};
                            json!({"id":id,"encoding":encoding,"data":data,"offset":offset,"next_offset":end,"eof":end==size,"size_bytes":size,"sha256":digest,"chunk_sha256":hash(&chunk)})
                        }
                        _=>{write(mode)?;all.remove(id);changed=true;json!({"removed":true,"file_deleted":false})}
                    }
                }
                _=>return Err("Invalid artifact operation".into())
            };
            Ok((value,if changed{Some(serde_json::to_vec(&all).map_err(|e|e.to_string())?)}else{None}))
        });
        if result.is_ok() && matches!(args["operation"].as_str(), Some("remove" | "delete")) {
            let _ = sweep_store(&store);
        }
        result
    }
}
fn sweep_store(store: &Workspace) -> Result<()> {
    store.state_transaction(ARTIFACT_INDEX, STORE_LIMIT, |old| {
        let mut all: Artifacts = match old {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid artifact index; no overwrite")?,
            None => BTreeMap::new(),
        };
        for (id, a) in &all {
            if !valid_id(id)
                || a.meta["id"] != *id
                || a.meta["expires_unix"].as_u64().is_none()
                || a.meta["size_bytes"]
                    .as_u64()
                    .is_none_or(|n| n > FILE_LIMIT as u64)
            {
                return Err("Invalid artifact index".into());
            }
        }
        let before = all.len();
        all.retain(|_, a| a.meta["expires_unix"].as_u64().unwrap() > now());
        Ok((
            (),
            if before != all.len() {
                Some(serde_json::to_vec(&all).map_err(|e| e.to_string())?)
            } else {
                None
            },
        ))
    })?;
    store.state_transaction(ARTIFACT_INDEX, STORE_LIMIT, |old| {
        let all: Artifacts = match old {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid artifact index; no overwrite")?,
            None => BTreeMap::new(),
        };
        for entry in fs::read_dir(store.root()).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(id) = name.strip_suffix(".blob")
                && valid_id(id)
                && !all.contains_key(id)
            {
                store.remove_artifact_blob(&name)?;
            }
        }
        Ok(((), None))
    })
}
pub(crate) fn sweep_artifacts(workspace: &Workspace) -> Result<()> {
    let (store, _) = artifact_store(workspace)?;
    sweep_store(&store)
}
pub(crate) fn open_download(workspace: &Workspace, id: &str) -> Result<(fs::File, usize)> {
    if !valid_id(id) {
        return Err("Unknown artifact".into());
    }
    let (store, owner) = artifact_store(workspace)?;
    store.state_transaction(
        "00000000000000000000000000000000.json",
        STORE_LIMIT,
        |old| {
            let all: Artifacts = serde_json::from_slice(&old.ok_or("Unknown artifact")?)
                .map_err(|_| "Invalid artifact index")?;
            let a = all
                .get(id)
                .filter(|a| {
                    a.owner == owner && a.meta["expires_unix"].as_u64().is_some_and(|n| n > now())
                })
                .ok_or("Unknown or expired artifact")?;
            let size = a.meta["size_bytes"]
                .as_u64()
                .filter(|n| *n <= FILE_LIMIT as u64)
                .ok_or("Invalid artifact size")? as usize;
            let digest = a.meta["sha256"].as_str().ok_or("Invalid digest")?;
            let file = store.verified_artifact_file(&format!("{id}.blob"), size, digest)?;
            Ok(((file, size), None))
        },
    )
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn artifact_store(workspace: &Workspace) -> Result<(Workspace, String)> {
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
        .join("locMCP");
    #[cfg(not(windows))]
    let base = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?).join(".locmcp");
    safe_dir(&base)?;
    let dir = base.join("artifacts-v1");
    safe_dir(&dir)?;
    let owner = hash(
        workspace
            .root()
            .to_str()
            .ok_or("Non-Unicode workspace")?
            .as_bytes(),
    );
    Ok((Workspace::internal_store(&dir)?, owner))
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn sweep_commits_expiry_and_removes_orphan_blobs() {
        let root = std::env::temp_dir().join(format!("locmcp-artifact-recovery-{}", id()));
        fs::create_dir(&root).unwrap();
        let store = Workspace::internal_store(&root).unwrap();
        let expired = id();
        let live = id();
        let orphan = id();
        for key in [&expired, &live, &orphan] {
            store
                .store_generated_artifact(&format!("{key}.blob"), b"test", FILE_LIMIT)
                .unwrap();
        }
        let mut all = Artifacts::new();
        for (key, expiry) in [(&expired, 0), (&live, now() + 3600)] {
            all.insert(
                key.clone(),
                Artifact {
                    owner: "fixture".into(),
                    meta: json!({"id":key,"size_bytes":4,"expires_unix":expiry}),
                },
            );
        }
        store
            .state_transaction(ARTIFACT_INDEX, STORE_LIMIT, |_| {
                Ok(((), Some(serde_json::to_vec(&all).unwrap())))
            })
            .unwrap();
        sweep_store(&store).unwrap();
        assert!(!root.join(format!("{expired}.blob")).exists());
        assert!(!root.join(format!("{orphan}.blob")).exists());
        assert!(root.join(format!("{live}.blob")).exists());
        let state: Artifacts =
            serde_json::from_slice(&fs::read(root.join(ARTIFACT_INDEX)).unwrap()).unwrap();
        assert_eq!(state.len(), 1);
        assert!(state.contains_key(&live));
        fs::remove_dir_all(root).unwrap();
    }
}
