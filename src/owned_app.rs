#![cfg(windows)]
use crate::policy::Mode;
use serde_json::{Value, json};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{JobObjects::*, Threading::*},
};
type Result<T> = std::result::Result<T, String>;
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
fn error(label: &str) -> String {
    format!("{label}: {}", std::io::Error::last_os_error())
}
fn checked_exe(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err("Choose an absolute Windows executable".into());
    }
    let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err("Executable is missing".into());
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "locmcp.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "cmd.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "mshta.exe"
            | "rundll32.exe"
            | "regsvr32.exe"
    ) {
        return Err("Choose a normal desktop application, not a command interpreter".into());
    }
    Ok(path)
}
fn scoped_exe(path: &str, mode: Mode) -> Result<PathBuf> {
    let (root, relative) = crate::policy::Workspace::absolute_target(Mode::Unlock, path)?;
    let exe = checked_exe(&root.resolve_existing(&relative)?)?;
    if mode == Mode::Unlock {
        return Ok(exe);
    }
    if mode != Mode::Full {
        return Err("Full or Unlock required".into());
    }
    let roots = [
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("SystemRoot").map(|p| PathBuf::from(p).join("System32")),
    ];
    if roots
        .into_iter()
        .flatten()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .any(|p| exe.starts_with(p))
    {
        Ok(exe)
    } else {
        Err("Full launches installed applications only (Program Files or System32); use Unlock for other executables".into())
    }
}
fn command_line(exe: &str, argv: &[Value]) -> Result<Vec<u16>> {
    if argv.len() > 64 {
        return Err("Expected at most 64 arguments".into());
    }
    let mut line = format!("\"{exe}\"");
    for arg in argv {
        let arg = arg.as_str().ok_or("Expected a string argument")?;
        if arg.contains('\0') || arg.encode_utf16().count() > 4096 {
            return Err("Invalid application argument".into());
        }
        line.push_str(" \"");
        let mut slashes = 0;
        for ch in arg.chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            let n = if ch == '"' { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n('\\', n));
            line.push(ch);
            slashes = 0;
        }
        line.extend(std::iter::repeat_n('\\', slashes * 2));
        line.push('"');
    }
    let wide: Vec<_> = line.encode_utf16().chain(Some(0)).collect();
    if wide.len() > 32767 {
        return Err("Command line too long".into());
    }
    Ok(wide)
}

#[test]
fn quoted_application_arguments() {
    let args = json!(["", "a b", "Привет", "a\"b", "x\\"]);
    let wide = command_line("a.exe", args.as_array().unwrap()).unwrap();
    assert_eq!(
        String::from_utf16(&wide).unwrap(),
        "\"a.exe\" \"\" \"a b\" \"Привет\" \"a\\\"b\" \"x\\\\\"\0"
    );
    assert!(command_line("a.exe", &[json!("x\0")]).is_err());
    assert!(command_line("a.exe", &[json!(4)]).is_err());
    assert!(command_line("a.exe", &vec![json!("a"); 65]).is_err());
    assert!(command_line("a.exe", &vec![json!("b".repeat(4096)); 8]).is_err());
}

