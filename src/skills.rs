use crate::policy::{Mode, Workspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, String>;
type Packages = BTreeMap<String, Package>;
const STORE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_CONTENT: usize = 64 * 1024;
const MAX_PACKAGES: usize = 32;
const MAX_VERSIONS: usize = 8;
const BUILTINS: &[(&str, &str)] = &[
    ("windows-agent", include_str!("skills/windows-agent.md")),
    ("browser-agent", include_str!("skills/browser-agent.md")),
    ("workspace", include_str!("skills/workspace.md")),
    ("sessions", include_str!("skills/sessions.md")),
];
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    versions: BTreeMap<String, String>,
    active: Option<String>,
    history: Vec<String>,
}
fn key(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !s.contains("..")
        && !s.ends_with('.')
}
fn field<'a>(args: &'a Value, k: &str) -> Result<&'a str> {
    args[k]
        .as_str()
        .filter(|v| key(v))
        .ok_or_else(|| format!("Invalid or missing {k}"))
}
fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_CONTENT && !text.contains('\0')
}
fn builtin(name: &str) -> Option<&'static str> {
    BUILTINS.iter().find_map(|&(n, s)| (name == n).then_some(s))
}
impl Package {
    fn describe(&self, name: &str) -> Value {
        json!({"name":name,"source":"local","active_version":self.active,"versions":self.versions.keys().collect::<Vec<_>>(),"rollback_available":!self.history.is_empty()})
    }
    fn activate(&mut self, version: &str) -> Result<()> {
        if !self.versions.contains_key(version) {
            return Err("Unknown version".into());
        }
        if self.active.as_deref() == Some(version) {
            return Ok(());
        }
        if let Some(old) = self.active.replace(version.to_string()) {
            if self.history.len() == MAX_VERSIONS {
                self.history.remove(0);
            }
            self.history.push(old);
        }
        Ok(())
    }
    fn valid(&self) -> bool {
        !self.versions.is_empty()
            && self.versions.len() <= MAX_VERSIONS
            && self.versions.iter().all(|(v, s)| key(v) && valid_text(s))
            && self
                .active
                .as_ref()
                .is_none_or(|v| self.versions.contains_key(v))
            && self.history.len() <= MAX_VERSIONS
            && self.history.iter().all(|v| self.versions.contains_key(v))
    }
}

pub(crate) fn manage(workspace: &Workspace, mode: Mode, args: &Value) -> Result<Value> {
    let op = args["operation"]
        .as_str()
        .ok_or("Missing skill operation")?;
    let change = match op {
        "get" | "list" | "path" => false,
        "install" | "activate" | "deactivate" | "rollback" | "remove" => true,
        _ => return Err("Unsupported skill operation".into()),
    };
    if change && !mode.can_write() {
        return Err("Write or higher required".into());
    }
    let name = if op == "list" || (op == "path" && args.get("name").is_none()) {
        ""
    } else {
        field(args, "name")?
    };
    if let Some(content) = builtin(name) {
        if change {
            return Err("Built-in skills are immutable".into());
        }
        if args.get("version").is_some() && field(args, "version")? != env!("CARGO_PKG_VERSION") {
            return Err("Unknown built-in version".into());
        }
        let mut result = json!({"name":name,"source":"builtin","version":env!("CARGO_PKG_VERSION"),"path":format!("builtin://{name}/SKILL.md")});
        if op == "get" {
            result["content"] = json!(content);
        }
        return Ok(result);
    }
    let (store, file) = crate::work_registry::scoped_store(workspace, "skills-v1")?;
    let path = store.root().join(&file);
    if op == "path" && name.is_empty() {
        return Ok(
            json!({"directory":store.root(),"registry":path,"builtin":"builtin://","scope":"workspace"}),
        );
    }
    let content = if op == "install" {
        let text = match (args.get("content"), args.get("path")) {
            (Some(text), None) => text.as_str().ok_or("Expected Markdown text")?.to_owned(),
            (None, Some(path)) => {
                let rel = path
                    .as_str()
                    .filter(|s| s.to_ascii_lowercase().ends_with(".md"))
                    .ok_or("Expected a workspace .md path")?;
                workspace.read(rel)?
            }
            _ => return Err("Supply exactly one of content or a workspace Markdown path".into()),
        };
        if !valid_text(&text) {
            return Err("Expected 1–65536 UTF-8 bytes of non-empty Markdown without NUL".into());
        }
        Some(text)
    } else {
        None
    };
    store.state_transaction(&file, STORE_LIMIT, |old| {
        update_registry(old, op, name, &path, args, content)
    })
}

