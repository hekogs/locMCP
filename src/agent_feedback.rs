use crate::{agent_bridge::Client, agent_wait::Wait};
use serde_json::{Value, json};
use tokio::time::{Duration, Instant, sleep_until, timeout_at};

type Result<T> = std::result::Result<T, String>;

struct Feedback {
    tree: bool,
    on_failure: bool,
    image: bool,
    expect: Option<Wait>,
}

impl Feedback {
    fn parse(args: &Value, screenshots: bool) -> Result<Self> {
        let (tree, image) = match args.get("observe_after").map(Value::as_str) {
            None | Some(Some("none" | "on_failure")) => (false, false),
            Some(Some("tree")) => (true, false),
            Some(Some("screenshot")) => (false, true),
            Some(Some("both")) => (true, true),
            _ => return Err("Invalid observe_after".into()),
        };
        if image && !screenshots {
            return Err("Screenshot sharing was not approved locally".into());
        }
        let expect = args
            .get("expect")
            .map(|value| -> Result<Wait> {
                let mut probe = value.clone();
                if !matches!(
                    probe["condition"].as_str(),
                    Some("text" | "element" | "menu")
                ) || probe.get("session_id").is_some()
                    || probe.get("reference").is_some()
                {
                    return Err(
                        "Use text, menu or element selector in expect. The window is implicit."
                            .into(),
                    );
                }
                probe["session_id"] = json!("current");
                Wait::parse(&probe)
            })
            .transpose()?;
        Ok(Self {
            tree,
            on_failure: args["observe_after"] == "on_failure",
            image,
            expect,
        })
    }
}

pub(crate) async fn call(client: &Client, name: String, args: Value) -> Result<Value> {
    let client = client.clone();
    tokio::task::spawn_blocking(move || client.call(name, args))
        .await
        .map_err(|_| "Agent worker unavailable")?
}

pub(crate) async fn verify(client: &Client, wait: Wait) -> Result<Value> {
    let start = Instant::now();
    let deadline = start + wait.timeout();
    let args = wait.probe_args();
    let mut known = false;
    let matched = loop {
        if Instant::now() >= deadline {
            break false;
        }
        let sample = call(client, "__agent_wait_probe".into(), args.clone());
        match timeout_at(deadline, sample).await {
            Err(_) => break false,
            Ok(Ok(probe)) => {
                known = probe["known"] == true;
                if probe["matched"] == true {
                    break true;
                }
            }
            Ok(Err(e))
                if e == "GUI coordinator busy; retry with a fresh observation"
                    || e == "AGENT_BUSY_OR_CLOSED" => {}
            Ok(Err(e)) => return Err(e),
        }
        sleep_until((Instant::now() + Duration::from_millis(100)).min(deadline)).await;
    };
    Ok(
        json!({"condition":wait.condition.name(),"matched":matched,"known":known,
        "elapsed_ms":start.elapsed().as_millis(),
        "code":if matched {None} else {Some("WAIT_TIMEOUT")}}),
    )
}

pub(crate) async fn run(
    client: &Client,
    name: String,
    args: Value,
    screenshots: bool,
) -> Result<Value> {
    let after = Feedback::parse(&args, screenshots)?;
    let mut result = if name == "agent_action_batch" && args.get("sequence").is_some() {
        if args.get("steps").is_some() {
            return Err("Choose steps or sequence".into());
        }
        crate::agent_sequence::run(client, &args["sequence"]).await?
    } else {
        call(client, name, args).await?
    };
    let complete = result["complete"] != false;
    if let Some(wait) = after.expect.filter(|_| complete) {
        let check = verify(client, wait)
            .await
            .unwrap_or_else(|e| json!({"matched":false,"error":e}));
        let verified = check["matched"] == true;
        result["verified"] = json!(verified);
        result["verification"] = check;
        result["delivery"] = json!(if verified {
            "delivered_verified"
        } else {
            "delivered_unverified"
        });
    }
    if after.tree
        || (after.on_failure && (!complete || result["verified"] == false || result["ok"] == false))
    {
        match call(client, "agent_snapshot".into(), json!({})).await {
            Ok(tree) => {
                result["snapshot"] = tree;
                result["next"] = json!("Use the new snapshot references.");
            }
            Err(e) => result["snapshot_error"] = json!(e),
        }
    }
    if after.image {
        match call(client, "agent_screenshot".into(), json!({})).await {
            Ok(image) => result["after_image"] = image,
            Err(e) => result["screenshot_error"] = json!(e),
        }
    }
    if !complete
        || result["verified"] == false
        || result.get("snapshot_error").is_some()
        || result.get("screenshot_error").is_some()
    {
        result["next"] =
            json!("Inspect the current window. Do not repeat the action automatically.");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feedback_validates_before_delivery() {
        for args in [
            json!({"observe_after":true}),
            json!({"observe_after":"both"}),
            json!({"expect":{"condition":"element","reference":"old"}}),
            json!({"expect":{"condition":"menu","session_id":"other"}}),
            json!({"expect":{"condition":"event","event":"menu_closed"}}),
            json!({"expect":{"condition":"element","role":"bogus"}}),
            json!({"expect":{"condition":"text","text":"ready","timeout_ms":0}}),
        ] {
            assert!(Feedback::parse(&args, false).is_err());
        }
        let valid = Feedback::parse(
            &json!({"observe_after":"both",
            "expect":{"condition":"element","role":"button","property":"enabled"}}),
            true,
        )
        .unwrap();
        assert!(valid.image && valid.tree && valid.expect.is_some());
        assert!(Feedback::parse(&json!({}), false).unwrap().expect.is_none());
    }
}