struct App {
    name: String,
    job: Handle,
    process: Handle,
    desktop: Option<crate::private_desktop::Desktop>,
    observation: Option<crate::background_agent::Observation>,
    lease: Option<crate::desktop_manager::LeaseUse>,
}
impl App {
    fn launch(
        exe: &Path,
        argv: &[Value],
        workspace: &Path,
        background: bool,
        mut lease: Option<crate::desktop_manager::LeaseUse>,
    ) -> Result<Self> {
        let exe = checked_exe(exe)?;
        let name = exe
            .file_name()
            .ok_or("Missing name")?
            .to_string_lossy()
            .into_owned();
        let explorer = lease
            .as_ref()
            .and_then(|l| l.explorer_id())
            .map(str::to_owned);
        let mut desktop = if background && explorer.is_none() {
            Some(match lease.as_mut() {
                Some(l) => l.take_desktop()?,
                None => crate::private_desktop::Desktop::create()?,
            })
        } else {
            None
        };
        let path = exe
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let display = exe.to_str().ok_or("Invalid executable path")?;
        if display.contains(['"', '\0']) {
            return Err("Invalid executable path".into());
        }
        let mut args = command_line(display, argv)?;
        let cwd = workspace
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        unsafe {
            let job = Handle(CreateJobObjectW(ptr::null(), ptr::null()));
            if job.0.is_null() {
                return Err(error("CreateJobObject"));
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            ) == 0
            {
                return Err(error("Set job limits"));
            }
            let mut startup: STARTUPINFOW = std::mem::zeroed();
            startup.cb = std::mem::size_of_val(&startup) as u32;
            if let Some(d) = &mut desktop {
                startup.lpDesktop = d.name_ptr();
            }
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            if CreateProcessW(
                path.as_ptr(),
                args.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED,
                ptr::null(),
                cwd.as_ptr(),
                &startup,
                &mut pi,
            ) == 0
            {
                return Err(error("CreateProcess"));
            }
            let process = Handle(pi.hProcess);
            let thread = Handle(pi.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let e = error("Assign job");
                TerminateProcess(process.0, 1);
                return Err(e);
            }
            if lease.as_ref().is_some_and(|l| !l.active()) {
                return Err("Desktop lease revoked before resume".into());
            }
            if ResumeThread(thread.0) == u32::MAX {
                let e = error("ResumeThread");
                TerminateJobObject(job.0, 1);
                return Err(e);
            }
            if let Some(id) = &explorer {
                crate::explorer_target::place(job.0, id, Duration::from_secs(4), &|| {
                    lease.as_ref().is_some_and(|l| l.active())
                })?;
            }
            Ok(Self {
                name,
                job,
                process,
                desktop,
                observation: None,
                lease,
            })
        }
    }
    fn explorer_id(&self) -> Option<&str> {
        self.lease.as_ref().and_then(|l| l.explorer_id())
    }
    fn verify_explorer(&self) -> bool {
        self.explorer_id()
            .is_none_or(|id| crate::explorer_target::inspect(self.job.0, id).is_ok())
    }
    fn request_close(&self, active: impl Fn() -> bool) -> Result<usize> {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let windows = if let Some(desktop) = &self.desktop {
            desktop
                .owned_windows(self.job.0)?
                .into_iter()
                .map(|w| (w.hwnd, w.pid))
                .collect()
        } else if let Some(id) = self.explorer_id() {
            crate::explorer_target::owned_windows(self.job.0, id)?
                .into_iter()
                .map(|w| (w.hwnd, w.pid))
                .collect()
        } else {
            crate::explorer_target::visible_job_windows(self.job.0)?
        };
        let mut sent = 0;
        for (hwnd, pid) in windows {
            unsafe {
                if GetAncestor(hwnd, GA_ROOT) != hwnd
                    || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD != 0
                    || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
                        & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
                        != 0
                    || !GetWindow(hwnd, GW_OWNER).is_null()
                    || IsWindowVisible(hwnd) == 0
                    || windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd) == 0
                {
                    continue;
                }
                if !active()
                    || !crate::explorer_target::owned(self.job.0, hwnd, pid)
                    || PostMessageW(hwnd, WM_CLOSE, 0, 0) == 0
                {
                    return Err(format!(
                        "Close interrupted after {sent} requests. Check status before retrying."
                    ));
                }
                sent += 1;
            }
        }
        if sent == 0 && self.count()? > 0 {
            return Err("No enabled main window. Check for pending dialogs.".into());
        }
        Ok(sent)
    }
    fn stop(&self) -> Result<()> {
        if self.count()? == 0 && unsafe { WaitForSingleObject(self.process.0, 0) } == 0 {
            return Ok(());
        }
        if unsafe { TerminateJobObject(self.job.0, 0) } == 0 {
            return Err(error("Terminate job"));
        }
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if self.count()? == 0 && unsafe { WaitForSingleObject(self.process.0, 0) } == 0 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Err("Application process tree termination not confirmed".into())
    }
    fn count(&self) -> Result<u32> {
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                ptr::null_mut(),
            ) == 0
            {
                return Err(error("Query job"));
            }
            Ok(info.ActiveProcesses)
        }
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.observation.take();
        let _ = self.stop();
    }
}
struct Request {
    operation: String,
    session_id: Option<String>,
    args: Value,
    reply: mpsc::Sender<Result<Value>>,
}
#[derive(Clone)]
pub(crate) struct Client {
    tx: mpsc::SyncSender<Request>,
    revoked: Arc<AtomicBool>,
}
pub struct AppGrant {
    client: Client,
    name: String,
    images: bool,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for AppGrant {
    fn drop(&mut self) {
        self.client.revoked.store(true, Ordering::Release);
    }
}
impl AppGrant {
    pub fn open_local(
        manager: Arc<crate::desktop_manager::Manager>,
        path: &Path,
        workspace: PathBuf,
        mode: Arc<Mutex<Mode>>,
        images: bool,
    ) -> Result<Self> {
        let exe = checked_exe(path)?;
        let name = exe
            .file_name()
            .ok_or("Missing name")?
            .to_string_lossy()
            .into_owned();
        Self::open(manager, Some(exe), name, workspace, mode, images)
    }
    pub(crate) fn open_mode(
        manager: Arc<crate::desktop_manager::Manager>,
        workspace: PathBuf,
        mode: Arc<Mutex<Mode>>,
    ) -> Result<Self> {
        Self::open(
            manager,
            None,
            "Mode-scoped applications".into(),
            workspace,
            mode,
            true,
        )
    }
    fn open(
        manager: Arc<crate::desktop_manager::Manager>,
        exe: Option<PathBuf>,
        name: String,
        workspace: PathBuf,
        mode: Arc<Mutex<Mode>>,
        images: bool,
    ) -> Result<Self> {
        if !mode.lock().is_ok_and(|m| m.can_control()) {
            return Err("Full or Unlock required".into());
        }
        let revoked = Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let worker_name = name.clone();
        let worker=std::thread::Builder::new().name("locmcp-app".into()).spawn(move||{
            let mut apps=std::collections::BTreeMap::<String,App>::new();
            let mut last_placement=Instant::now();
            while !flag.load(Ordering::Acquire)&&mode.lock().is_ok_and(|m|m.can_control()){
                apps.retain(|_,app|app.lease.as_ref().is_none_or(|l|l.active() && app.count().is_ok_and(|n|n>0)));
                if last_placement.elapsed()>=Duration::from_millis(500){apps.retain(|_,a|a.lease.as_ref().is_some_and(|l|l.detached())||a.verify_explorer());last_placement=Instant::now();}
                let req=match rx.recv_timeout(Duration::from_millis(100)){Ok(r)=>r,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>break};
                if flag.load(Ordering::Acquire)||!mode.lock().is_ok_and(|m|m.can_control()){let _=req.reply.send(Err("APP_REVOKED".into()));break;}
                let result=(||->Result<Value>{
                    let _guard=if matches!(req.operation.as_str(),"snapshot"|"action"|"batch"|"screenshot"){None}else{Some(crate::agent_bridge::DESKTOP_ACTION.try_lock().map_err(|_|"GUI coordinator busy; retry with a fresh observation")?)};
                    let _invalidate=crate::agent_bridge::InvalidateOnDrop(matches!(req.operation.as_str(),"start"|"start_background"|"close"|"stop"));
                    if flag.load(Ordering::Acquire)||!mode.lock().is_ok_and(|m|m.can_control()){return Err("APP_REVOKED".into());}
                    let argv = match req.args.get("args") {
                        None => &[][..],
                        Some(v) if exe.is_none() && matches!(req.operation.as_str(),"start"|"start_background") =>
                            v.as_array().ok_or("Expected an array of arguments")?.as_slice(),
                        _ => return Err("Arguments require a mode-scoped start or start_background".into()),
                    };
                    match req.operation.as_str(){
                        "start"|"start_background"=>{
                            apps.retain(|_,app|app.count().unwrap_or(1)>0);
                            if apps.len()>=4{return Err("Maximum four owned application sessions; stop an existing session first".into());}
                            let background=req.operation=="start_background";
                            if !background&&apps.values().any(|a|a.desktop.is_none()&&a.explorer_id().is_none()&&a.count().unwrap_or(1)>0){return Err("Visible application already running".into());}
                            let path=if let Some(exe)=&exe{if !req.args["path"].is_null(){return Err("Executable is already selected locally".into());}exe.clone()}else{scoped_exe(req.args["path"].as_str().ok_or("Missing executable path")?,*mode.lock().map_err(|_|"Mode unavailable")?)?};
                            if flag.load(Ordering::Acquire)||!mode.lock().is_ok_and(|m|m.can_control()){return Err("APP_REVOKED".into());}
                            if !req.args["lease_id"].is_null() && !background{return Err("Desktop lease requires start_background".into());}
                            if req.args["lease_id"].is_null() && (!req.args["room_key"].is_null()||!req.args["task_id"].is_null()){return Err("Create a desktop lease first for task-owned applications".into());}
                            let (lease,_activity)=manager.claim(&workspace,&req.args,"application")?;
                            let app=App::launch(&path,argv,&workspace,background,lease)?;
                            if app.lease.as_ref().is_some_and(|l|!l.active()){return Err("Desktop lease revoked during startup".into());}
                            let lease_id=app.lease.as_ref().map(|l|l.id().to_owned());
                            let desktop_id=app.explorer_id().map(str::to_owned);
                            if flag.load(Ordering::Acquire)||!mode.lock().is_ok_and(|m|m.can_control()){return Err("APP_REVOKED".into());}
                            let application=app.name.clone();
                            let id=uuid::Uuid::new_v4().simple().to_string();
                            apps.insert(id.clone(),app);
                            Ok(json!({"started":true,"application":application,"background":background,"session_id":id,"lease_id":lease_id,"desktop_id":desktop_id}))
                        }
                        "list"=>Ok(json!({"sessions":apps.iter().filter(|(_,a)|a.lease.as_ref().is_none_or(|l|l.authorized(&req.args))).map(|(id,a)|json!({"session_id":id,"application":a.name,"background":a.desktop.is_some()||a.explorer_id().is_some(),"desktop_id":a.explorer_id(),"lease_id":a.lease.as_ref().map(|l|l.id()),"active_processes":a.count().unwrap_or(0)})).collect::<Vec<_>>()})),
                        "status" if apps.is_empty()&&req.session_id.is_none()=>Ok(json!({"application":worker_name,"active_processes":0})),
                        "stop" if apps.is_empty()&&req.session_id.is_none()=>Ok(json!({"stopped":true})),
                        "status"|"stop"|"close"|"windows"|"snapshot"|"action"|"screenshot"|"batch"=>{
                            let id=match &req.session_id{Some(id)=>id.clone(),None if apps.len()==1=>apps.keys().next().unwrap().clone(),_=>return Err("Specify application session_id".into())};
                            let app=apps.get_mut(&id).ok_or("Unknown application session")?;
                            if app.lease.as_ref().is_some_and(|l|!l.authorized(&req.args)){return Err("Task room capability required or desktop lease inactive".into());}
                            let _activity=if req.operation=="status"{None}else{app.lease.as_ref().map(|l|l.activity(false)).transpose()?.flatten()};
                            if !matches!(req.operation.as_str(),"stop"|"status")&&!app.verify_explorer(){return Err("Owned window placement lost".into());}
                            match req.operation.as_str(){
                                "close" => {
                                    app.observation.take();
                                    let requested = app.request_close(|| !flag.load(Ordering::Acquire)
                                        && mode.lock().is_ok_and(|m|m.can_control())
                                        && app.lease.as_ref().is_none_or(|l|l.authorized(&req.args)))?;
                                    let active = app.count()?;
                                    if active == 0 { apps.remove(&id); }
                                    Ok(json!({"session_id":id,"requested_windows":requested,"closed":active==0,
                                        "active_processes":active,"next":"If still running inspect for save prompts and check status. No forced termination."}))
                                }
                                "windows"=>{let windows=if let Some(target)=app.explorer_id(){crate::explorer_target::inspect(app.job.0,target)?}else{app.desktop.as_ref().ok_or("Application is not on an owned desktop")?.windows(app.job.0)?};Ok(json!({"session_id":id,"windows":windows}))}
                                "snapshot"=>{app.observation.take();let desktop=app.desktop.as_ref();let (obs,tree)=crate::background_agent::Observation::open(desktop,app.job.0,&req.args,flag.clone(),mode.clone(),app.lease.as_ref().map(|l|l.lease()))?;app.observation=Some(obs);Ok(json!({"session_id":id,"snapshot":tree}))}
                                "screenshot"=>{
                                    if !images{return Err("Background images require explicit local approval".into());}
                                    app.observation.take();
                                    let desktop=app.desktop.as_ref();
                                    let (obs,_)=crate::background_agent::Observation::open(desktop,app.job.0,&req.args,flag.clone(),mode.clone(),app.lease.as_ref().map(|l|l.lease()))?;
                                    if flag.load(Ordering::Acquire)||!mode.lock().is_ok_and(|m|m.can_control()){return Err("APP_REVOKED".into());}
                                    obs.act(req.args)
                                }
                                "action"|"batch"=>app.observation.take().ok_or("Fresh background snapshot required")?.act(req.args),
                                "status"=>Ok(json!({"application":app.name,"session_id":id,"background":app.desktop.is_some()||app.explorer_id().is_some(),"desktop_id":app.explorer_id(),"active_processes":app.count()?})),
                                _=>{app.stop()?;apps.remove(&id);Ok(json!({"stopped":true,"session_id":id}))}
                            }
                        }
                        _=>Err("Unsupported application operation".into())
                    }
                })();
                let timeout=result.as_ref().is_err_and(|e|e.contains("timed out"));
                let _=req.reply.send(result);
                if timeout{break;}
            }
            flag.store(true,Ordering::Release);
            drop(apps);
        }).map_err(|e|e.to_string())?;
        Ok(Self {
            client: Client { tx, revoked },
            name,
            images,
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
    pub fn active(&self) -> bool {
        self.client.active()
    }
    pub fn images(&self) -> bool {
        self.images
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn client(&self) -> Client {
        self.client.clone()
    }
}
impl Client {
    pub(crate) fn active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
    }
    pub(crate) fn call(
        &self,
        operation: String,
        session_id: Option<String>,
        args: Value,
    ) -> Result<Value> {
        if !self.active() {
            return Err("APP_REVOKED".into());
        }
        let timeout = if operation == "batch" {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(7)
        };
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(Request {
                operation,
                session_id,
                args,
                reply: tx,
            })
            .map_err(|_| "Application worker busy")?;
        match rx.recv_timeout(timeout) {
            Ok(Err(e)) => Err(e),
            Ok(r) if self.active() => r,
            Ok(_) => Err("APP_REVOKED".into()),
            Err(_) => {
                self.revoked.store(true, Ordering::Release);
                Err("Application request timed out; grant revoked".into())
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn rejects_relative_and_shell_paths() {
        assert!(super::checked_exe(std::path::Path::new("cmd.exe")).is_err());
    }
}
