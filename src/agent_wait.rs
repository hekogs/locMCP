use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Event {
    WindowOpened,
    WindowClosed,
    WindowTitleChanged,
    FocusChanged,
    MenuOpened,
    MenuClosed,
}
impl Event {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::WindowOpened => "window_opened",
            Self::WindowClosed => "window_closed",
            Self::WindowTitleChanged => "window_title_changed",
            Self::FocusChanged => "focus_changed",
            Self::MenuOpened => "menu_opened",
            Self::MenuClosed => "menu_closed",
        }
    }

    pub(crate) fn matches_transition(self, previous: Option<bool>, current: bool) -> bool {
        match (self, previous) {
            (Self::FocusChanged, Some(previous)) => previous != current,
            (Self::MenuOpened, Some(false)) => current,
            (Self::MenuClosed, Some(true)) => !current,
            _ => false,
        }
    }

    pub(crate) fn windows(self) -> bool {
        matches!(
            self,
            Self::WindowOpened | Self::WindowClosed | Self::WindowTitleChanged
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Window,
    Text,
    Element,
    Menu,
    Event,
}
impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Text => "text",
            Self::Element => "element",
            Self::Menu => "menu",
            Self::Event => "event",
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wait {
    pub(crate) condition: Mode,
    pub(crate) timeout_ms: Option<u64>,
    pub(crate) session_id: Option<String>,
    pub(crate) window_id: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) reference: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) role: Option<String>,
    pub(crate) automation_id: Option<String>,
    pub(crate) property: Option<String>,
    pub(crate) expected: Option<bool>,
    pub(crate) exact: Option<bool>,
    pub(crate) count: Option<usize>,
    pub(crate) event: Option<Event>,
}

impl Wait {
    pub(crate) fn parse(args: &Value) -> Result<Self, String> {
        let wait: Self =
            serde_json::from_value(args.clone()).map_err(|_| "WAIT_INVALID_ARGUMENTS")?;
        let allowed: &[&str] = match (wait.condition, wait.event) {
            (Mode::Window, _) => &["window_id", "title", "exact", "expected"],
            (Mode::Text, _) => &["session_id", "text", "exact", "count"],
            (Mode::Element, _) => &[
                "session_id",
                "reference",
                "role",
                "name",
                "automation_id",
                "property",
                "expected",
                "exact",
            ],
            (Mode::Menu, _) => &["session_id", "expected"],
            (Mode::Event, Some(event)) if event.windows() => {
                &["event", "window_id", "title", "exact"]
            }
            (Mode::Event, Some(_)) => &["event", "session_id"],
            _ => return Err("WAIT_EVENT_REQUIRED".into()),
        };
        let object = args.as_object().ok_or("WAIT_INVALID_ARGUMENTS")?;
        if object.iter().any(|(key, value)| {
            value.is_null()
                || (!matches!(key.as_str(), "condition" | "timeout_ms")
                    && !allowed.contains(&key.as_str()))
        }) {
            return Err("WAIT_INVALID_ARGUMENTS".into());
        }
        let valid = |s: &Option<String>, n| {
            s.as_ref()
                .is_none_or(|s| !s.trim().is_empty() && s.chars().count() <= n)
        };
        if !valid(&wait.title, 511)
            || !valid(&wait.text, 256)
            || !valid(&wait.name, 256)
            || !valid(&wait.role, 64)
            || !valid(&wait.automation_id, 256)
            || !valid(&wait.session_id, 64)
            || !valid(&wait.reference, 80)
            || !wait.timeout_ms.is_none_or(|n| (100..=30_000).contains(&n))
            || !wait.count.is_none_or(|n| (1..=200).contains(&n))
            || !wait
                .role
                .as_ref()
                .is_none_or(|r| crate::agent::resolve_role(r).is_some())
            || !wait.property.as_deref().is_none_or(|p| {
                matches!(
                    p,
                    "exists"
                        | "visible"
                        | "enabled"
                        | "checked"
                        | "focused"
                        | "expanded"
                        | "selected"
                )
            })
        {
            return Err("WAIT_INVALID_ARGUMENTS".into());
        }
        if wait.windows() {
            if wait.window_id.is_some() == wait.title.is_some()
                || wait.window_id.as_ref().is_some_and(|id| {
                    id.len() != 34
                        || !id.starts_with("w-")
                        || !id.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)
                })
                || (wait.event == Some(Event::WindowOpened) && wait.window_id.is_some())
                || (wait.exact.is_some() && wait.title.is_none())
            {
                return Err(
                    "WAIT_SELECT_WINDOW; use a title or a recent window_id (opened requires title)"
                        .into(),
                );
            }
        } else if wait.session_id.is_none() {
            return Err("WAIT_SESSION_REQUIRED".into());
        }
        if wait.condition == Mode::Text && wait.text.is_none() {
            return Err("WAIT_TEXT_REQUIRED".into());
        }
        if wait.condition == Mode::Element {
            let selector =
                wait.role.is_some() || wait.name.is_some() || wait.automation_id.is_some();
            if wait.reference.is_some() == selector || (wait.exact.is_some() && wait.name.is_none())
            {
                return Err(
                    "WAIT_SELECT_ELEMENT; supply a reference or role/name/automation_id".into(),
                );
            }
        }
        Ok(wait)
    }

    pub(crate) fn windows(&self) -> bool {
        self.condition == Mode::Window || self.event.is_some_and(Event::windows)
    }

    pub(crate) fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.unwrap_or(5_000))
    }

    pub(crate) fn title_matches(&self, v: &str) -> bool {
        self.title
            .as_ref()
            .is_none_or(|title| matches_text(v, title, self.exact == Some(true)))
    }

    pub(crate) fn probe_args(&self) -> Value {
        let mut args = serde_json::Map::new();
        args.insert("condition".into(), json!(self.condition.name()));
        if let Some(event) = self.event {
            args.insert("event".into(), json!(event.name()));
        }
        for (key, value) in [
            ("session_id", &self.session_id),
            ("text", &self.text),
            ("reference", &self.reference),
            ("name", &self.name),
            ("role", &self.role),
            ("automation_id", &self.automation_id),
            ("property", &self.property),
        ] {
            if let Some(value) = value {
                args.insert(key.into(), json!(value));
            }
        }
        for (key, value) in [("expected", self.expected), ("exact", self.exact)] {
            if let Some(value) = value {
                args.insert(key.into(), json!(value));
            }
        }
        if let Some(count) = self.count {
            args.insert("count".into(), json!(count));
        }
        Value::Object(args)
    }
}

