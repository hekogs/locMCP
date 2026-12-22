use crate::agent_trace::Trace;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const MAX_SESSIONS: usize = 32;
type Result<T> = std::result::Result<T, String>;

struct Session {
    label: String,
    started: u64,
    stopped: Option<u64>,
    in_flight: usize,
    completed: u64,
    failed: u64,
    trace: Trace,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Session {
    fn describe(&self, id: &str) -> Value {
        json!({"agent_session_id":id,"label":self.label,"state":if self.stopped.is_some() {"stopped"} else {"active"},
            "started_unix":self.started,"stopped_unix":self.stopped,"in_flight":self.in_flight,
            "completed":self.completed,"failed":self.failed})
    }
}

#[derive(Default, Clone)]
pub(crate) struct Sessions(Arc<Mutex<BTreeMap<String, Session>>>);

fn id(args: &Value) -> Result<&str> {
    args["agent_session_id"]
        .as_str()
        .filter(|s| s.len() == 32)
        .ok_or_else(|| "Expected agent_session_id".into())
}
impl Sessions {
    pub fn revoke(&self) {
        if let Ok(mut sessions) = self.0.lock() {
            sessions.clear();
        }
    }
    pub fn manage(&self, args: &Value) -> Result<Value> {
        let mut sessions = self.0.lock().map_err(|_| "Session registry unavailable")?;
        let op = args["operation"]
            .as_str()
            .ok_or("Missing session operation")?;
        if !matches!(op, "stop" | "cleanup") && args.get("agent_session_id").is_some() {
            return Err("Only stop and cleanup accept agent_session_id".into());
        }
        match op {
            "start" => {
                if sessions.len() >= MAX_SESSIONS {
                    return Err("Session limit reached. Clean up stopped sessions.".into());
                }
                let label = match args.get("label") {
                    None => String::new(),
                    Some(v) => v
                        .as_str()
                        .filter(|s| s.chars().count() <= 100 && !s.chars().any(char::is_control))
                        .ok_or("Invalid session label")?
                        .to_owned(),
                };
                let key = uuid::Uuid::new_v4().simple().to_string();
                let session = Session {
                    label,
                    started: now(),
                    stopped: None,
                    in_flight: 0,
                    completed: 0,
                    failed: 0,
                    trace: Trace::default(),
                };
                let out = session.describe(&key);
                sessions.insert(key, session);
                Ok(out)
            }
            "list" => Ok(
                json!({"sessions":sessions.iter().map(|(k,v)|v.describe(k)).collect::<Vec<_>>(),"capacity":MAX_SESSIONS}),
            ),
            "stop" => {
                let key = id(args)?;
                let s = sessions.get_mut(key).ok_or("Unknown agent session")?;
                if s.in_flight != 0 {
                    return Err("Session busy. Wait for current calls to finish.".into());
                }
                s.stopped.get_or_insert_with(now);
                Ok(s.describe(key))
            }
            "cleanup" => {
                let before = sessions.len();
                if args.get("agent_session_id").is_some() {
                    let key = id(args)?;
                    if sessions
                        .get(key)
                        .ok_or("Unknown agent session")?
                        .stopped
                        .is_none()
                    {
                        return Err("Stop this session before cleanup".into());
                    }
                    sessions.remove(key);
                } else {
                    sessions.retain(|_, s| s.stopped.is_none());
                }
                Ok(json!({"removed":before-sessions.len(),"remaining":sessions.len()}))
            }
            _ => Err("Unsupported agent session operation".into()),
        }
    }
    pub fn trace(&self, args: &Value) -> Result<Value> {
        if args.get("session_id").is_some() {
            return Err("Choose either agent_session_id or window session_id".into());
        }
        let sessions = self.0.lock().map_err(|_| "Session registry unavailable")?;
        sessions
            .get(id(args)?)
            .ok_or("Unknown agent session")?
            .trace
            .page(args)
    }
    pub fn begin(&self, key: &str, tool: &'static str) -> Result<Call> {
        let mut sessions = self.0.lock().map_err(|_| "Session registry unavailable")?;
        let s = sessions.get_mut(key).ok_or("Unknown agent session")?;
        if s.stopped.is_some() {
            return Err("Agent session stopped".into());
        }
        s.in_flight += 1;
        Ok(Call {
            sessions: self.clone(),
            key: key.to_owned(),
            tool,
            start: Instant::now(),
            success: false,
        })
    }
}

pub(crate) struct Call {
    sessions: Sessions,
    key: String,
    tool: &'static str,
    start: Instant,
    pub success: bool,
}
impl Drop for Call {
    fn drop(&mut self) {
        if let Ok(mut all) = self.sessions.0.lock()
            && let Some(s) = all.get_mut(&self.key)
        {
            s.in_flight -= 1;
            s.completed += 1;
            s.failed += u64::from(!self.success);
            s.trace.record(
                self.tool,
                self.success,
                self.start.elapsed().as_millis() as u64,
            );
        }
    }
}
#[test]
fn busy_stop_and_cancellation() {
    let registry = Sessions::default();
    let start = registry.manage(&json!({"operation":"start"})).unwrap();
    let key = start["agent_session_id"].as_str().unwrap();
    let call = registry.begin(key, "workspace_list").unwrap();
    let stop = json!({"operation":"stop","agent_session_id":key});
    assert!(registry.manage(&stop).is_err());
    drop(call);
    assert_eq!(registry.manage(&stop).unwrap()["failed"], 1);
    assert!(registry.begin(key, "workspace_list").is_err());
    registry.revoke();
    assert!(registry.trace(&stop).is_err());
}
