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
    cursor: Option<String>,
    created: Instant,
}

// file_version ends in :size:sha256. On Windows the first three fields identify the file.
fn appended_from(old: &str, new: &str, text: &str) -> Option<usize> {
    use sha2::{Digest, Sha256};
    #[cfg(windows)]
    if !old.split(':').take(3).eq(new.split(':').take(3)) {
        return None;
    }
    let (info, digest) = old.rsplit_once(':')?;
    let size = info.rsplit_once(':')?.1.parse::<usize>().ok()?;
    if size == text.len() {
        return (old == new).then_some(size);
    }
    let prefix = text.get(..size)?;
    (format!("{:x}", Sha256::digest(prefix.as_bytes())) == digest).then_some(size)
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
        self.issue_read(w, path, text, false, None)
    }
    pub fn issue_read(
        &mut self,
        w: &Workspace,
        path: &str,
        text: bool,
        incremental: bool,
        cursor: Option<&str>,
    ) -> Result<(Value, Option<String>)> {
        self.entries
            .retain(|_, v| v.created.elapsed() < Duration::from_secs(300));
        let (path, version, mut content) = w.observe_file(path, text)?;
        let mut meta = json!({"expires_in_seconds":300,"single_use":true});
        let next = incremental.then(|| uuid::Uuid::new_v4().simple().to_string());
        if let Some(next) = &next {
            let data = content.as_mut().ok_or("Incremental read requires text")?;
            meta["next_cursor"] = json!(next);
            meta["next_offset"] = json!(data.len());
            meta["status"] = json!("initial");
            if let Some(cursor) = cursor {
                let old = self
                    .entries
                    .values()
                    .find(|v| v.cursor.as_deref() == Some(cursor) && v.path == path)
                    .ok_or(
                        "Invalid, expired or wrong-file cursor; restart with incremental=true",
                    )?;
                if let Some(offset) = appended_from(&old.version, &version, data) {
                    data.drain(..offset);
                    meta["status"] = json!(if data.is_empty() {
                        "unchanged"
                    } else {
                        "appended"
                    });
                } else {
                    meta["status"] = json!("reset");
                }
            }
        }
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
                cursor: next,
                created: Instant::now(),
            },
        );
        meta["observation_id"] = json!(id);
        Ok((meta, content))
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