pub(crate) fn matches_text(value: &str, query: &str, exact: bool) -> bool {
    let value = value.to_lowercase();
    let query = query.to_lowercase();
    if exact {
        value == query
    } else {
        value.contains(&query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_and_focus_transitions_need_a_baseline() {
        assert!(!Event::MenuOpened.matches_transition(None, true));
        assert!(!Event::MenuClosed.matches_transition(None, false));
        assert!(Event::MenuOpened.matches_transition(Some(false), true));
        assert!(!Event::MenuOpened.matches_transition(Some(true), true));
        assert!(Event::MenuClosed.matches_transition(Some(true), false));
        assert!(!Event::MenuClosed.matches_transition(Some(false), false));
        assert!(Event::FocusChanged.matches_transition(Some(false), true));
        assert!(Event::FocusChanged.matches_transition(Some(true), false));
        assert!(!Event::FocusChanged.matches_transition(Some(true), true));
    }

    #[test]
    fn one_wait_scope_and_bounded_time() {
        assert!(Wait::parse(&json!({"condition":"window","title":"App"})).is_ok());
        assert!(Wait::parse(&json!({"condition":"text","session_id":"s","text":"Done"})).is_ok());
        assert!(Wait::parse(&json!({"condition":"text","text":"Done"})).is_err());
        assert!(
            Wait::parse(&json!({"condition":"menu","session_id":"s","timeout_ms":30001})).is_err()
        );
        assert!(
            Wait::parse(
                &json!({"condition":"event","event":"window_opened","title":"App","session_id":"s"})
            )
            .is_err()
        );
        assert!(
            Wait::parse(
                &json!({"condition":"element","session_id":"s","role":"button","reference":"r"})
            )
            .is_err()
        );
        assert!(Wait::parse(&json!({"condition":"element","session_id":"s","role":"checkbox","property":"checked","expected":false})).is_ok());
        assert!(
            Wait::parse(&json!({"condition":"event","event":"menu_opened","session_id":"s"}))
                .is_ok()
        );
        assert!(matches_text("Saved Successfully", "success", false));
        assert!(!matches_text("Saved Successfully", "success", true));
    }
}
