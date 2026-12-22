#![cfg(windows)]
use crate::policy::{Mode, Workspace};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;

#[derive(Clone)]
pub(crate) struct TaskBinding {
    pub(crate) key: String,
    pub(crate) task: String,
    pub(crate) room: String,
}
impl TaskBinding {
    fn lookup(workspace: &Path, key: &str, task: &str) -> Result<Value> {
        let w = Workspace::open(workspace)?;
        crate::work_registry::Registry.task(
            &w,
            Mode::Read,
            &json!({"operation":"get","room_key":key,"id":task}),
        )
    }
    pub(crate) fn validate(workspace: &Path, key: &str, task: &str) -> Result<String> {
        let value = Self::lookup(workspace, key, task)?;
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
    pub(crate) fn new(workspace: &Path, key: &str, task: &str) -> Result<Self> {
        Ok(Self {
            key: key.into(),
            task: task.into(),
            room: Self::validate(workspace, key, task)?,
        })
    }
    pub(crate) fn authorized(&self, workspace: &Path, args: &Value) -> bool {
        args["room_key"].as_str().is_some_and(|key| {
            Self::validate(workspace, key, &self.task).is_ok_and(|r| r == self.room)
        })
    }
    fn can_inspect(&self, workspace: &Path, args: &Value) -> bool {
        args["room_key"].as_str().is_some_and(|key| {
            Self::lookup(workspace, key, &self.task)
                .is_ok_and(|v| v["room_id"].as_str() == Some(self.room.as_str()))
        })
    }
    pub(crate) fn active(&self, workspace: &Path) -> bool {
        Self::validate(workspace, &self.key, &self.task).is_ok_and(|r| r == self.room)
    }
}
const RESERVED: u8 = 0;
const OCCUPIED: u8 = 1;
const DETACHED: u8 = 2;
const STOPPING: u8 = 3;
const RELEASED: u8 = 4;
struct Resources {
    count: usize,
    busy: usize,
    desktop: Option<crate::private_desktop::UnboundDesktop>,
}
pub(crate) struct Lease {
    id: String,
    kind: String,
    binding: Option<TaskBinding>,
    workspace: PathBuf,
    mode: Arc<Mutex<Mode>>,
    granted: Mode,
    expires: Option<Instant>,
    state: AtomicU8,
    handoff_generation: AtomicU64,
    resources: Mutex<Resources>,
    explorer_id: Option<String>,
    bound: Arc<Mutex<Vec<String>>>,
    explorer: Mutex<
        Option<(
            crate::explorer_target::Hud,
            crate::explorer_target::Reservation,
        )>,
    >,
}
impl Lease {
    fn valid(&self) -> bool {
        if self.state.load(Ordering::Acquire) >= STOPPING
            || !self.mode.lock().is_ok_and(|m| *m == self.granted)
            || !self
                .binding
                .as_ref()
                .is_none_or(|b| b.active(&self.workspace))
        {
            return false;
        }
        if let Some(id) = &self.explorer_id {
            return self.explorer.lock().is_ok_and(|slot| {
                if self.detached() {
                    return true;
                }
                self.state.load(Ordering::Acquire) < STOPPING
                    && self.expires.is_none_or(|t| Instant::now() < t)
                    && self.bound.lock().is_ok_and(|ids| ids.contains(id))
                    && crate::virtual_desktops::discover()
                        .is_ok_and(|ds| ds.iter().any(|d| d.id == *id && d.number > 1))
                    && slot.as_ref().is_some_and(|(h, _)| h.active())
            });
        }
        self.expires.is_none_or(|t| Instant::now() < t)
    }
    pub(crate) fn explorer_id(&self) -> Option<&str> {
        self.explorer_id.as_deref()
    }
    pub(crate) fn shared(&self) -> bool {
        self.kind == "shared"
    }
    pub(crate) fn task_owned(&self) -> bool {
        self.binding.is_some()
    }
    pub(crate) fn detached(&self) -> bool {
        self.state.load(Ordering::Acquire) == DETACHED
    }
    pub(crate) fn active(&self) -> bool {
        if self.state.load(Ordering::Acquire) >= STOPPING {
            return false;
        }
        if !self.valid() {
            if let Ok(mut r) = self.resources.lock() {
                if !self.valid() {
                    self.stop_locked(&mut r);
                    return false;
                }
            } else {
                return false;
            }
        }
        self.state.load(Ordering::Acquire) < STOPPING
    }
    pub(crate) fn handoff_generation(&self) -> u64 {
        self.handoff_generation.load(Ordering::Acquire)
    }
    fn stop_control(&self) -> Result<()> {
        let mut r = self
            .resources
            .lock()
            .map_err(|_| "Desktop reservation unavailable")?;
        if self.state.load(Ordering::Acquire) >= DETACHED {
            return Ok(());
        }
        if !self.shared() || self.explorer_id.is_none() {
            self.stop_locked(&mut r);
            return Ok(());
        }
        if !self.valid() {
            self.stop_locked(&mut r);
            return Ok(());
        }
        if r.busy != 0 {
            return Err("Desktop operations in flight; retry stop when they finish".into());
        }
        let mut slot = self
            .explorer
            .lock()
            .map_err(|_| "Desktop HUD unavailable")?;
        if let Some((hud, reservation)) = slot.take() {
            drop(hud);
            drop(reservation);
        }
        self.handoff_generation.fetch_add(1, Ordering::AcqRel);
        self.state.store(
            if r.count == 0 { RELEASED } else { DETACHED },
            Ordering::Release,
        );
        Ok(())
    }
    pub(crate) fn activity(self: &Arc<Self>, control_only: bool) -> Result<Option<Activity>> {
        let mut r = self
            .resources
            .lock()
            .map_err(|_| "Desktop reservation unavailable")?;
        if self.state.load(Ordering::Acquire) >= STOPPING || !self.valid() {
            self.stop_locked(&mut r);
            return Err("Desktop resource authorization revoked".into());
        }
        if control_only && self.detached() {
            return Ok(None);
        }
        r.busy += 1;
        Ok(Some(Activity(self.clone())))
    }
    fn matches_scope(&self, workspace: &Path, args: &Value, inspect: bool) -> bool {
        self.workspace == workspace
            && match &self.binding {
                Some(b) => {
                    if inspect {
                        b.can_inspect(workspace, args)
                    } else {
                        b.authorized(workspace, args)
                    }
                }
                None => args["room_key"].is_null() && args["task_id"].is_null(),
            }
            && (args["task_id"].is_null()
                || args["task_id"]
                    .as_str()
                    .is_some_and(|t| self.binding.as_ref().is_some_and(|b| b.task == t)))
    }
    pub(crate) fn authorized(&self, args: &Value) -> bool {
        self.active() && self.matches_scope(&self.workspace, args, false)
    }
    fn release_locked(&self, r: &mut Resources) {
        debug_assert_eq!(r.count, 0);
        r.desktop.take();
        if let Ok(mut v) = self.explorer.lock() {
            v.take();
        }
        self.state.store(RELEASED, Ordering::Release);
    }
    fn stop_locked(&self, r: &mut Resources) {
        if self.state.load(Ordering::Acquire) >= STOPPING {
            return;
        }
        self.state.store(STOPPING, Ordering::Release);
        if r.count == 0 {
            self.release_locked(r);
        }
    }
    fn stop(&self) {
        if let Ok(mut r) = self.resources.lock() {
            self.stop_locked(&mut r);
        }
    }
    fn status(&self) -> Value {
        let resources = self.resources.lock().ok();
        let (count, busy) = resources
            .as_ref()
            .map(|r| (r.count, r.busy))
            .unwrap_or((0, 0));
        let (ready, visible) = self
            .explorer
            .lock()
            .map(|v| {
                v.as_ref()
                    .map_or((false, false), |(h, _)| (h.active(), h.visible()))
            })
            .unwrap_or((false, false));
        json!({"lease_id":self.id,"kind":self.kind,"task_id":self.binding.as_ref().map(|b|&b.task),"task_owned":self.task_owned(),
            "desktop_type":if self.explorer_id.is_some(){"explorer_virtual"}else{"private_win32"},"desktop_id":self.explorer_id,
            "hud_ready":ready,"hud_visible":visible,"resource_count":count,"operations_in_flight":busy,"control_active":self.state.load(Ordering::Acquire)<DETACHED,"resources_independent":self.detached(),"state":match self.state.load(Ordering::Acquire){
                RESERVED=>"reserved",OCCUPIED=>"occupied",DETACHED=>"released",STOPPING=>"stopping",_=>"released"},
            "remaining_seconds":self.expires.map(|t|t.saturating_duration_since(Instant::now()).as_secs())})
    }
}
pub(crate) struct Activity(Arc<Lease>);
impl Drop for Activity {
    fn drop(&mut self) {
        if let Ok(mut r) = self.0.resources.lock() {
            r.busy = r.busy.saturating_sub(1);
        }
    }
}
pub(crate) struct LeaseUse(Arc<Lease>, Option<crate::private_desktop::Desktop>);
impl LeaseUse {
    pub(crate) fn lease(&self) -> Arc<Lease> {
        self.0.clone()
    }
    pub(crate) fn take_desktop(&mut self) -> Result<crate::private_desktop::Desktop> {
        self.1
            .take()
            .ok_or("Desktop reservation already consumed".into())
    }
    pub(crate) fn id(&self) -> &str {
        &self.0.id
    }
    pub(crate) fn detached(&self) -> bool {
        self.0.detached()
    }
    pub(crate) fn activity(&self, control_only: bool) -> Result<Option<Activity>> {
        self.0.activity(control_only)
    }
    pub(crate) fn explorer_id(&self) -> Option<&str> {
        self.0.explorer_id()
    }
    pub(crate) fn active(&self) -> bool {
        self.0.active()
    }
    pub(crate) fn authorized(&self, args: &Value) -> bool {
        self.0.authorized(args)
    }
}
impl Drop for LeaseUse {
    fn drop(&mut self) {
        self.1.take();
        if let Ok(mut r) = self.0.resources.lock() {
            r.count = r.count.saturating_sub(1);
            if !self.0.shared() {
                self.0.state.store(STOPPING, Ordering::Release);
            }
            if r.count == 0 {
                if matches!(self.0.state.load(Ordering::Acquire), STOPPING | DETACHED) {
                    self.0.release_locked(&mut r);
                } else if self.0.state.load(Ordering::Acquire) < DETACHED {
                    self.0.state.store(RESERVED, Ordering::Release);
                }
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct Manager {
    leases: Mutex<BTreeMap<String, Arc<Lease>>>,
    bound: Arc<Mutex<Vec<String>>>,
}
impl Manager {
    pub(crate) fn set_bound(&self, ids: Vec<String>) -> Result<()> {
        *self.bound.lock().map_err(|_| "Binding state unavailable")? = ids;
        Ok(())
    }
    fn sweep_locked(leases: &mut BTreeMap<String, Arc<Lease>>) {
        for l in leases.values() {
            if l.state.load(Ordering::Acquire) < STOPPING {
                let _ = l.active();
            }
        }
    }
    pub(crate) fn sweep(&self) {
        if let Ok(mut leases) = self.leases.lock() {
            Self::sweep_locked(&mut leases);
        }
    }
    pub(crate) fn revoke_all(&self) {
        if let Ok(leases) = self.leases.lock() {
            for l in leases.values() {
                l.stop();
            }
        }
    }
    pub(crate) fn call(
        &self,
        workspace: &Path,
        mode: Arc<Mutex<Mode>>,
        args: &Value,
    ) -> Result<Value> {
        let granted = *mode.lock().map_err(|_| "Mode unavailable")?;
        if !granted.can_control() {
            return Err("Full or Unlock required".into());
        }
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| "Desktop manager unavailable")?;
        Self::sweep_locked(&mut leases);
        match args["operation"].as_str() {
            Some("start" | "create") => {
                let kind = if args["kind"].is_null() {
                    "shared"
                } else {
                    args["kind"]
                        .as_str()
                        .filter(|k| matches!(*k, "shared" | "application" | "browser"))
                        .ok_or("Invalid desktop kind")?
                };
                let binding = match (args["room_key"].as_str(), args["task_id"].as_str()) {
                    (Some(key), Some(task)) => Some(TaskBinding::new(workspace, key, task)?),
                    (None, None) if args["room_key"].is_null() && args["task_id"].is_null() => None,
                    _ => return Err("Provide both room_key and task_id, or neither".into()),
                };
                let expires = if args["retention_seconds"].is_null() {
                    None
                } else {
                    let seconds = args["retention_seconds"]
                        .as_u64()
                        .filter(|s| (60..=3600).contains(s))
                        .ok_or("Explicit lease duration must be 60..3600 seconds")?;
                    Some(Instant::now() + Duration::from_secs(seconds))
                };
                if leases
                    .values()
                    .filter(|l| {
                        matches!(
                            l.state.load(Ordering::Acquire),
                            RESERVED | OCCUPIED | STOPPING
                        )
                    })
                    .count()
                    >= 8
                {
                    return Err("Maximum eight active desktop reservations".into());
                }
                if leases.len() >= 64 {
                    leases.retain(|_, l| l.state.load(Ordering::Acquire) != RELEASED);
                }
                let explorer_id = if args["operation"] == "start" {
                    if kind != "shared"
                        || !args["desktop_id"].is_null()
                        || !args["retention_seconds"].is_null()
                    {
                        return Err("Start requires a shared bound Explorer desktop selected by desktop_number; use create for legacy private leases".into());
                    }
                    let number = args["desktop_number"]
                        .as_u64()
                        .filter(|n| *n >= 2)
                        .ok_or("Call status and choose a free desktop_number (2 or later)")?;
                    Some(
                        crate::virtual_desktops::discover()?
                            .into_iter()
                            .find(|d| d.number as u64 == number)
                            .ok_or("Desktop unavailable")?
                            .id,
                    )
                } else {
                    if !args["desktop_number"].is_null() {
                        return Err("Use start with desktop_number".into());
                    }
                    if args["desktop_id"].is_null() {
                        None
                    } else {
                        Some(
                            args["desktop_id"]
                                .as_str()
                                .ok_or("Invalid desktop_id")?
                                .to_owned(),
                        )
                    }
                };
                let (desktop, explorer) = if let Some(target) = &explorer_id {
                    if !self.bound.lock().is_ok_and(|ids| ids.contains(target))
                        || !crate::virtual_desktops::discover()?
                            .iter()
                            .any(|d| d.id == *target && d.number > 1)
                    {
                        return Err("Desktop must be locally bound and not primary".into());
                    }
                    crate::explorer_target::supported(target)?;
                    let reservation = crate::explorer_target::Reservation::create(target)?;
                    let hud = crate::explorer_target::Hud::start(target.clone())?;
                    (None, Some((hud, reservation)))
                } else {
                    (
                        Some(crate::private_desktop::UnboundDesktop::create()?),
                        None,
                    )
                };
                let id = uuid::Uuid::new_v4().simple().to_string();
                let l = Arc::new(Lease {
                    id: id.clone(),
                    kind: kind.into(),
                    binding,
                    workspace: workspace.into(),
                    mode,
                    granted,
                    expires,
                    state: AtomicU8::new(RESERVED),
                    handoff_generation: AtomicU64::new(0),
                    resources: Mutex::new(Resources {
                        count: 0,
                        busy: 0,
                        desktop,
                    }),
                    explorer_id,
                    bound: self.bound.clone(),
                    explorer: Mutex::new(explorer),
                });
                if !l.valid() {
                    return Err("Task or mode changed during desktop creation".into());
                }
                let mut result = l.status();
                leases.insert(id, l);
                if args["operation"] == "start" {
                    result["desktops"] = self.pool()?;
                }
                Ok(result)
            }
            Some("list") => Ok(
                json!({"leases":leases.values().filter(|l|l.matches_scope(workspace,args,true)).map(|l|l.status()).collect::<Vec<_>>()}),
            ),
            Some("status") if args["lease_id"].is_null() => {
                let desktops = self.pool()?;
                let available = desktops
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|d| d["status"] == "free")
                    .filter_map(|d| d["desktop_number"].as_u64())
                    .collect::<Vec<_>>();
                Ok(
                    json!({"configured":!desktops.as_array().unwrap().is_empty(),"desktops":desktops,"available_desktops":available}),
                )
            }
            Some("status" | "stop") => {
                let id = args["lease_id"].as_str().ok_or("Missing lease_id")?;
                let l = leases
                    .get(id)
                    .filter(|l| l.matches_scope(workspace, args, true))
                    .ok_or("Unknown desktop lease or unauthorized scope")?;
                if args["operation"] == "stop" {
                    l.stop_control()?;
                }
                let mut result = l.status();
                if args["operation"] == "stop" && l.explorer_id.is_some() {
                    result["desktops"] = self.pool()?;
                    result["stopped"] = json!(!result["control_active"].as_bool().unwrap_or(true));
                }
                Ok(result)
            }
            _ => Err("Unsupported desktop manager operation".into()),
        }
    }
    fn pool(&self) -> Result<Value> {
        let ids = self
            .bound
            .lock()
            .map_err(|_| "Desktop binding state unavailable")?
            .clone();
        let inventory = crate::virtual_desktops::discover();
        Ok(json!(
            ids.iter()
                .map(|id| {
                    let d = inventory
                        .as_ref()
                        .ok()
                        .and_then(|ds| ds.iter().find(|d| d.id == *id));
                    let status = if d.is_some_and(|d| d.number > 1)
                        && crate::explorer_target::supported(id).is_ok()
                    {
                        crate::explorer_target::Reservation::pool_state(id)
                    } else {
                        "unavailable"
                    };
                    json!({"desktop_number":d.map(|d|d.number),"desktop_id":id,"status":status})
                })
                .collect::<Vec<_>>()
        ))
    }
    pub(crate) fn claim(
        &self,
        workspace: &Path,
        args: &Value,
        kind: &str,
    ) -> Result<(Option<LeaseUse>, Option<Activity>)> {
        if args["lease_id"].is_null() {
            return Ok((None, None));
        }
        let id = args["lease_id"].as_str().ok_or("Invalid lease_id")?;
        let leases = self
            .leases
            .lock()
            .map_err(|_| "Desktop manager unavailable")?;
        let l = leases
            .get(id)
            .filter(|l| (l.shared() || l.kind == kind) && l.matches_scope(workspace, args, false))
            .ok_or("Unknown or unauthorized desktop lease")?;
        let mut r = l
            .resources
            .lock()
            .map_err(|_| "Desktop reservation unavailable")?;
        if l.state.load(Ordering::Acquire) >= DETACHED {
            return Err("Desktop control lease inactive; start a new lease".into());
        }
        if !l.valid() {
            l.stop_locked(&mut r);
            return Err("Desktop lease inactive".into());
        }
        if (!l.shared() && r.count != 0) || r.count >= 16 {
            return Err("Desktop resource limit reached or legacy lease already used".into());
        }
        let desktop = if l.explorer_id.is_some() {
            None
        } else if l.shared() {
            Some(crate::private_desktop::Desktop::open_shared(
                r.desktop.as_ref().ok_or("Desktop unavailable")?.name(),
            )?)
        } else {
            Some(
                r.desktop
                    .take()
                    .ok_or("Desktop already consumed")?
                    .into_desktop(),
            )
        };
        r.count += 1;
        r.busy += 1;
        l.state.store(OCCUPIED, Ordering::Release);
        Ok((
            Some(LeaseUse(l.clone(), desktop)),
            Some(Activity(l.clone())),
        ))
    }
}