fn update_registry(
    old: Option<Vec<u8>>,
    op: &str,
    name: &str,
    path: &std::path::Path,
    args: &Value,
    content: Option<String>,
) -> Result<(Value, Option<Vec<u8>>)> {
    let mut packages: Packages = match old {
        None => BTreeMap::new(),
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| "Invalid skill registry. No changes made.")?,
    };
    if packages.len() > MAX_PACKAGES
        || packages
            .iter()
            .any(|(k, v)| !key(k) || builtin(k).is_some() || !v.valid())
    {
        return Err("Invalid skill registry. No changes made.".into());
    }
    if op == "list" {
        let mut list:Vec<_>=BUILTINS.iter().map(|(n,_)|json!({"name":n,"source":"builtin","active_version":env!("CARGO_PKG_VERSION"),"versions":[env!("CARGO_PKG_VERSION")]})).collect();
        list.extend(packages.iter().map(|(k, v)| v.describe(k)));
        return Ok((json!({"skills":list}), None));
    }
    let package = if op == "install" {
        if !packages.contains_key(name) && packages.len() >= MAX_PACKAGES {
            return Err("Skill package limit reached".into());
        }
        packages.entry(name.to_owned()).or_default()
    } else {
        packages.get_mut(name).ok_or("Unknown skill")?
    };
    match op {
        "path" => {
            return Ok((
                json!({"source":"local","registry":path,"name":name,"directory":path.parent()}),
                None,
            ));
        }
        "get" => {
            let version = if args.get("version").is_some() {
                field(args, "version")?
            } else {
                package
                    .active
                    .as_deref()
                    .ok_or("No active version. Specify version.")?
            };
            let text = package.versions.get(version).ok_or("Unknown version")?;
            return Ok((
                json!({"name":name,"version":version,"source":"local","content":text,"trusted":false}),
                None,
            ));
        }
        "install" => {
            let version = field(args, "version")?;
            if package.versions.contains_key(version) {
                return Err("Version already installed".into());
            }
            if package.versions.len() >= MAX_VERSIONS {
                return Err("Version limit reached".into());
            }
            let activate = args
                .get("activate")
                .map(|v| v.as_bool().ok_or("Expected boolean activate"))
                .transpose()?
                .unwrap_or(false);
            package
                .versions
                .insert(version.to_owned(), content.ok_or("Missing content")?);
            if activate {
                package.activate(version)?;
            }
        }
        "activate" => package.activate(field(args, "version")?)?,
        "deactivate" => {
            package.active = None;
            package.history.clear();
        }
        "rollback" => {
            package.active = Some(package.history.pop().ok_or("No earlier active version")?);
        }
        "remove" => {
            let version = field(args, "version")?;
            if package.active.as_deref() == Some(version) {
                return Err("Deactivate or switch away from this version first".into());
            }
            package.versions.remove(version).ok_or("Unknown version")?;
            package.history.retain(|v| v != version);
        }
        _ => return Err("Invalid skill request".into()),
    }
    let mut result = package.describe(name);
    if package.versions.is_empty() {
        packages.remove(name);
        result["removed"] = json!(true);
    }
    let data = serde_json::to_vec(&packages).map_err(|e| e.to_string())?;
    if data.len() > STORE_LIMIT {
        return Err("Skill registry exceeds 2 MiB".into());
    }
    Ok((result, Some(data)))
}
