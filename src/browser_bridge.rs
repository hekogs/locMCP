#![cfg(windows)]
use crate::{headless_browser::Browser, policy::Mode};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
type Result<T> = std::result::Result<T, String>;
struct Request {
    name: String,
    args: Value,
    reply: mpsc::Sender<Result<Value>>,
}
#[derive(Clone)]
pub(crate) struct Client {
    tx: mpsc::SyncSender<Request>,
    revoked: Arc<AtomicBool>,
}
pub struct BrowserGrant {
    client: Client,
    name: String,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for BrowserGrant {
    fn drop(&mut self) {
        self.client.revoked.store(true, Ordering::Release);
        let _ = self.wait_shutdown(std::time::Instant::now() + Duration::from_secs(3));
    }
}
struct TaskBinding {
    key: String,
    task: String,
    room: String,
}
impl TaskBinding {
    fn validate(workspace: &Path, key: &str, task: &str) -> Result<String> {
        let w = crate::policy::Workspace::open(workspace)?;
        let value = crate::work_registry::Registry.task(
            &w,
            Mode::Read,
            &json!({"operation":"get","room_key":key,"id":task}),
        )?;
        if !matches!(
            value["status"].as_str(),
            Some("pending" | "running" | "blocked")
        ) {
            return Err("TASK_NOT_ACTIVE".into());
        }
        value["room_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or("Task room unavailable".into())
    }
    fn authorized(&self, workspace: &Path, args: &Value) -> bool {
        args["room_key"].as_str().is_some_and(|key| {
            Self::validate(workspace, key, &self.task).is_ok_and(|room| room == self.room)
        })
    }
    fn active(&self, workspace: &Path) -> bool {
        Self::validate(workspace, &self.key, &self.task).is_ok_and(|room| room == self.room)
    }
}
struct Worker {
    exe: PathBuf,
    workspace: PathBuf,
    browsers: std::collections::BTreeMap<String, Browser>,
    scope: crate::browser_profiles::GrantScope,
    manager: Arc<crate::desktop_manager::Manager>,
    bindings: std::collections::BTreeMap<String, TaskBinding>,
}
impl Worker {
    fn execute(&mut self, name: &str, args: &Value, active: &impl Fn() -> bool) -> Result<Value> {
        if !active() {
            return Err("BROWSER_REVOKED".into());
        }
        if name == "browser_session" {
            match args["operation"].as_str().unwrap_or("") {
                "start" => {
                    if self.browsers.len() >= 4 {
                        return Err("Maximum four independent browser sessions".into());
                    }
                    if !args["lease_id"].is_null() && args["headless"].as_bool().unwrap_or(true) {
                        return Err("Desktop lease requires headless:false".into());
                    }
                    let (lease, _activity) =
                        self.manager.claim(&self.workspace, args, "browser")?;
                    let binding = if lease.is_some() {
                        None
                    } else {
                        match (args["room_key"].as_str(), args["task_id"].as_str()) {
                            (Some(key), Some(task)) => Some(TaskBinding {
                                key: key.to_owned(),
                                task: task.to_owned(),
                                room: TaskBinding::validate(&self.workspace, key, task)?,
                            }),
                            (None, None)
                                if args["room_key"].is_null() && args["task_id"].is_null() =>
                            {
                                None
                            }
                            _ => {
                                return Err(
                                    "Provide both room_key and task_id for a task-owned browser"
                                        .into(),
                                );
                            }
                        }
                    };
                    let restore = args["restore_url"].as_str();
                    if !args["restore_url"].is_null()
                        && (restore.is_none()
                            || args["profile_id"].as_str().is_none()
                            || (binding.is_none()
                                && !lease.as_ref().is_some_and(|l| l.lease().task_owned())))
                    {
                        return Err("Restore requires an explicitly supplied URL, an existing saved profile and an active task scope".into());
                    }
                    let mut browser = Browser::launch(
                        crate::cdp::LaunchOptions {
                            scope: &self.scope,
                            path: &self.exe,
                            persist: args["persist"].as_bool().unwrap_or(false),
                            profile_id: args["profile_id"].as_str(),
                            headless: args["headless"].as_bool().unwrap_or(true),
                            detail: args["diagnostics_detail"].as_bool().unwrap_or(false),
                        },
                        &self.workspace,
                        lease,
                    )?;
                    if !browser.lease_active() {
                        return Err("Desktop lease revoked during startup".into());
                    }
                    let lease_id = browser.lease_id().map(str::to_owned);
                    let lease_task_owned = browser.lease_handle().is_some_and(|l| l.task_owned());
                    let profile_id = browser.profile_id().map(str::to_owned);
                    let headless = browser.headless();
                    if !active() {
                        return Err("BROWSER_REVOKED".into());
                    }
                    if binding.as_ref().is_some_and(|b| !b.active(&self.workspace)) {
                        return Err("TASK_NOT_ACTIVE".into());
                    }
                    let id = uuid::Uuid::new_v4().simple().to_string();
                    let browser_lease = browser.lease_handle();
                    let restored = if let Some(url) = restore {
                        Some(
                            browser.execute("browser_navigate", &json!({"url":url}), &|| {
                                active()
                                    && binding.as_ref().is_none_or(|b| b.active(&self.workspace))
                                    && browser_lease.as_ref().is_none_or(|l| l.active())
                            })?,
                        )
                    } else {
                        None
                    };
                    if let Some(binding) = binding {
                        self.bindings.insert(id.clone(), binding);
                    }
                    self.browsers.insert(id.clone(), browser);
                    return Ok(
                        json!({"started":true,"session_id":id,"headless":headless,"profile":"dedicated","profile_id":profile_id,"task_owned":self.bindings.contains_key(&id)||lease_task_owned,"lease_id":lease_id,"restored":restored}),
                    );
                }
                "delete_profile" => {
                    let id = args["profile_id"].as_str().ok_or("Missing profile_id")?;
                    crate::browser_profiles::delete(&self.scope, &self.exe, id)?;
                    return Ok(json!({"deleted":true,"profile_id":id}));
                }
                "clear_profile" => {
                    let id = args["profile_id"].as_str().ok_or("Missing profile_id")?;
                    crate::browser_profiles::clear(&self.scope, &self.exe, id)?;
                    return Ok(json!({"cleared":true,"profile_id":id}));
                }
                "list_profiles" => {
                    return Ok(
                        json!({"profiles":crate::browser_profiles::list(&self.scope, &self.exe)?}),
                    );
                }
                "list" => {
                    return Ok(
                        json!({"sessions":self.browsers.iter().filter(|(id,b)|b.lease_authorized(args)&&self.bindings.get(*id).is_none_or(|binding|binding.authorized(&self.workspace,args))).map(|(id,b)|json!({"session_id":id,"headless":b.headless(),"profile_id":b.profile_id(),"lease_id":b.lease_id()})).collect::<Vec<_>>()}),
                    );
                }
                "status" if self.browsers.is_empty() && args["session_id"].is_null() => {
                    return Ok(json!({"headless":true,"active_processes":0,"pages":0}));
                }
                _ => {}
            }
        }
        let id = if let Some(id) = args["session_id"].as_str() {
            id.to_owned()
        } else if args["session_id"].is_null() && self.browsers.len() == 1 {
            self.browsers.keys().next().unwrap().clone()
        } else {
            return Err("Specify session_id (or start a browser first)".into());
        };
        if self
            .bindings
            .get(&id)
            .is_some_and(|b| !b.authorized(&self.workspace, args))
        {
            return Err("Task room capability required or task inactive".into());
        }
        if self
            .browsers
            .get(&id)
            .is_some_and(|b| !b.lease_authorized(args))
        {
            return Err("Task room capability required or desktop lease inactive".into());
        }
        let lease = self.browsers.get(&id).and_then(|b| b.lease_handle());
        let _activity = if name == "browser_session" && args["operation"] == "status" {
            None
        } else {
            lease
                .as_ref()
                .map(|l| l.activity(false))
                .transpose()?
                .flatten()
        };
        if name == "browser_session" && args["operation"] == "stop" {
            self.bindings.remove(&id);
            let mut browser = self.browsers.remove(&id).ok_or("Unknown browser session")?;
            let graceful = browser.close().is_ok();
            drop(browser);
            return Ok(json!({"stopped":true,"session_id":id,"graceful":graceful}));
        }
        let browser = self
            .browsers
            .get_mut(&id)
            .ok_or("Unknown browser session")?;
        let lease = browser.lease_handle();
        let mut result = browser.execute(name, args, &|| {
            active() && lease.as_ref().is_none_or(|l| l.active())
        })?;
        if result.is_object() && result["type"] != "image" {
            result["session_id"] = json!(id);
        }
        Ok(result)
    }
}
impl BrowserGrant {
    pub fn open_local(
        manager: Arc<crate::desktop_manager::Manager>,
        path: &Path,
        mode: Arc<Mutex<Mode>>,
        workspace: PathBuf,
        namespace: &str,
    ) -> Result<Self> {
        let granted_mode = *mode.lock().map_err(|_| "Mode unavailable")?;
        if !granted_mode.can_control() {
            return Err("Full mode required".into());
        }
        let exe = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
        if !exe.is_file() {
            return Err("Browser executable missing".into());
        }
        let name = exe
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Invalid browser path")?
            .to_owned();
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe"
        ) {
            return Err("Unsupported browser".into());
        }
        let scope = crate::browser_profiles::GrantScope::new(&workspace, namespace)?;
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let revoked = Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let worker = std::thread::Builder::new()
            .name("locmcp-browser".into())
            .spawn(move || {
                let mut worker = Worker {
                    exe,
                    workspace,
                    browsers: std::collections::BTreeMap::new(),
                    scope,
                    manager,
                    bindings: std::collections::BTreeMap::new(),
                };
                let active = || {
                    !flag.load(Ordering::Acquire) && mode.lock().is_ok_and(|m| *m == granted_mode)
                };
                let mut last_task_check = std::time::Instant::now();
                while active() {
                    if last_task_check.elapsed() >= Duration::from_secs(1) {
                        let expired: Vec<_> = worker
                            .bindings
                            .iter()
                            .filter(|(_, b)| !b.active(&worker.workspace))
                            .map(|(id, _)| id.clone())
                            .collect();
                        for id in expired {
                            worker.bindings.remove(&id);
                            if let Some(mut browser) = worker.browsers.remove(&id) {
                                let _ = browser.close();
                            }
                        }
                        last_task_check = std::time::Instant::now();
                    }
                    worker
                        .browsers
                        .retain(|_, b| b.lease_active() && b.maintenance().is_ok());
                    worker
                        .bindings
                        .retain(|id, _| worker.browsers.contains_key(id));
                    let req = match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(r) => r,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    if !active() {
                        let _ = req.reply.send(Err("BROWSER_REVOKED".into()));
                        break;
                    }
                    let result = worker.execute(&req.name, &req.args, &active);
                    let _ = req.reply.send(if active() {
                        result
                    } else {
                        Err("BROWSER_REVOKED".into())
                    });
                }
                flag.store(true, Ordering::Release);
                drop(worker);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client: Client { tx, revoked },
            name,
            worker: Some(worker),
        })
    }
    pub(crate) fn revoke(&self) {
        self.client.revoked.store(true, Ordering::Release);
    }
    pub(crate) fn retire(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.revoke();
        self.worker.take()
    }
    pub(crate) fn wait_shutdown(&mut self, deadline: std::time::Instant) -> bool {
        self.revoke();
        crate::server::join_until(&mut self.worker, deadline)
    }
    pub fn active(&self) -> bool {
        self.client.active()
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn client(&self) -> Client {
        self.client.clone()
    }
}
impl Client {
    fn active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
    }
    pub(crate) fn call(&self, name: String, args: Value) -> Result<Value> {
        if !self.active() {
            return Err("BROWSER_REVOKED".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Request {
                name,
                args,
                reply: tx,
            })
            .map_err(|_| "Browser worker busy")?;
        match rx.recv_timeout(Duration::from_secs(25)) {
            Ok(r) if self.active() => r,
            Ok(_) => Err("BROWSER_REVOKED".into()),
            Err(_) => {
                self.revoked.store(true, Ordering::Release);
                Err("Browser timeout; grant revoked".into())
            }
        }
    }
}
