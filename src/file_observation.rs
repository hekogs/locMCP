use crate::policy::{Mode, Workspace};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
struct Observation {
    path: PathBuf,
    version: String,
    created: Instant,
}
#[derive(Default)]
pub(crate) struct Observations {
    entries: BTreeMap<String, Observation>,
}
impl Observations {
    pub fn issue(
        &mut self,
        w: &Workspace,
        path: &str,
        text: bool,
    ) -> Result<(Value, Option<String>)> {
        self.entries
            .retain(|_, v| v.created.elapsed() < Duration::from_secs(300));
        let (path, version, content) = w.observe_file(path, text)?;
        if self.entries.len() >= 1024
            && let Some(id) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.created)
                .map(|(id, _)| id.clone())
        {
            self.entries.remove(&id);
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        self.entries.insert(
            id.clone(),
            Observation {
                path,
                version,
                created: Instant::now(),
            },
        );
        Ok((
            json!({"observation_id":id,"expires_in_seconds":300,"single_use":true}),
            content,
        ))
    }
    pub fn consume(
        &mut self,
        mode: Mode,
        w: &Workspace,
        path: &str,
        args: &Value,
    ) -> Result<Option<String>> {
        if !mode.can_write() {
            return Err("Read mode cannot mutate files".into());
        }
        if mode == Mode::Unlock && args["observation_id"].is_null() {
            return Ok(None);
        }
        let id = args["observation_id"]
            .as_str()
            .ok_or("Read or observe the file and provide observation_id")?;
        let obs = self
            .entries
            .remove(id)
            .ok_or("Invalid or consumed observation_id")?;
        if obs.created.elapsed() >= Duration::from_secs(300) || obs.path != w.observed_path(path)? {
            return Err("Expired or wrong-path observation_id".into());
        }
        Ok(Some(obs.version))
    }
}
