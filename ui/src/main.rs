#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app_icon;
mod browser_settings;
mod bundle;
mod connection_indicator;
mod desktop_bindings;
mod i18n;
mod icons;
mod picker;
mod settings;
mod toggle_switch;
mod tray;
mod tunnel;
mod update;
mod updates_ui;
use gpui::{
    App, Application, Bounds, Context, DispatchPhase, FocusHandle, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString,
    TitlebarOptions, Window, WindowAppearance, WindowBounds, WindowOptions, canvas, div, fill,
    point, prelude::*, px, rgb, size,
};
use i18n::Language;
use locmcp_core::{
    browser,
    policy::{Mode, Workspace},
    server::LocalServer,
};
use settings::{Settings, Theme};
use std::sync::{Arc, Mutex};
use updates_ui::State as UpdateState;

gpui::actions!(locmcp, [FocusConnection]);

#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    panel: u32,
    raised: u32,
    text: u32,
    second: u32,
    muted: u32,
    line: u32,
    accent: u32,
    positive: u32,
    negative: u32,
}
impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x141415,
                panel: 0x19191b,
                raised: 0x232325,
                text: 0xededed,
                second: 0xa1a1a6,
                muted: 0x85858b,
                line: 0x303033,
                accent: 0xe9ad71,
                positive: 0x4cc38a,
                negative: 0xe5484d,
            }
        } else {
            Self {
                bg: 0xfafafa,
                panel: 0xffffff,
                raised: 0xf4f4f5,
                text: 0x171717,
                second: 0x525252,
                muted: 0x737373,
                line: 0xe2e2e3,
                accent: 0x925319,
                positive: 0x16a34a,
                negative: 0xdc2626,
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Settings,
    Tunnel,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Id,
    Key,
}
struct ShutdownBatch {
    server: Option<LocalServer>,
    remote: Option<LocalServer>,
    tunnel: Option<tunnel::Tunnel>,
}
impl ShutdownBatch {
    fn stop(mut self) -> (Self, Result<(), String>) {
        let mut failures = Vec::new();
        if let Some(t) = &self.tunnel {
            match t.stop() {
                Ok(()) => {
                    self.tunnel.take();
                }
                Err(e) => {
                    log_failure(Source::Tunnel, Failure::ShutdownFailed);
                    failures.push(e);
                }
            }
        }
        for slot in [&mut self.remote, &mut self.server] {
            if let Some(mut server) = slot.take()
                && let Err(e) = server.shutdown()
            {
                log_failure(Source::Core, Failure::ShutdownFailed);
                failures.push(e);
                *slot = Some(server);
            }
        }
        let result = if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        };
        (self, result)
    }
}
struct Console {
    update: UpdateState,
    mode: Arc<Mutex<Mode>>,
    settings: Settings,
    server: Option<LocalServer>,
    tunnel: Option<tunnel::Tunnel>,
    tunnel_ready: bool,
    starting: bool,
    gateway_error: bool,
    tunnel_problem: Option<tunnel::Problem>,
    tunnel_started: Option<std::time::Instant>,
    refresh_pending: bool,
    readiness_generation: u64,
    tunnel_server: Option<LocalServer>,
    local_mode: Option<Arc<Mutex<Mode>>>,
    page: Page,
    message: String,
    id_draft: String,
    key_draft: String,
    id_focus: FocusHandle,
    key_focus: FocusHandle,
    select_all: bool,
    clear_key: bool,
    page_scroll: ScrollHandle,
    scroll_drag: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    pending_mode: Option<Mode>,
    modal_focus: FocusHandle,
    connection_focus: FocusHandle,
    connection_press: connection_indicator::Press,
    picker_pending: bool,
    hud_motion: toggle_switch::Motion,
    hud_focus: FocusHandle,
    browser_motion: toggle_switch::Motion,
    browser_toggle_focus: FocusHandle,
    stopping: bool,
    close_after_stop: bool,
    stop_failed: bool,
    tray: Option<tray::Tray>,
    window_icons: Option<app_icon::WindowIcons>,
    desktop_inventory: Result<Vec<locmcp_core::virtual_desktops::VirtualDesktop>, String>,
    desktop_binding_feedback: Option<String>,
}
impl Console {
    fn new(cx: &mut Context<Self>) -> Self {
        let (mut settings, mut message) = match Settings::load() {
            Ok(s) => (s, String::new()),
            Err(e) => {
                log_failure(Source::Settings, Failure::InitializationFailed);
                (Settings::default(), e)
            }
        };
        locmcp_core::activity_hud::configure(
            settings.activity_hud,
            settings.language == Language::Russian,
        );
        if locmcp_core::audit::initialize().is_err() {
            message = "Security audit unavailable. Check write access to the Logs folder.".into();
        }
        if let Err(e) = settings.initialize_workspace() {
            log_failure(Source::Files, Failure::InitializationFailed);
            message = format!("Could not initialize workspace: {e}");
        }
        if settings.browser.as_ref().is_none_or(|p| {
            !p.is_file()
                || !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    matches!(
                        n.to_ascii_lowercase().as_str(),
                        "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe"
                    )
                })
        }) {
            settings.browser = browser::discover()
                .into_iter()
                .find(|b| {
                    b.path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| {
                            matches!(
                                n.to_ascii_lowercase().as_str(),
                                "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe"
                            )
                        })
                })
                .map(|b| b.path);
        }
        cx.spawn(async move |weak, cx| {
            let mut observed = (false, false);
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let path = match weak.update(cx, |this, cx| {
                    let confirmed = (
                        this.server
                            .as_ref()
                            .is_some_and(LocalServer::has_successful_rpc),
                        this.tunnel_server
                            .as_ref()
                            .is_some_and(LocalServer::has_successful_rpc),
                    );
                    if confirmed != observed {
                        observed = confirmed;
                        cx.notify();
                    }
                    if (this.server.is_some() && !this.active())
                        || (this.tunnel.is_some()
                            && (!this.active()
                                || !this.tunnel.as_ref().is_some_and(|t| t.running())
                                || !this.tunnel_server.as_ref().is_some_and(|s| s.is_running())))
                    {
                        if !this.stopping && !this.stop_failed {
                            this.gateway_error = !this.active();
                            if let Some(tunnel) = &this.tunnel {
                                this.tunnel_problem = tunnel::recent_problem(tunnel.health_path())
                                    .or(this.tunnel_problem)
                                    .or(Some(tunnel::Problem::Lost));
                            }
                            if this.tunnel.as_ref().is_some_and(|t| !t.running()) {
                                log_failure(Source::Tunnel, Failure::ConnectionLost);
                            }
                            if !this.active()
                                || !this.tunnel_server.as_ref().is_some_and(|s| s.is_running())
                            {
                                log_failure(Source::Core, Failure::ConnectionLost);
                            }
                            this.request_shutdown(false, cx);
                        }
                        cx.notify();
                    }
                    if this.page == Page::Settings && !this.settings.bound_desktops.is_empty() {
                        let inventory = locmcp_core::virtual_desktops::discover();
                        if inventory != this.desktop_inventory {
                            this.desktop_inventory = inventory;
                            cx.notify();
                        }
                    }
                    if this.refresh_pending {
                        None
                    } else {
                        this.tunnel
                            .as_ref()
                            .map(|t| (t.health_path().to_owned(), this.readiness_generation))
                    }
                }) {
                    Ok(path) => path,
                    Err(_) => break,
                };
                if let Some((path, generation)) = path {
                    let probe_path = path.clone();
                    let ready = cx
                        .background_executor()
                        .spawn(async move { tunnel::probe(&probe_path) })
                        .await;
                    if weak
                        .update(cx, |this, cx| {
                            if this
                                .tunnel
                                .as_ref()
                                .is_some_and(|t| t.health_path() == path)
                                && this.readiness_generation == generation
                                && this.apply_probe(ready)
                            {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        Self {
            update: UpdateState::Idle,
            mode: Arc::new(Mutex::new(settings.safe_mode(false))),
            settings,
            server: None,
            tunnel: None,
            tunnel_ready: false,
            starting: false,
            gateway_error: false,
            tunnel_problem: None,
            tunnel_started: None,
            refresh_pending: false,
            readiness_generation: 0,
            tunnel_server: None,
            local_mode: None,
            page: Page::Home,
            message,
            id_draft: String::new(),
            key_draft: String::new(),
            id_focus: cx.focus_handle(),
            key_focus: cx.focus_handle(),
            select_all: false,
            clear_key: false,
            page_scroll: ScrollHandle::new(),
            scroll_drag: std::rc::Rc::new(std::cell::Cell::new(None)),
            pending_mode: None,
            modal_focus: cx.focus_handle(),
            connection_focus: cx.focus_handle(),
            connection_press: Default::default(),
            picker_pending: false,
            hud_motion: Default::default(),
            hud_focus: cx.focus_handle(),
            browser_motion: Default::default(),
            browser_toggle_focus: cx.focus_handle(),
            stopping: false,
            close_after_stop: false,
            stop_failed: false,
            tray: None,
            window_icons: None,
            desktop_inventory: locmcp_core::virtual_desktops::discover(),
            desktop_binding_feedback: None,
        }
    }
    fn install_tray(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.window_icons = app_icon::WindowIcons::install(window);
        let small_icon = self
            .window_icons
            .as_ref()
            .and_then(app_icon::WindowIcons::small);
        match tray::Tray::new(window, self.settings.language, small_icon) {
            Ok(tray) => self.tray = Some(tray),
            Err(e) => {
                log_failure(Source::Ui, Failure::OperationFailed);
                self.message = e;
                cx.notify();
                return;
            }
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                if weak
                    .update(cx, |this, cx| {
                        let available = !this.stopping
                            && !this.stop_failed
                            && this.tunnel.as_ref().is_some_and(|t| t.running());
                        let actions = this
                            .tray
                            .as_ref()
                            .map(|t| t.take_actions(this.settings.language, available))
                            .unwrap_or_default();
                        if actions.close {
                            this.request_shutdown(true, cx);
                        } else {
                            if actions.tunnel_ui {
                                this.open_tunnel_ui(cx);
                            }
                            if actions.workspace && !tray::open_folder(&this.settings.workspace) {
                                this.tray_folder_error("Could not open the workspace folder.", cx);
                            }
                            if actions.logs
                                && !std::env::current_exe()
                                    .ok()
                                    .and_then(|exe| exe.parent().map(|parent| parent.join("Logs")))
                                    .is_some_and(|path| tray::open_folder(&path))
                            {
                                this.tray_folder_error("Could not open the Logs folder.", cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn tray_folder_error(&mut self, message: &str, cx: &mut Context<Self>) {
        log_failure(Source::Ui, Failure::OperationFailed);
        self.message = message.into();
        if let Some(tray) = &self.tray {
            tray.show();
        }
        cx.notify();
    }
    fn open_tunnel_ui(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> Result<(), String> {
            if self.stopping || self.stop_failed {
                return Err("Tunnel is stopping.".into());
            }
            let tunnel = self.tunnel.as_ref().ok_or("Connect the tunnel first.")?;
            let url = tunnel.ui_url()?;
            cx.open_url(&url);
            Ok(())
        })();
        if let Err(e) = result {
            log_failure(Source::Tunnel, Failure::OperationFailed);
            self.message = e;
            if let Some(tray) = &self.tray {
                tray.show();
            }
            cx.notify();
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh_pending || self.stopping || self.stop_failed {
            return;
        }
        self.desktop_inventory = locmcp_core::virtual_desktops::discover();
        self.readiness_generation = self.readiness_generation.wrapping_add(1);
        let generation = self.readiness_generation;
        let Some(path) = self.tunnel.as_ref().map(|t| t.health_path().to_owned()) else {
            cx.notify();
            return;
        };
        self.refresh_pending = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let probe_path = path.clone();
            let ready = cx
                .background_executor()
                .spawn(async move { tunnel::probe(&probe_path) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.readiness_generation == generation {
                    this.refresh_pending = false;
                    if this
                        .tunnel
                        .as_ref()
                        .is_some_and(|t| t.health_path() == path)
                        && !this.stopping
                        && !this.stop_failed
                    {
                        this.apply_probe(ready);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn active(&self) -> bool {
        self.server.as_ref().is_some_and(|s| s.is_running())
    }
    fn persist(&mut self, success: &str) {
        self.message = match self.settings.save() {
            Ok(()) => success.into(),
            Err(e) => {
                log_failure(Source::Settings, Failure::PersistenceFailed);
                format!("Could not save settings: {e}")
            }
        };
    }
    fn choose_path(&mut self, kind: picker::Kind, cx: &mut Context<Self>) {
        if self.picker_pending {
            return;
        }
        if kind == picker::Kind::Workspace && self.active() {
            self.message = "Stop local server before changing workspace.".into();
            cx.notify();
            return;
        }
        let initial = match kind {
            picker::Kind::Workspace => Some(self.settings.workspace.clone()),
            picker::Kind::Browser => self
                .settings
                .browser
                .as_ref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf()),
        }
        .filter(|p| p.is_dir());
        let receiver = match picker::open(kind, initial, self.settings.language) {
            Ok(r) => r,
            Err(e) => {
                log_failure(Source::Ui, Failure::OperationFailed);
                self.message = e;
                cx.notify();
                return;
            }
        };
        self.picker_pending = true;
        self.message = "Choose a path in the open dialog.".into();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = loop {
                match receiver.try_recv() {
                    Ok(result) => break result,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        break Err("File dialog unavailable.".into());
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                if weak.update(cx, |_, _| ()).is_err() {
                    return;
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.picker_pending = false;
                this.message.clear();
                match result {
                    Ok(Some(path)) if kind == picker::Kind::Workspace => {
                        if this.active() {
                            this.message = "Stop local server before changing workspace.".into();
                        } else {
                            match this.settings.choose_workspace(path) {
                                Ok(()) => {
                                    this.settings.local_write = false;
                                    this.settings.remote_write = false;
                                    *this.mode.lock().unwrap() = Mode::Read;
                                    this.persist("Workspace saved.");
                                }
                                Err(e) => {
                                    log_failure(Source::Settings, Failure::OperationFailed);
                                    this.message = e;
                                }
                            }
                        }
                    }
                    Ok(Some(path)) => {
                        if path.is_file()
                            && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                                matches!(
                                    n.to_ascii_lowercase().as_str(),
                                    "msedge.exe" | "chrome.exe" | "chromium.exe" | "brave.exe"
                                )
                            })
                        {
                            this.settings.browser = Some(path);
                            this.browser_settings_changed("Browser saved.");
                        } else {
                            this.message = "Choose Edge, Chrome, Chromium or Brave.".into();
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log_failure(Source::Ui, Failure::OperationFailed);
                        this.message = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn take_shutdown_batch(&mut self) -> ShutdownBatch {
        self.refresh_pending = false;
        self.readiness_generation = self.readiness_generation.wrapping_add(1);
        for server in [&self.server, &self.tunnel_server].into_iter().flatten() {
            server.begin_shutdown();
        }
        self.tunnel_ready = false;
        self.pending_mode = None;
        locmcp_core::agent_cursor::hide();
        if let Ok(mut mode) = self.mode.lock() {
            *mode = Mode::Read;
        }
        if let Some(local) = self.local_mode.take() {
            self.mode = local;
        }
        if let Ok(mut mode) = self.mode.lock() {
            *mode = Mode::Read;
        }
        ShutdownBatch {
            server: self.server.take(),
            remote: self.tunnel_server.take(),
            tunnel: self.tunnel.take(),
        }
    }
    fn restore_shutdown_batch(&mut self, batch: ShutdownBatch) {
        self.server = batch.server;
        self.tunnel_server = batch.remote;
        self.tunnel = batch.tunnel;
    }
    fn shutdown_connection(&mut self) -> Result<(), String> {
        let (batch, result) = self.take_shutdown_batch().stop();
        self.restore_shutdown_batch(batch);
        result
    }
    fn request_shutdown(&mut self, close: bool, cx: &mut Context<Self>) {
        self.starting = false;
        self.close_after_stop |= close;
        if self.stopping {
            return;
        }
        self.connection_press.cancel();
        self.stopping = true;
        self.stop_failed = false;
        self.message = "Stopping…".into();
        let batch = self.take_shutdown_batch();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (batch, result) = cx
                .background_executor()
                .spawn(async move { batch.stop() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.restore_shutdown_batch(batch);
                this.stopping = false;
                this.stop_failed = result.is_err();
                if this.stop_failed {
                    log_failure(Source::Core, Failure::OperationFailed);
                }
                let close = this.close_after_stop && !this.stop_failed;
                if this.close_after_stop
                    && this.stop_failed
                    && let Some(tray) = &this.tray
                {
                    tray.show();
                }
                this.close_after_stop = false;
                this.message = match result {
                    Ok(()) if this.gateway_error => "Gateway connection lost.".into(),
                    Ok(()) => this
                        .tunnel_problem
                        .map_or("Disconnected.", tunnel::Problem::label)
                        .into(),
                    Err(e) => e,
                };
                cx.notify();
                if matches!(this.update, UpdateState::Installing(_)) {
                    if this.stop_failed || close {
                        this.update = UpdateState::Status("Update canceled. Check again.");
                    } else if let UpdateState::Installing(prepared) =
                        std::mem::replace(&mut this.update, UpdateState::Idle)
                    {
                        match prepared.launch() {
                            Ok(()) => {
                                this.tray.take();
                                cx.quit();
                                return;
                            }
                            Err(reason) => this.update = UpdateState::Status(reason),
                        }
                    }
                }
                if close {
                    this.tray.take();
                    cx.quit();
                }
            });
        })
        .detach();
    }
    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.stopping || self.starting {
            return;
        }
        if self.picker_pending {
            self.message = "Close the file dialog before connecting.".into();
            return;
        }
        self.gateway_error = false;
        self.tunnel_problem = None;
        self.tunnel_started = None;
        if self.server.is_some() || self.tunnel_server.is_some() || self.tunnel.is_some() {
            self.request_shutdown(false, cx);
            return;
        }
        self.starting = true;
        self.message.clear();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(16))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if std::mem::take(&mut this.starting) {
                    this.start_connection();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn start_connection(&mut self) {
        self.stop_tunnel();
        self.server.take();
        self.pending_mode = None;
        *self.mode.lock().unwrap() = self.settings.safe_mode(false);
        match Workspace::open(&self.settings.workspace)
            .and_then(|w| LocalServer::start(w, self.mode.clone()))
        {
            Ok(s) => {
                self.server = Some(s);
                self.sync_desktop_bindings();
            }
            Err(e) => {
                self.gateway_error = true;
                log_failure(Source::Core, Failure::OperationFailed);
                self.message = e;
                return;
            }
        }
        if self.settings.tunnel_configured() {
            if let Err(e) = self.start_tunnel() {
                self.tunnel_problem = Some(tunnel::Problem::Lost);
                self.stop_tunnel();
                self.server.take();
                log_failure(Source::Tunnel, Failure::OperationFailed);
                self.message = e;
                return;
            }
            self.message.clear();
        } else {
            self.message = "Local server active.".into();
        }
    }
    fn control_server(&self) -> Option<&LocalServer> {
        if self.tunnel.is_some() {
            self.tunnel_server.as_ref()
        } else {
            self.server.as_ref()
        }
    }
    fn apply_mode(&mut self, mode: Mode) {
        if self.stopping || self.stop_failed {
            return;
        }
        if *self.mode.lock().unwrap() == mode {
            self.pending_mode = None;
            if matches!(mode, Mode::Read | Mode::Write)
                && self.settings.safe_mode(self.tunnel.is_some()) != mode
            {
                self.settings.remember_mode(self.tunnel.is_some(), mode);
                if let Err(e) = self.settings.save() {
                    log_failure(Source::Settings, Failure::PersistenceFailed);
                    self.message = format!("Could not save safe mode: {e}");
                }
            }
            return;
        }
        locmcp_core::agent_cursor::hide();
        *self.mode.lock().unwrap() = Mode::Read;
        if let Some(server) = self.control_server() {
            server.revoke_agent();
            server.revoke_app();
            server.revoke_browser();
        }
        if let Some(server) = self.control_server() {
            server.clear_terminal_sessions();
        }
        *self.mode.lock().unwrap() = mode;
        self.pending_mode = None;
        self.message.clear();
        if matches!(mode, Mode::Read | Mode::Write) {
            self.settings.remember_mode(self.tunnel.is_some(), mode);
            if let Err(e) = self.settings.save() {
                log_failure(Source::Settings, Failure::PersistenceFailed);
                self.message = format!("Could not save safe mode: {e}");
            }
        }
        if mode.can_control() {
            if let Some(server) = self.control_server()
                && let Err(e) = server.enable_mode_desktop()
            {
                *self.mode.lock().unwrap() = Mode::Read;
                log_failure(Source::Desktop, Failure::OperationFailed);
                self.message = e;
                return;
            }
            if let Err(e) = self.sync_browser() {
                log_failure(Source::Browser, Failure::OperationFailed);
                self.message = e;
            }
        }
    }
    fn request_mode(&mut self, mode: Mode, window: &mut Window) {
        if self.stopping || self.stop_failed {
            return;
        }
        match mode {
            Mode::Read => self.apply_mode(mode),
            Mode::Write if self.tunnel.is_none() => self.apply_mode(mode),
            Mode::Write | Mode::Full | Mode::Unlock => {
                self.pending_mode = Some(mode);
                self.modal_focus.focus(window);
            }
        }
    }
    fn navigate(&mut self, page: Page) {
        self.connection_press.cancel();
        if page != self.page {
            self.page_scroll = ScrollHandle::new();
            self.scroll_drag.set(None);
        }
        self.pending_mode = None;
        self.key_draft.clear();
        self.id_draft.clear();
        self.clear_key = false;
        self.select_all = false;
        self.page = page;
        self.message.clear();
        self.desktop_binding_feedback = None;
        if page == Page::Settings && !self.settings.bound_desktops.is_empty() {
            self.desktop_inventory = locmcp_core::virtual_desktops::discover();
        }
        if page == Page::Tunnel {
            self.id_draft = self.settings.tunnel_id.clone();
        }
    }
    fn connection_snapshot(&self) -> connection_indicator::Snapshot {
        connection_indicator::Snapshot {
            starting: self.starting,
            gateway_error: self.gateway_error,
            tunnel_error: self.tunnel_problem.is_some(),
            local_confirmed: self
                .server
                .as_ref()
                .is_some_and(LocalServer::has_successful_rpc),
            remote_confirmed: self
                .tunnel_server
                .as_ref()
                .is_some_and(LocalServer::has_successful_rpc),
            gateway: self.server.as_ref().map(LocalServer::is_running).into(),
            tunnel: self.tunnel.as_ref().map(tunnel::Tunnel::running).into(),
            tunnel_endpoint: self
                .tunnel_server
                .as_ref()
                .map(LocalServer::is_running)
                .into(),
            tunnel_configured: self.settings.tunnel_configured(),
            tunnel_ready: self.tunnel_ready,
            stopping: self.stopping,
            stop_failed: self.stop_failed,
        }
    }

    fn apply_probe(&mut self, (ready, reason): (bool, Option<tunnel::Problem>)) -> bool {
        let timed_out = self
            .tunnel_started
            .is_some_and(|t| t.elapsed().as_secs() >= 30);
        let problem = if ready {
            None
        } else {
            reason
                .or(self.tunnel_problem)
                .or_else(|| (self.tunnel_ready || timed_out).then_some(tunnel::Problem::Lost))
        };
        if self.tunnel_ready == ready && self.tunnel_problem == problem {
            return false;
        }
        if !ready {
            if let Some(server) = &self.tunnel_server {
                server.reset_rpc_confirmation();
            }
            if self.tunnel_ready {
                log_failure(Source::Tunnel, Failure::ConnectionLost);
            }
        }
        if let Some(issue) = problem {
            self.message = issue.label().into();
        } else if self
            .tunnel_problem
            .is_some_and(|old| self.message == old.label())
        {
            self.message.clear();
        }
        self.tunnel_ready = ready;
        self.tunnel_problem = problem;
        true
    }
    fn stop_tunnel(&mut self) {
        self.refresh_pending = false;
        self.readiness_generation = self.readiness_generation.wrapping_add(1);
        self.tunnel_ready = false;
        locmcp_core::agent_cursor::hide();
        if self.tunnel.is_some() {
            *self.mode.lock().unwrap() = Mode::Read;
        }
        self.tunnel_server.take();
        self.tunnel.take();
        if let Some(local) = self.local_mode.take() {
            self.mode = local;
        }
        *self.mode.lock().unwrap() = Mode::Read;
    }
    fn start_tunnel(&mut self) -> Result<(), String> {
        let path = tunnel::bundled_client()?;
        let remote_mode = Arc::new(Mutex::new(self.settings.safe_mode(true)));
        let server = Workspace::open(&self.settings.workspace).and_then(|w| {
            LocalServer::start_with_profile_scope(
                w,
                remote_mode.clone(),
                &format!("tunnel:{}", self.settings.tunnel_id),
            )
        })?;
        server.set_bound_desktops(&self.settings.bound_desktops)?;
        let mut key = settings::unprotect_key(&self.settings.protected_key)?;
        let result = tunnel::Tunnel::start(
            &path,
            &self.settings.tunnel_id,
            &server.url,
            server.token(),
            &key,
        );
        for b in &mut key {
            unsafe {
                std::ptr::write_volatile(b, 0);
            }
        }
        let t = result?;
        self.local_mode = Some(self.mode.clone());
        self.mode = remote_mode;
        self.tunnel_server = Some(server);
        self.tunnel = Some(t);
        self.tunnel_started = Some(std::time::Instant::now());
        self.tunnel_ready = false;
        Ok(())
    }
    fn save_tunnel(&mut self) {
        if self.active() {
            self.message = "Stop local server before changing tunnel settings.".into();
            return;
        }
        let id = self.id_draft.trim().to_owned();
        if !tunnel::valid_id(&id) {
            self.message = "Enter a valid tunnel ID from OpenAI.".into();
            return;
        }
        let mut next = self.settings.clone();
        next.tunnel_id = id;
        if !self.key_draft.is_empty() {
            if self.key_draft.len() > 4096 || !self.key_draft.bytes().all(|b| b.is_ascii_graphic())
            {
                self.message = "Invalid runtime credentials".into();
                return;
            }
            match settings::protect_key(&self.key_draft) {
                Ok(k) => next.protected_key = k,
                Err(e) => {
                    log_failure(Source::Security, Failure::OperationFailed);
                    self.message = e;
                    return;
                }
            }
        } else if self.clear_key {
            next.protected_key.clear();
        }
        if next.protected_key.is_empty() {
            self.message = "Enter an API key.".into();
            return;
        }
        if next.tunnel_id != self.settings.tunnel_id
            || next.protected_key != self.settings.protected_key
        {
            next.remote_write = false;
        }
        match next.save() {
            Ok(()) => {
                self.settings = next;
                self.tunnel_problem = None;
                self.navigate(Page::Home);
                self.message = "Tunnel settings saved securely.".into();
            }
            Err(e) => {
                log_failure(Source::Settings, Failure::PersistenceFailed);
                self.message = format!("Save failed: {e}");
            }
        }
    }
    fn input(
        &self,
        f: Field,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (id, label, focus, value) = match f {
            Field::Id => (
                "tunnel-id",
                "Tunnel ID",
                &self.id_focus,
                self.id_draft.clone(),
            ),
            Field::Key => (
                "api-key",
                "API key",
                &self.key_focus,
                if self.key_draft.is_empty() {
                    String::new()
                } else {
                    "•".repeat(self.key_draft.len().min(32))
                },
            ),
        };
        let l = self.settings.language;
        let focused = focus.is_focused(window);
        let placeholder = if f == Field::Key && !self.settings.protected_key.is_empty() {
            "Saved key · type to replace"
        } else if f == Field::Key {
            "Enter or paste API key"
        } else {
            "Enter tunnel ID"
        };
        let shown = if value.is_empty() {
            l.text(placeholder).into()
        } else {
            value.clone()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(small(p, l.text(label)))
            .child(
                div()
                    .id(id)
                    .track_focus(focus)
                    .h(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_3()
                    .bg(rgb(p.raised))
                    .border_1()
                    .border_color(rgb(if focused { p.accent } else { p.line }))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .text_color(rgb(if value.is_empty() { p.muted } else { p.text }))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            let handle = if f == Field::Id {
                                &this.id_focus
                            } else {
                                &this.key_focus
                            };
                            handle.focus(window);
                            this.select_all = false;
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "tab" {
                                let handle = if f == Field::Id {
                                    &this.key_focus
                                } else {
                                    &this.id_focus
                                };
                                handle.focus(window);
                                this.select_all = false;
                                cx.notify();
                                return;
                            }
                            let k = &event.keystroke;
                            let target = if f == Field::Id {
                                &mut this.id_draft
                            } else {
                                &mut this.key_draft
                            };
                            if k.modifiers.control && k.key == "a" {
                                this.select_all = true;
                            } else if k.key == "backspace" || k.key == "delete" {
                                if this.select_all {
                                    target.clear();
                                } else {
                                    target.pop();
                                }
                                this.select_all = false;
                            } else {
                                let text = if k.modifiers.control && k.key == "v" {
                                    cx.read_from_clipboard().and_then(|c| c.text())
                                } else if !k.modifiers.control
                                    && !k.modifiers.alt
                                    && !k.modifiers.platform
                                {
                                    k.key_char.clone()
                                } else {
                                    None
                                };
                                if let Some(text) = text {
                                    if this.select_all {
                                        target.clear();
                                        this.select_all = false;
                                    }
                                    let available = 4096usize.saturating_sub(target.len());
                                    target.extend(
                                        text.chars()
                                            .filter(|c| c.is_ascii_graphic())
                                            .take(available),
                                    );
                                }
                            }
                            cx.notify();
                        },
                    ))
                    .child(shown),
            )
    }
}
fn scroll_geometry(height: Pixels, max: Pixels, offset: Pixels) -> Option<(Pixels, Pixels)> {
    if height <= px(0.) || max <= px(0.) {
        return None;
    }
    let thumb = (height * (height / (height + max)))
        .max(px(32.))
        .min(height);
    let travel = height - thumb;
    Some((thumb, travel * ((-offset / max).clamp(0., 1.))))
}
fn scrollbar(
    handle: ScrollHandle,
    drag: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    p: Palette,
    cx: &mut Context<Console>,
) -> impl IntoElement {
    let entity = cx.entity();
    div().w(px(12.)).h_full().flex_shrink_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let max = handle.max_offset().height;
                let Some((thumb, top)) =
                    scroll_geometry(bounds.size.height, max, handle.offset().y)
                else {
                    return;
                };
                let track = Bounds {
                    origin: point(bounds.origin.x + px(2.), bounds.origin.y),
                    size: size(px(8.), bounds.size.height),
                };
                let thumb_bounds = Bounds {
                    origin: point(track.origin.x, track.origin.y + top),
                    size: size(px(8.), thumb),
                };
                window.paint_quad(fill(track, rgb(p.raised)));
                window.paint_quad(fill(thumb_bounds, rgb(p.muted)));
                let travel = bounds.size.height - thumb;
                if travel <= px(0.) {
                    return;
                }
                window.on_mouse_event({
                    let handle = handle.clone();
                    let drag = drag.clone();
                    let entity = entity.clone();
                    move |ev: &MouseDownEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble
                            || ev.button != MouseButton::Left
                            || !bounds.contains(&ev.position)
                        {
                            return;
                        }
                        let local = ev.position.y - bounds.origin.y;
                        let grip = if thumb_bounds.contains(&ev.position) {
                            local - top
                        } else {
                            thumb / 2.
                        };
                        drag.set(Some(grip));
                        let fraction = ((local - grip) / travel).clamp(0., 1.);
                        handle.set_offset(point(px(0.), -(max * fraction)));
                        cx.notify(entity.entity_id());
                    }
                });
                window.on_mouse_event({
                    let drag = drag.clone();
                    move |ev: &MouseUpEvent, phase, _, _| {
                        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                            drag.set(None);
                        }
                    }
                });
                window.on_mouse_event({
                    let handle = handle.clone();
                    let drag = drag.clone();
                    let entity = entity.clone();
                    move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        if !ev.dragging() {
                            drag.set(None);
                            return;
                        }
                        let Some(grip) = drag.get() else {
                            return;
                        };
                        let fraction =
                            ((ev.position.y - bounds.origin.y - grip) / travel).clamp(0., 1.);
                        handle.set_offset(point(px(0.), -(max * fraction)));
                        cx.notify(entity.entity_id());
                    }
                });
            },
        )
        .size_full(),
    )
}
#[cfg(test)]
mod scroll_tests {
    use super::*;
    #[test]
    fn geometry() {
        assert!(scroll_geometry(px(600.), px(0.), px(0.)).is_none());
        assert_eq!(
            scroll_geometry(px(600.), px(600.), px(0.)),
            Some((px(300.), px(0.)))
        );
        assert_eq!(
            scroll_geometry(px(600.), px(600.), px(-600.)),
            Some((px(300.), px(300.)))
        );
        assert_eq!(
            scroll_geometry(px(600.), px(600.), px(-900.)),
            Some((px(300.), px(300.)))
        );
    }
}
struct NavTooltip {
    label: &'static str,
    palette: Palette,
}
impl Render for NavTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .bg(rgb(self.palette.panel))
            .border_1()
            .border_color(rgb(self.palette.line))
            .text_color(rgb(self.palette.text))
            .text_size(px(12.))
            .child(self.label)
    }
}
fn nav_button(
    p: Palette,
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    selected: bool,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let ink = if selected {
        p.accent
    } else if enabled {
        p.second
    } else {
        p.muted
    };
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(if selected { p.accent } else { p.line }))
        .bg(rgb(if selected { p.raised } else { p.panel }))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(rgb(p.raised)))
        })
        .tooltip(move |_, cx| cx.new(|_| NavTooltip { label, palette: p }).into())
        .child(
            gpui::svg()
                .path(icon)
                .size(px(18.))
                .flex_shrink_0()
                .text_color(rgb(ink)),
        )
}
fn section_title(p: Palette, t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(p.text))
        .child(t.into())
}
fn small(p: Palette, t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(p.muted))
        .child(t.into())
}
fn row() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .h(px(36.))
        .flex_shrink_0()
}
fn panel(p: Palette) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .bg(rgb(p.panel))
        .border_1()
        .border_color(rgb(p.line))
        .rounded(px(12.))
        .flex_shrink_0()
}
fn line(p: Palette) -> gpui::Div {
    div().h(px(1.)).bg(rgb(p.line))
}
fn action(
    p: Palette,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(rgb(p.raised))
        .text_color(rgb(p.text))
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(label.into())
}
fn pill(
    p: Palette,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    selected: bool,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(if selected { p.accent } else { p.line }))
        .bg(rgb(if selected { p.raised } else { p.panel }))
        .text_color(rgb(if selected {
            p.accent
        } else if enabled {
            p.text
        } else {
            p.muted
        }))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(rgb(p.raised)))
        })
        .child(label)
}
fn show_diagnostic(message: &str) -> bool {
    !matches!(
        message,
        "" | "Interface refreshed."
            | "Refreshing…"
            | "Update service is not configured yet."
            | "Disconnected."
            | "Stopping…"
            | "Local server active."
            | "Local server stopped."
            | "Workspace saved."
            | "Theme saved."
            | "Language saved."
            | "Browser preference saved."
            | "Browser saved."
            | "Desktop binding saved."
            | "Desktop binding removed."
            | "Tunnel settings saved securely."
            | "Choose a path in the open dialog."
    )
}
#[cfg(test)]
#[test]
fn routine_messages_do_not_reserve_layout() {
    for message in [
        "",
        "Interface refreshed.",
        "Update service is not configured yet.",
        "Disconnected.",
        "Stopping…",
    ] {
        assert!(!show_diagnostic(message));
    }
    for message in [
        "Could not save settings: denied",
        "Tunnel client exited",
        "Enter an API key.",
        "Stop local server before changing workspace.",
    ] {
        assert!(show_diagnostic(message));
    }
}
impl Render for Console {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.settings.language;
        let p = Palette::new(match self.settings.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        });
        let mode = *self.mode.lock().unwrap();
        let mut content = div().flex().flex_col().gap_3().p_4().flex_1().min_h_0();
        match self.page {
            Page::Home => {
                let toggle_connection = cx.listener(|this, _: &(), _, cx| {
                    this.toggle(cx);
                    cx.notify();
                });
                let mut modes = div().flex().gap_1();
                for m in Mode::ALL {
                    modes = modes.child(
                        pill(p, m.label(), l.text(m.label()), mode == m, true).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.request_mode(m, window);
                                cx.notify();
                            }),
                        ),
                    );
                }
                let (control, status_row) = connection_indicator::view(
                    p,
                    l,
                    self.connection_snapshot(),
                    &self.connection_focus,
                    &self.connection_press,
                    move |window, cx| toggle_connection(&(), window, cx),
                );
                let access = panel(p)
                    .child(section_title(
                        p,
                        if self.tunnel.is_some() {
                            l.text("Remote access mode · tunnel")
                        } else {
                            l.text("Local access mode")
                        },
                    ))
                    .child(modes)
                    .child(small(p, l.text(mode.description())));
                let workspace = panel(p)
                    .child(row().child(section_title(p, l.text("Workspace"))).child(
                        action(p, "choose-workspace", l.text("Choose")).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.choose_path(picker::Kind::Workspace, cx);
                            }),
                        ),
                    ))
                    .child(small(
                        p,
                        self.settings.workspace.to_string_lossy().to_string(),
                    ));
                if let UpdateState::Available(offer, _) = &self.update {
                    content = content.child(
                        action(
                            p,
                            "update-link",
                            format!("{} {}", l.text("Update available:"), offer.version),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(Page::Settings);
                            cx.notify();
                        })),
                    );
                }
                content = content.gap_4().child(control).child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .gap_3()
                        .child(status_row)
                        .child(access)
                        .child(workspace),
                );
            }
            Page::Settings => {
                content = content.gap_3();
                let mut themes = div().flex().gap_1();
                for theme in [Theme::System, Theme::Light, Theme::Dark] {
                    themes = themes.child(
                        pill(
                            p,
                            theme.label(),
                            l.text(theme.label()),
                            self.settings.theme == theme,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.settings.theme = theme;
                                this.persist("Theme saved.");
                                cx.notify();
                            }),
                        ),
                    );
                }
                let mut languages = div().flex().gap_1();
                for language in Language::ALL {
                    languages = languages.child(
                        pill(p, language.label(), language.label(), l == language, true)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.language = language;
                                    locmcp_core::activity_hud::configure(
                                        this.settings.activity_hud,
                                        language == Language::Russian,
                                    );
                                    this.persist("Language saved.");
                                    cx.notify();
                                }),
                            ),
                    );
                }
                content = content
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(l.text("Settings")),
                    )
                    .child(
                        panel(p)
                            .child(section_title(p, l.text("Language")))
                            .child(languages),
                    )
                    .child(
                        panel(p)
                            .child(section_title(p, l.text("Appearance")))
                            .child(themes),
                    )
                    .child(panel(p).child(self.desktop_bindings_panel(p, window, cx)))
                    .child(self.browser_panel(p, window, cx))
                    .child(
                        panel(p)
                            .child(section_title(p, l.text("Connection")))
                            .child(
                                row().child(l.text("MCP tunnel")).child(
                                    action(
                                        p,
                                        "tunnel",
                                        if !self.settings.tunnel_configured() {
                                            l.text("Add")
                                        } else {
                                            l.text("Edit")
                                        },
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.navigate(Page::Tunnel);
                                            cx.notify();
                                        }),
                                    ),
                                ),
                            )
                            .child(small(p, l.text(self.connection_snapshot().tunnel_label()))),
                    )
                    .child(self.update_panel(p, cx));
            }
            Page::Tunnel => {
                content = content
                    .child(
                        row()
                            .child(div().text_size(px(24.)).font_weight(gpui::FontWeight::SEMIBOLD).child(l.text("MCP tunnel")))
                            .child(action(p, "back", l.text("Back")).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.navigate(Page::Settings);
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(small(
                        p,
                        l.text("Configure the Secure MCP Tunnel. Credentials stay on this device."),
                    ))
                    .child(
                        panel(p)
                            .child(self.input(Field::Id, p, window, cx))
                            .child(self.input(Field::Key, p, window, cx))
                            .child(small(
                                p,
                                l.text("API key is masked and protected by Windows DPAPI."),
                            ))
                            .child(action(p, "save-tunnel", l.text("Save")).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.save_tunnel();
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(small(p, l.text("Save, then connect from Home. The local server and tunnel start together in Read mode.")));
            }
        }
        let nav = div()
            .flex()
            .gap_1()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.panel))
            .flex_shrink_0()
            .child(
                nav_button(
                    p,
                    "nav-home",
                    icons::HOME,
                    l.text("Home"),
                    self.page == Page::Home,
                    true,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.navigate(Page::Home);
                        cx.notify();
                    }),
                ),
            )
            .child(
                nav_button(
                    p,
                    "nav-settings",
                    icons::SETTINGS,
                    l.text("Settings"),
                    self.page != Page::Home,
                    true,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.navigate(Page::Settings);
                        cx.notify();
                    }),
                ),
            )
            .child(
                nav_button(
                    p,
                    "nav-refresh",
                    icons::REFRESH,
                    l.text("Refresh"),
                    false,
                    !self.refresh_pending && !self.stopping && !self.stop_failed,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                ),
            );
        let modal = self.pending_mode.map(|requested| {
            let unlock = requested == Mode::Unlock;
            let remote=self.tunnel.is_some();
            let write=requested==Mode::Write;
            let entries = [
                (l.text("Files"), if unlock { l.text("Read and edit files outside the selected workspace.") } else { l.text("Read and edit files within the selected workspace.") }),
                (l.text("Terminal"), if write {l.text("Unavailable")} else if unlock {l.text("Run arbitrary PowerShell or CMD commands; elevated PowerShell via Windows UAC.")} else {l.text("Run arbitrary PowerShell or CMD as your Windows user, including outside the workspace.")}),
                (l.text("Browser"), if write {l.text("Unavailable")} else {l.text("Use the selected browser if enabled; dedicated profiles.")}),
                (l.text("Agent Desktop"), if write {l.text("Unavailable")} else if unlock {l.text("Full desktop control plus clipboard, Windows panels, window shortcuts, drag between windows, and closing other apps.")} else {l.text("Control visible windows and the desktop mouse, capture entire monitors, and launch apps.")}),
            ];
            let mut capabilities = div().flex().flex_col().gap_2();
            for (title, description) in entries {
                capabilities = capabilities.child(div().flex().flex_col().gap_1()
                    .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(p.text)).child(title))
                    .child(small(p, description)));
            }
            div().id("permission-modal").absolute().inset_0().occlude()
                .bg(gpui::rgba(0x00000099)).flex().items_center().justify_center().p_4()
                .track_focus(&self.modal_focus)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" { this.pending_mode = None; cx.notify(); }
                }))
                .child(div().w_full().max_w(px(360.)).h(px(if l == Language::Russian { 652. } else if unlock { 588. } else { 544. })).flex_shrink_0().bg(rgb(p.panel)).border_1().border_color(rgb(p.line)).rounded(px(16.)).p_4().flex().flex_col().gap_3()
                    .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).child(l.permission_title(requested.label(), remote)))
                    .child(small(p, if remote { l.text("All callers of this tunnel receive the selected access. Only enable for a trusted private connector.") } else if unlock { l.text("Extended access beyond the workspace.") } else { l.text("Extended control with workspace-scoped file tools.") }))
                    .child(line(p))
                    .child(capabilities)
                    .child(line(p))
                    .child(div().bg(rgb(p.raised)).rounded(px(8.)).p_3().flex().flex_col().gap_1()
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(p.accent)).child(if write {l.text("Current build")} else {l.text("Broad system access")}))
                        .child(small(p, if unlock {
                            l.text("Broad file and command access. Elevated launch uses Windows UAC; elevated processes may outlive Stop. All visible window actions are authorized. Not a sandbox.")
                        } else if write {
                            l.text("The remote connector can create and modify files in this workspace. No terminal, browser or desktop access.")
                        } else {
                            l.text("File tools stay inside the workspace. Shell commands have your Windows user rights, including outside it. Full is not a sandbox. Trust the agent.")
                        })))
                    .child(div().flex().gap_2().flex_shrink_0()
                        .child(pill(p,"permission-cancel",l.text("Cancel"),false,true).on_mouse_down(MouseButton::Left,cx.listener(|this,_,_,cx|{this.pending_mode=None;cx.notify();})))
                        .child(div().id("permission-enable").flex_1().h(px(36.)).rounded(px(8.)).flex().items_center().justify_center()
                            .bg(rgb(p.text)).text_color(rgb(p.bg))
                            .cursor_pointer().hover(|s|s.opacity(0.85))
                            .on_mouse_down(MouseButton::Left,cx.listener(move |this,_,_,cx|{
                                if this.pending_mode==Some(requested) {this.apply_mode(requested);cx.notify();}
                            })).child(l.text("Enable")))))
        });
        div()
            .relative()
            .size_full()
            .bg(rgb(p.bg))
            .text_color(rgb(p.text))
            .text_size(px(14.))
            .flex()
            .flex_col()
            .when(
                self.page == Page::Home && self.pending_mode.is_none(),
                |root| {
                    root.key_context("ConnectionHome").on_action(cx.listener(
                        |this, _: &FocusConnection, window, _| {
                            if !this.stopping {
                                this.connection_focus.focus(window);
                            }
                        },
                    ))
                },
            )
            .when(show_diagnostic(&self.message), |root| {
                root.child(
                    div()
                        .mx_4()
                        .mt_3()
                        .p_3()
                        .flex()
                        .items_start()
                        .gap_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(p.line))
                        .bg(rgb(p.raised))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(rgb(p.text))
                                .child(l.message(&self.message)),
                        )
                        .child(
                            action(p, "dismiss-diagnostic", l.text("Close")).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.message.clear();
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
            .child(if self.page == Page::Home {
                div().flex_1().min_h_0().flex().flex_col().child(content)
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("page-content")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.page_scroll)
                            .child(content.flex_none().w_full()),
                    )
                    .child(scrollbar(
                        self.page_scroll.clone(),
                        self.scroll_drag.clone(),
                        p,
                        cx,
                    ))
            })
            .child(nav)
            .children(modal)
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.shutdown_connection();
    }
}
use locmcp_core::audit::{Failure, Source, diagnostic as log_failure};
fn main() {
    if update::helper_mode() {
        return;
    }
    std::panic::set_hook(Box::new(|_| log_failure(Source::Core, Failure::Panic)));
    let _instance = match settings::instance_lock() {
        Ok(lock) => lock,
        Err(e) => {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MB_ICONINFORMATION, MB_OK, MessageBoxW,
            };
            let msg: Vec<u16> = e.encode_utf16().chain(Some(0)).collect();
            let title: Vec<u16> = "locMCP".encode_utf16().chain(Some(0)).collect();
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    msg.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            return;
        }
    };
    Application::new()
        .with_assets(icons::Assets)
        .run(|cx: &mut App| {
            cx.bind_keys([
                KeyBinding::new("tab", FocusConnection, Some("ConnectionHome")),
                KeyBinding::new("shift-tab", FocusConnection, Some("ConnectionHome")),
            ]);
            let bounds = Bounds::centered(None, size(px(400.), px(740.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("locMCP".into()),
                        ..Default::default()
                    }),
                    is_resizable: false,
                    is_minimizable: true,
                    ..Default::default()
                },
                |window, cx| {
                    let console = cx.new(Console::new);
                    console.update(cx, |this, cx| {
                        this.install_tray(window, cx);
                        if std::env::args_os().nth(1).as_deref() == Some("--updated".as_ref())
                            && !this.message.is_empty()
                        {
                            std::process::exit(4);
                        }
                        if let Some(status) = update::acknowledge() {
                            this.update = UpdateState::Status(status);
                            this.navigate(Page::Settings);
                        } else if this.settings.check_on_start {
                            this.check_updates(cx);
                        }
                    });
                    let weak = console.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        weak.update(cx, |this, cx| {
                            if this.tray.as_ref().is_some_and(|tray| tray.hide()) {
                                return false;
                            }
                            if !this.stopping
                                && this.server.is_none()
                                && this.tunnel_server.is_none()
                                && this.tunnel.is_none()
                            {
                                true
                            } else {
                                this.request_shutdown(true, cx);
                                false
                            }
                        })
                        .unwrap_or(true)
                    });
                    console
                },
            )
            .inspect_err(|_| log_failure(Source::Ui, Failure::InitializationFailed))
            .expect("Open locMCP window");
            cx.activate(true);
        });
}
