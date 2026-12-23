use crate::policy::{Mode, Workspace};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};
use tokio::sync::oneshot;

mod artifacts;
mod catalog;
#[cfg(windows)]
mod discovery;
mod router;
use artifacts::*;
#[cfg(windows)]
pub(crate) use catalog::sequence_properties;
use catalog::*;
use router::*;
#[cfg(test)]
mod tests;
pub struct LocalServer {
    stop: Option<oneshot::Sender<()>>,
    join: Option<thread::JoinHandle<()>>,
    shared: Arc<Shared>,
    pub url: String,
    token: String,
}
struct Shared {
    workspace: Workspace,
    #[cfg(windows)]
    profile_namespace: String,
    mode: Arc<Mutex<Mode>>,
    token: String,
    host: String,
    active: AtomicBool,
    rpc_epoch: AtomicU64,
    #[cfg(windows)]
    extensions: router::extra::StateData,
    requests: tokio::sync::Semaphore,
    downloads: Arc<tokio::sync::Semaphore>,
    audit: crate::audit::Audit,
    work: Mutex<crate::work_registry::Registry>,
    observations: Mutex<crate::file_observation::Observations>,
    #[cfg(windows)]
    retired: Mutex<Vec<thread::JoinHandle<()>>>,
    #[cfg(windows)]
    mode_desktop: AtomicBool,
    #[cfg(windows)]
    desktop_profile: Mutex<()>,
    #[cfg(windows)]
    extras: crate::desktop_extras::Permissions,
    #[cfg(windows)]
    cursor: crate::agent_cursor::Control,
    #[cfg(windows)]
    clipboard_access: Arc<AtomicU64>,
    #[cfg(windows)]
    activity: crate::agent_session::Sessions,
    #[cfg(windows)]
    desktop_epoch: AtomicU64,
    #[cfg(windows)]
    desktop_open: Mutex<()>,
    #[cfg(windows)]
    window_ids: Mutex<crate::desktop::WindowIds>,
    #[cfg(windows)]
    window_waits: tokio::sync::Semaphore,
    #[cfg(windows)]
    agent: Mutex<std::collections::BTreeMap<String, crate::agent_bridge::Grant>>,
    #[cfg(windows)]
    app: Mutex<Option<crate::owned_app::AppGrant>>,
    #[cfg(windows)]
    desktop_manager: Arc<crate::desktop_manager::Manager>,
    #[cfg(windows)]
    bound_desktops: Mutex<Vec<String>>,
    #[cfg(windows)]
    browser: Mutex<Option<crate::browser_bridge::BrowserGrant>>,
    #[cfg(windows)]
    terminals: crate::terminal_sessions::Sessions,
    #[cfg(windows)]
    elevation: Mutex<crate::elevation::Broker>,
}
#[cfg(windows)]
#[derive(Clone)]
pub struct TerminalViewClient {
    shared: Arc<Shared>,
}
#[cfg(windows)]
impl TerminalViewClient {
    pub fn snapshot(&self, selected: Option<&str>) -> Result<(Vec<Value>, Option<Value>), String> {
        let active = || {
            self.shared.active.load(Ordering::Acquire)
                && self.shared.mode.lock().is_ok_and(|m| m.can_control())
        };
        if !active() {
            return Err("Terminal access unavailable".into());
        }
        let sessions = self.shared.terminals.call("terminal_list", json!({}))?["sessions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let detail = if let Some(id) = selected.filter(|id| {
            sessions
                .iter()
                .any(|v| v["session_id"].as_str() == Some(*id))
        }) {
            Some(
                self.shared
                    .terminals
                    .call("terminal_transcript_local", json!({"session_id":id}))?,
            )
        } else {
            None
        };
        if !active() {
            return Err("Terminal access revoked".into());
        }
        Ok((sessions, detail))
    }
}
#[cfg(windows)]
impl Shared {
    fn retire(&self, worker: Option<thread::JoinHandle<()>>) {
        if let Ok(mut retired) = self.retired.lock() {
            retired.retain_mut(|w| !w.is_finished());
            if let Some(w) = worker {
                retired.push(w);
            }
        }
    }
}
impl LocalServer {
    #[cfg(windows)]
    pub fn terminal_view_client(&self) -> TerminalViewClient {
        TerminalViewClient {
            shared: self.shared.clone(),
        }
    }
    pub fn start(workspace: Workspace, mode: Arc<Mutex<Mode>>) -> Result<Self, String> {
        Self::start_with_profile_scope(workspace, mode, "local")
    }
    pub fn start_with_profile_scope(
        workspace: Workspace,
        mode: Arc<Mutex<Mode>>,
        profile_namespace: &str,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let url = format!(
            "http://{}/mcp",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        #[cfg(windows)]
        let desktop_manager = Arc::new(crate::desktop_manager::Manager::default());
        #[cfg(windows)]
        let terminals = crate::terminal_sessions::Sessions::new(
            workspace.root().to_path_buf(),
            mode.clone(),
            desktop_manager.clone(),
        )?;
        let state = Arc::new(Shared {
            workspace,
            #[cfg(windows)]
            profile_namespace: profile_namespace.to_owned(),
            mode,
            token: token.clone(),
            host: listener
                .local_addr()
                .map_err(|e| e.to_string())?
                .to_string(),
            active: AtomicBool::new(true),
            rpc_epoch: AtomicU64::new(0),
            #[cfg(windows)]
            extensions: Default::default(),
            requests: tokio::sync::Semaphore::new(8),
            downloads: Arc::new(tokio::sync::Semaphore::new(1)),
            audit: crate::audit::Audit::new().map_err(|_| "Security audit unavailable")?,
            work: Mutex::new(Default::default()),
            observations: Mutex::new(Default::default()),
            #[cfg(windows)]
            retired: Mutex::new(Vec::new()),
            #[cfg(windows)]
            mode_desktop: AtomicBool::new(false),
            #[cfg(windows)]
            desktop_profile: Mutex::new(()),
            #[cfg(windows)]
            extras: Default::default(),
            #[cfg(windows)]
            cursor: Default::default(),
            #[cfg(windows)]
            clipboard_access: Default::default(),
            #[cfg(windows)]
            activity: Default::default(),
            #[cfg(windows)]
            desktop_epoch: AtomicU64::new(0),
            #[cfg(windows)]
            desktop_open: Mutex::new(()),
            #[cfg(windows)]
            window_ids: Mutex::new(Default::default()),
            #[cfg(windows)]
            window_waits: tokio::sync::Semaphore::new(2),
            #[cfg(windows)]
            agent: Mutex::new(std::collections::BTreeMap::new()),
            #[cfg(windows)]
            app: Mutex::new(None),
            #[cfg(windows)]
            desktop_manager,
            #[cfg(windows)]
            bound_desktops: Mutex::new(Vec::new()),
            #[cfg(windows)]
            browser: Mutex::new(None),
            #[cfg(windows)]
            terminals,
            #[cfg(windows)]
            elevation: Mutex::new(crate::elevation::Broker::default()),
        });
        let shared = state.clone();
        let (tx, rx) = oneshot::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let join = thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            };
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let maintenance_state = state.clone();
                let maintenance = tokio::spawn(async move {
                    let mut ticks = tokio::time::interval(std::time::Duration::from_secs(60));
                    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        ticks.tick().await;
                        if !maintenance_state.active.load(Ordering::Acquire) {
                            break;
                        }
                        let s = maintenance_state.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            crate::work_registry::sweep_artifacts(&s.workspace)
                        })
                        .await;
                    }
                });
                #[cfg(windows)]
                let desktop_maintenance = {
                    let state = state.clone();
                    tokio::spawn(async move {
                        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(1));
                        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                        loop {
                            ticks.tick().await;
                            if !state.active.load(Ordering::Acquire) {
                                break;
                            }
                            let manager = state.desktop_manager.clone();
                            let _ = tokio::task::spawn_blocking(move || manager.sweep()).await;
                        }
                    })
                };
                let router = Router::new().route(
                    "/mcp",
                    post(rpc).get(|| async { StatusCode::METHOD_NOT_ALLOWED }),
                );
                #[cfg(windows)]
                let router = router.route(
                    "/mcp/{group}",
                    post(rpc).get(|| async { StatusCode::METHOD_NOT_ALLOWED }),
                );
                let router = router
                    .route("/health", get(|| async { "locMCP local" }))
                    .route("/artifact/{id}", get(download_artifact))
                    .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
                    .with_state(state);
                let _ = ready_tx.send(Ok(()));
                let _ = axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        let _ = rx.await;
                    })
                    .await;
                maintenance.abort();
                let _ = maintenance.await;
                #[cfg(windows)]
                {
                    desktop_maintenance.abort();
                    let _ = desktop_maintenance.await;
                }
            });
        });
        ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            stop: Some(tx),
            join: Some(join),
            shared,
            url,
            token,
        })
    }
    #[cfg(windows)]
    pub fn grant_agent_local(&self, title: String) -> Result<(), String> {
        self.grant_agent_local_with_images(title, false)
    }
    #[cfg(windows)]
    pub fn grant_agent_local_with_images(
        &self,
        title: String,
        screenshots: bool,
    ) -> Result<(), String> {
        self.grant_agent_local_with_options(title, screenshots, false)
    }
    #[cfg(windows)]
    pub fn grant_agent_local_with_options(
        &self,
        title: String,
        screenshots: bool,
        foreground_input: bool,
    ) -> Result<(), String> {
        self.grant_agent_local_with_capabilities(title, screenshots, foreground_input, false)
    }
    #[cfg(windows)]
    pub fn grant_agent_local_with_capabilities(
        &self,
        title: String,
        screenshots: bool,
        foreground_input: bool,
        clipboard: bool,
    ) -> Result<(), String> {
        self.revoke_agent();
        self.add_agent_local(title, screenshots, foreground_input, clipboard)
            .map(|_| ())
    }
    #[cfg(windows)]
    pub fn add_agent_local(
        &self,
        title: String,
        screenshots: bool,
        foreground_input: bool,
        clipboard: bool,
    ) -> Result<String, String> {
        let clipboard = clipboard && self.shared.mode.lock().is_ok_and(|m| *m == Mode::Unlock);
        let grant = crate::agent_bridge::Grant::open_local_with_cursor(
            title.clone(),
            self.shared.mode.clone(),
            screenshots,
            foreground_input,
            clipboard,
            self.shared.cursor.clone(),
        )?;
        let mode = self
            .shared
            .mode
            .lock()
            .map_err(|_| "Mode lock unavailable")?;
        if !mode.can_control() || !self.shared.active.load(Ordering::Acquire) {
            return Err("Full mode required".into());
        }
        let mut grants = self
            .shared
            .agent
            .lock()
            .map_err(|_| "Agent lock unavailable")?;
        grants.retain(|_, g| g.active());
        if grants.len() >= 4 {
            return Err("Maximum four window sessions".into());
        }
        if grants.values().any(|g| g.window() == grant.window()) {
            return Err("Window already approved".into());
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        if foreground_input {
            let _ = crate::physical_input::start();
        }
        grants.insert(id.clone(), grant);
        Ok(id)
    }
    #[cfg(windows)]
    pub fn revoke_agent(&self) {
        self.reset_desktop_profile();
        self.shared.activity.revoke();
        self.shared.desktop_manager.sweep();
        if let Ok(mut a) = self.shared.agent.lock() {
            for (_, mut grant) in std::mem::take(&mut *a) {
                self.shared.retire(grant.retire());
            }
        }
    }
    #[cfg(windows)]
    pub fn revoke_agent_session(&self, id: &str) {
        if let Ok(mut a) = self.shared.agent.lock()
            && let Some(mut grant) = a.remove(id)
        {
            crate::physical_input::cancel();
            crate::activity_hud::clear();
            self.shared.retire(grant.retire());
        }
    }
    #[cfg(windows)]
    pub fn cursor_enabled(&self) -> bool {
        self.shared.cursor.enabled()
    }
    #[cfg(windows)]
    pub fn reset_cursor_override(&self) {
        self.shared.cursor.reset();
    }
    #[cfg(windows)]
    pub fn clipboard_access(&self) -> bool {
        self.shared.clipboard_access.load(Ordering::Acquire) & 1 == 1
    }
    #[cfg(windows)]
    fn set_profile_clipboard(&self, enabled: bool) {
        self.shared
            .clipboard_access
            .update(Ordering::AcqRel, Ordering::Acquire, |old| {
                if old & 1 == u64::from(enabled) {
                    old
                } else {
                    old.wrapping_add(1)
                }
            });
    }
    #[cfg(windows)]
    fn reset_desktop_profile(&self) {
        let _profile = self
            .shared
            .desktop_profile
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.shared.mode_desktop.store(false, Ordering::Release);
        self.shared.desktop_epoch.fetch_add(1, Ordering::AcqRel);
        crate::activity_hud::reset();
        crate::physical_input::stop();
        self.shared.extras.reset();
        self.set_profile_clipboard(false);
        self.shared.cursor.set_profile(false);
    }
    #[cfg(windows)]
    pub fn enable_mode_desktop(&self) -> Result<(), String> {
        let _ = crate::physical_input::start();
        let epoch = self.shared.desktop_epoch.load(Ordering::Acquire);
        let current = *self.shared.mode.lock().map_err(|_| "Mode unavailable")?;
        if !current.can_control() || !self.shared.active.load(Ordering::Acquire) {
            return Err("Full or Unlock required".into());
        }
        let grant = crate::owned_app::AppGrant::open_mode(
            self.shared.desktop_manager.clone(),
            self.shared.workspace.root().to_path_buf(),
            self.shared.mode.clone(),
        )?;
        let _profile = self
            .shared
            .desktop_profile
            .lock()
            .map_err(|_| "Desktop profile lock unavailable")?;
        let mode = self.shared.mode.lock().map_err(|_| "Mode unavailable")?;
        let mut app = self
            .shared
            .app
            .lock()
            .map_err(|_| "Application lock unavailable")?;
        if *mode != current
            || !self.shared.active.load(Ordering::Acquire)
            || self.shared.desktop_epoch.load(Ordering::Acquire) != epoch
        {
            return Err("Mode changed".into());
        }
        if let Some(mut old) = app.replace(grant) {
            self.shared.retire(old.retire());
        }
        self.shared.extras.apply_profile(current);
        self.set_profile_clipboard(current == Mode::Unlock);
        self.shared.cursor.set_profile(true);
        self.shared.mode_desktop.store(true, Ordering::Release);
        Ok(())
    }
    #[cfg(windows)]
    pub fn agent_sessions(&self) -> Vec<(String, String)> {
        self.shared
            .agent
            .lock()
            .map(|a| {
                a.iter()
                    .filter(|(_, g)| g.active())
                    .map(|(id, g)| (id.clone(), g.title().to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(windows)]
    pub fn agent_title(&self) -> Option<String> {
        let sessions = self.agent_sessions();
        match sessions.len() {
            0 => None,
            1 => Some(sessions[0].1.clone()),
            n => Some(format!("{n} approved windows")),
        }
    }
    #[cfg(windows)]
    pub fn approve_app_local(&self, path: &std::path::Path) -> Result<(), String> {
        self.approve_app_local_with_images(path, false)
    }
    #[cfg(windows)]
    pub fn approve_app_local_with_images(
        &self,
        path: &std::path::Path,
        images: bool,
    ) -> Result<(), String> {
        self.revoke_app();
        let grant = crate::owned_app::AppGrant::open_local(
            self.shared.desktop_manager.clone(),
            path,
            self.shared.workspace.root().to_path_buf(),
            self.shared.mode.clone(),
            images,
        )?;
        *self
            .shared
            .app
            .lock()
            .map_err(|_| "Application lock unavailable")? = Some(grant);
        Ok(())
    }
    #[cfg(windows)]
    pub fn revoke_app(&self) {
        if let Ok(mut app) = self.shared.app.lock()
            && let Some(mut grant) = app.take()
        {
            self.shared.retire(grant.retire());
        }
    }
    #[cfg(windows)]
    pub fn app_name(&self) -> Option<String> {
        self.shared
            .app
            .lock()
            .ok()?
            .as_ref()
            .filter(|a| a.active())
            .map(|a| {
                if a.images() {
                    format!("{} · images allowed", a.name())
                } else {
                    a.name().to_owned()
                }
            })
    }
    #[cfg(windows)]
    pub fn approve_browser_local(&self, path: &std::path::Path) -> Result<(), String> {
        self.revoke_browser();
        let grant = crate::browser_bridge::BrowserGrant::open_local(
            self.shared.desktop_manager.clone(),
            path,
            self.shared.mode.clone(),
            self.shared.workspace.root().to_path_buf(),
            &self.shared.profile_namespace,
        )?;
        let old = self
            .shared
            .browser
            .lock()
            .map_err(|_| "Browser lock unavailable")?
            .replace(grant);
        if let Some(mut grant) = old {
            self.shared.retire(grant.retire());
        }
        Ok(())
    }
    #[cfg(windows)]
    pub fn revoke_browser(&self) {
        let old = self.shared.browser.lock().ok().and_then(|mut b| b.take());
        if let Some(mut grant) = old {
            self.shared.retire(grant.retire());
        }
    }
    #[cfg(windows)]
    pub fn browser_name(&self) -> Option<String> {
        self.shared
            .browser
            .lock()
            .ok()?
            .as_ref()
            .filter(|b| b.active())
            .map(|b| b.name().to_owned())
    }
    #[cfg(windows)]
    pub fn terminal_control_local(&self, name: &str, args: Value) -> Result<Value, String> {
        if !self.shared.active.load(Ordering::Acquire) {
            return Err("Server stopped".into());
        }
        if !matches!(
            name,
            "terminal_list"
                | "terminal_transcript_local"
                | "terminal_input"
                | "terminal_stop"
                | "terminal_close"
        ) {
            return Err("Unsupported local terminal control".into());
        }
        self.shared.terminals.call(name, args)
    }
    #[cfg(windows)]
    pub fn clear_terminal_sessions(&self) {
        self.shared.terminals.clear();
    }
    pub fn begin_shutdown(&self) {
        self.shared.active.store(false, Ordering::Release);
        #[cfg(windows)]
        {
            self.reset_desktop_profile();
            self.shared.activity.revoke();
            self.shared.desktop_manager.revoke_all();
            self.shared.terminals.shutdown();
            if let Ok(a) = self.shared.agent.lock() {
                for g in a.values() {
                    g.revoke();
                }
            }
            if let Ok(a) = self.shared.app.lock()
                && let Some(g) = a.as_ref()
            {
                g.revoke();
            }
            if let Ok(b) = self.shared.browser.lock()
                && let Some(g) = b.as_ref()
            {
                g.revoke();
            }
        }
    }
    pub fn shutdown(&mut self) -> Result<(), String> {
        self.begin_shutdown();
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut failures = Vec::new();
        #[cfg(windows)]
        {
            self.revoke_agent();
            self.revoke_app();
            self.revoke_browser();
            if let Ok(mut retired) = self.shared.retired.lock() {
                let mut pending = Vec::new();
                for worker in retired.drain(..) {
                    let mut slot = Some(worker);
                    if !join_until(&mut slot, deadline) {
                        if let Some(w) = slot {
                            pending.push(w);
                        }
                        failures.push("agent worker");
                    }
                }
                *retired = pending;
            } else {
                failures.push("agent registry");
            }
            match self.shared.elevation.try_lock() {
                Ok(mut broker) => {
                    if broker.has_running() {
                        failures.push("elevated process still running; close it locally");
                    }
                }
                Err(_) => failures.push("UAC request still pending"),
            }
            if !self
                .shared
                .terminals
                .wait_shutdown(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                failures.push("terminal worker");
            }
        }
        if !join_until(&mut self.join, deadline) {
            failures.push("HTTP server");
        } else if let Ok(mut registry) = self.shared.work.lock() {
            registry.clear_connection();
        } else {
            failures.push("work registry");
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!("Shutdown not confirmed: {}", failures.join(", ")))
        }
    }
    #[cfg(windows)]
    pub fn set_bound_desktops(&self, ids: &[String]) -> Result<(), String> {
        let ids = crate::virtual_desktops::normalize_bindings(ids)?;
        self.shared.desktop_manager.set_bound(ids.clone())?;
        *self
            .shared
            .bound_desktops
            .lock()
            .map_err(|_| "Desktop binding state unavailable")? = ids;
        Ok(())
    }
    pub fn token(&self) -> &str {
        &self.token
    }
    pub fn has_successful_rpc(&self) -> bool {
        self.shared.rpc_epoch.load(Ordering::Acquire) & 1 != 0
    }
    pub fn reset_rpc_confirmation(&self) {
        let _ = self
            .shared
            .rpc_epoch
            .try_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
                Some((epoch & !1).wrapping_add(2))
            });
    }
    pub fn is_running(&self) -> bool {
        self.join.as_ref().is_some_and(|j| !j.is_finished())
    }
}
impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
pub(crate) fn join_until(
    worker: &mut Option<thread::JoinHandle<()>>,
    deadline: std::time::Instant,
) -> bool {
    while worker.as_ref().is_some_and(|w| !w.is_finished()) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    worker.take().is_none_or(|w| w.join().is_ok())
}
