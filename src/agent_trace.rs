use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{SystemTime, UNIX_EPOCH},
};

const CAPACITY: usize = 1024;
#[derive(Default)]
pub(super) struct Trace {
    entries: VecDeque<Value>,
    sequence: u64,
}
impl Trace {
    pub(super) fn record(&mut self, tool: &str, success: bool, elapsed_ms: u64) {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.sequence += 1;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.entries.push_back(json!({"seq":self.sequence,"timestamp_ms":timestamp,"tool":tool,"success":success,"elapsed_ms":elapsed_ms}));
    }
    pub(super) fn page(&self, args: &Value) -> Result<Value, String> {
        let export = match args.get("operation").map(Value::as_str) {
            None | Some(Some("list")) => false,
            Some(Some("export")) => true,
            _ => return Err("Expected list or export".into()),
        };
        if !export && args.get("format").is_some() {
            return Err("format requires export".into());
        }
        let limit = args
            .get("limit")
            .map(|v| {
                v.as_u64()
                    .filter(|v| (1..=256).contains(v))
                    .ok_or("Invalid limit")
            })
            .transpose()?
            .unwrap_or(if export { CAPACITY as u64 } else { 128 }) as usize;
        let after = args
            .get("after_seq")
            .map(|v| v.as_u64().ok_or("Invalid after_seq"))
            .transpose()?;
        let success = args
            .get("success")
            .map(|v| v.as_bool().ok_or("Invalid success"))
            .transpose()?;
        let tool = args
            .get("tool")
            .map(|v| v.as_str().ok_or("Invalid tool"))
            .transpose()?;
        let dropped = self.sequence - self.entries.len() as u64;
        let mut rows: Vec<_> = self
            .entries
            .iter()
            .filter(|e| {
                after.is_none_or(|n| e["seq"].as_u64().unwrap() > n)
                    && success.is_none_or(|s| e["success"] == s)
                    && tool.is_none_or(|t| e["tool"] == t)
            })
            .collect();
        let more = rows.len() > limit;
        let rows = if after.is_some() {
            rows.truncate(limit);
            &rows[..]
        } else {
            &rows[rows.len().saturating_sub(limit)..]
        };
        let next = if after.is_some() && more {
            rows.last().unwrap()["seq"].as_u64().unwrap()
        } else {
            self.sequence
        };
        Ok(
            json!({"entries":rows,"capacity":CAPACITY,"dropped":dropped,"gap":after.is_some_and(|v|v<dropped),
            "has_more":after.is_some() && more,"has_earlier":after.is_none() && more,"next_after_seq":next}),
        )
    }
}
#[test]
fn bounded_filtered_history() {
    let mut t = Trace::default();
    for i in 0..CAPACITY + 3 {
        t.record("agent_action", i % 2 == 0, 1);
    }
    let last = t.page(&json!({})).unwrap();
    assert_eq!(last["entries"].as_array().unwrap().len(), 128);
    assert_eq!(last["dropped"], 3);
    let export = t.page(&json!({"operation":"export"})).unwrap();
    assert_eq!(export["entries"].as_array().unwrap().len(), CAPACITY);
    assert_eq!(export["entries"][0]["seq"], 4);
    let page = t
        .page(&json!({"success":false,"after_seq":0,"limit":2}))
        .unwrap();
    assert_eq!(page["gap"], true);
    assert_eq!(page["next_after_seq"], 6);
    assert_eq!(page["has_more"], true);
    assert_eq!(
        t.page(&json!({"after_seq":6,"limit":1})).unwrap()["entries"][0]["seq"],
        7
    );
    assert!(t.page(&json!({"limit":0})).is_err());
}

pub(crate) fn html(page: &Value) -> Result<Vec<u8>, String> {
    let payload = serde_json::to_string(page)
        .map_err(|e| e.to_string())?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    Ok(include_str!("agent_trace.html")
        .replacen("__TRACE__", &payload, 1)
        .into_bytes())
}
#[test]
fn report_escapes_metadata() {
    let page = json!({"entries":[{"tool":"</script><div>unexpected</div>"}]});
    let report = String::from_utf8(html(&page).unwrap()).unwrap();
    assert!(!report.contains("<div>unexpected"));
    assert!(!report.contains("__TRACE__"));
    assert!(report.contains("application/json"));
}
