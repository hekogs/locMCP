use crate::{
    agent_bridge::Client,
    agent_feedback::{call, verify},
    agent_wait::Wait,
};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
const MAX_STEPS: usize = 20;
const TOOLS: [&str; 9] = [
    "agent_find",
    "agent_snapshot",
    "agent_action",
    "agent_get",
    "agent_is",
    "agent_wait",
    "agent_window_info",
    "agent_window_action",
    "agent_surfaces",
];

pub(crate) fn schema() -> Value {
    json!({"type":"array","minItems":1,"maxItems":MAX_STEPS,"description":"Ordered calls on this window. Use reference=$match after a unique complete find or $snapshot for point actions. Refresh after mutations. Only one of steps and sequence.",
        "items":{"type":"object","required":["tool","arguments"],"additionalProperties":false,
         "properties":{"tool":{"type":"string","enum":TOOLS},"arguments":{"type":"object","description":"Same as named tool, without session, scope or feedback. Wait for text, element or menu. No window close."}}}})
}
struct Step {
    tool: String,
    args: Value,
    wait: Option<Wait>,
}
pub(crate) fn validate(sequence: &Value) -> Result<()> {
    plan(sequence).map(|_| ())
}
fn plan(sequence: &Value) -> Result<Vec<Step>> {
    let rows = sequence
        .as_array()
        .filter(|r| !r.is_empty() && r.len() <= MAX_STEPS)
        .ok_or("Expected 1–20 calls")?;
    let mut total = 0;
    let mut plan = Vec::new();
    let mut matched = false;
    let mut snapshot = false;
    for row in rows {
        let tool = row["tool"]
            .as_str()
            .filter(|n| TOOLS.contains(n))
            .ok_or("Unsupported sequence tool")?;
        let args = &row["arguments"];
        if row.as_object().unwrap().len() != 2 || !args.is_object() {
            return Err("Expected tool and arguments".into());
        }
        let props = crate::server::sequence_properties(tool);
        for (k, v) in args.as_object().unwrap() {
            let spec = &props[k];
            if matches!(
                k.as_str(),
                "session_id"
                    | "scope"
                    | "window_id"
                    | "from_x"
                    | "from_y"
                    | "expect"
                    | "observe_after"
                    | "agent_session_id"
            ) || !match spec["type"].as_str() {
                Some("boolean") => v.is_boolean(),
                Some("integer") => v.as_i64().is_some_and(|x| {
                    x >= spec["minimum"].as_i64().unwrap_or(i32::MIN as i64)
                        && x <= spec["maximum"].as_i64().unwrap_or(i32::MAX as i64)
                }),
                Some("string") => {
                    v.as_str().is_some_and(|s| !s.is_empty() || k == "value")
                        && v.as_str().is_some_and(|s| {
                            s.chars().count() <= spec["maxLength"].as_u64().unwrap_or(4096) as usize
                                && !s.contains('\0')
                        })
                }
                _ => false,
            } || spec["enum"]
                .as_array()
                .is_some_and(|values| !values.contains(v))
            {
                return Err(format!("Invalid sequence argument {tool}.{k}"));
            }
        }
        if matches!(tool, "agent_get" | "agent_is" | "agent_action") {
            let reference = args["reference"].as_str().ok_or("Missing reference")?;
            if (reference == "$match" && !matched) || (reference == "$snapshot" && !snapshot) {
                return Err("Reference requires a fresh find or snapshot".into());
            }
        }
        let mut wait = None;
        match tool {
            "agent_find" => {
                if !["name", "query", "automation_id", "role"]
                    .iter()
                    .any(|k| args[*k].as_str().is_some_and(|v| !v.trim().is_empty()))
                {
                    return Err("Missing find selector".into());
                }
                if args["role"]
                    .as_str()
                    .is_some_and(|r| crate::agent::resolve_role(r).is_none())
                {
                    return Err("Unknown role".into());
                }
                matched = true;
                snapshot = true;
            }
            "agent_snapshot" => {
                matched = false;
                snapshot = true;
            }
            "agent_wait" => {
                if !matches!(
                    args["condition"].as_str(),
                    Some("element" | "text" | "menu")
                ) || args.get("reference").is_some()
                {
                    return Err("Wait requires a fresh selector, menu or text".into());
                }
                let mut probe = args.clone();
                probe["session_id"] = json!("current");
                let w = Wait::parse(&probe)?;
                total += w.timeout().as_millis();
                if total > 30000 {
                    return Err("Sequence wait budget exceeds 30 seconds".into());
                }
                wait = Some(w);
            }
            "agent_window_action" => {
                let op = args["operation"]
                    .as_str()
                    .ok_or("Missing window operation")?;
                if op == "close" {
                    return Err("Close the window separately".into());
                }
                crate::window_control::Request::parse(op, args)?;
                matched = false;
                snapshot = false;
            }
            "agent_action" => {
                match args["action"].as_str().ok_or("Missing action")? {
                    "hotkey" | "press_key" | "type_text" | "set_value"
                        if args.get("value").is_none() =>
                    {
                        return Err("Missing value".into());
                    }
                    "check" | "expand" if args.get("state").is_none() => {
                        return Err("Missing state".into());
                    }
                    "scroll" | "scroll_horizontal" | "wheel" | "point_wheel" => {
                        crate::agent::scroll_delta(args)?;
                    }
                    _ => {}
                }
                let a = args["action"].as_str().unwrap();
                if (a.starts_with("point_")
                    || matches!(a, "click_at" | "drag_to_point")
                    || a == "drag_to" && args.get("destination").is_none())
                    && (args.get("x").is_none() || args.get("y").is_none())
                {
                    return Err("Missing coordinates".into());
                }
                matched = false;
                snapshot = false;
            }
            _ => {}
        }
        plan.push(Step {
            tool: tool.into(),
            args: args.clone(),
            wait,
        });
    }
    Ok(plan)
}
const RESULT_LIMIT: usize = 1_000_000;
#[derive(Default)]
struct JsonSize(usize);
impl std::io::Write for JsonSize {
    fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
        self.0 += chunk.len();
        Ok(chunk.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl JsonSize {
    fn record(&mut self, value: &Value) -> Result<bool> {
        serde_json::to_writer(&mut *self, value).map_err(|err| err.to_string())?;
        Ok(self.0 <= RESULT_LIMIT)
    }
}
fn stopped(index: usize, tool: &str, err: String, results: Vec<Value>) -> Value {
    json!({"complete":false,"completed":index,"stopped_at":index,"tool":tool,"error":err,"results":results})
}
#[test]
fn exact_result_limit_and_stop_index() {
    let first = Value::String("a".repeat(RESULT_LIMIT - 2));
    let mut bytes = JsonSize::default();
    assert!(bytes.record(&first).unwrap());
    assert!(!bytes.record(&json!(0)).unwrap());
    let result = stopped(1, "agent_get", "limit".into(), vec![first]);
    assert_eq!(result["stopped_at"], 1);
    assert_eq!(result["completed"], 1);
    assert_eq!(result["results"].as_array().unwrap().len(), 1);
}

#[test]
fn result_size_matches_wire_encoding() {
    let mut size = JsonSize::default();
    let data = json!(["кириллица 🦀", {"quote":"\"","newline":"\n"},42,true,null]);
    for i in 1..=2 {
        serde_json::to_writer(&mut size, &data).unwrap();
        assert_eq!(size.0, i * serde_json::to_vec(&data).unwrap().len());
    }
}

pub(crate) async fn run(client: &Client, sequence: &Value) -> Result<Value> {
    let mut results = Vec::new();
    let mut reference = Value::Null;
    let mut snapshot = Value::Null;
    let mut bytes = JsonSize::default();
    for (
        index,
        Step {
            tool,
            mut args,
            wait,
        },
    ) in plan(sequence)?.into_iter().enumerate()
    {
        let stop = |err, results| stopped(index, &tool, err, results);
        if !client.active() {
            return Err("Session revoked".into());
        }
        if args["reference"] == "$match" {
            if reference.is_null() {
                return Ok(stop(
                    "Expected exactly one match in a complete result".into(),
                    results,
                ));
            }
            args["reference"] = reference.clone();
        } else if args["reference"] == "$snapshot" {
            args["reference"] = snapshot.clone();
        }
        let result = if let Some(w) = wait {
            verify(client, w).await
        } else {
            call(client, tool.clone(), args).await
        };
        let value = match result {
            Ok(v) => v,
            Err(e) => return Ok(stop(e, results)),
        };
        if value["matched"] == false || value["verified"] == false {
            let mut r = stop("Condition failed or delivery unverified".into(), results);
            r["failed_result"] = value;
            return Ok(r);
        }
        if tool == "agent_find" || tool == "agent_snapshot" {
            snapshot = value["id"].clone();
            reference = if value["complete"] == true
                && value["nodes"].as_array().is_some_and(|v| v.len() == 1)
            {
                value["nodes"][0]["reference"].clone()
            } else {
                Value::Null
            };
        }
        if !bytes.record(&value)? {
            return Ok(stop(
                "Result budget exceeded after this step. Inspect before retrying.".into(),
                results,
            ));
        }
        results.push(json!({"tool":tool,"result":value}));
    }
    Ok(json!({"complete":true,"completed":results.len(),"results":results}))
}

#[test]
fn plan_before_mutation() {
    let find = json!({"tool":"agent_find","arguments":{"name":"Widget"}});
    let press = json!({"tool":"agent_action","arguments":{"action":"invoke","reference":"$match"}});
    assert!(plan(&json!([find, press])).is_ok());
    assert!(plan(&json!([find, press, press])).is_err());
    for step in [
        json!({"tool":"agent_action_batch","arguments":{}}),
        json!({"tool":"agent_action","arguments":{"scope":"desktop"}}),
        json!({"tool":"agent_window_action","arguments":{"operation":"close"}}),
        json!({"tool":"agent_window_info","arguments":{"session_id":"x"}}),
        json!({"tool":"agent_wait","arguments":{"condition":"window"}}),
    ] {
        assert!(plan(&json!([find, press, step])).is_err());
    }
}
