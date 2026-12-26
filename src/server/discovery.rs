use super::*;
pub(super) const GROUPS: &[&str] = &[
    "files", "terminal", "browser", "desktop", "vision", "audio", "project",
];
pub(super) fn common(n: &str) -> bool {
    matches!(
        n,
        "policy_status" | "tool_catalog" | "tool_search" | "tool_inspect" | "connector_diagnostics"
    )
}
fn group(n: &str) -> &'static str {
    match n {
        _ if common(n) => "common",
        _ if n.starts_with("workspace_") => "files",
        _ if n.starts_with("terminal_") => "terminal",
        _ if n.starts_with("audio_") => "audio",
        _ if n.starts_with("browser_") => "browser",
        "agent_ocr"
        | "agent_frame_sequence"
        | "agent_screenshot"
        | "agent_screenshot_save"
        | "agent_zoom"
        | "agent_color_picker"
        | "agent_overlay_clear"
        | "agent_note" => "vision",
        _ if n.starts_with("agent_screen") || n.starts_with("agent_visual") => "vision",
        _ if n.starts_with("agent_") => "desktop",
        _ => "project",
    }
}
pub(super) fn in_group(name: &str, g: &str) -> bool {
    common(name)
        || group(name) == g
        || (g == "vision"
            && matches!(
                name,
                "agent_session"
                    | "agent_windows"
                    | "agent_open"
                    | "agent_close"
                    | "agent_apps"
                    | "agent_focus_guard"
            ))
}
pub(super) fn subset(g: &str) -> Vec<&'static Value> {
    catalog()
        .iter()
        .filter(|v| in_group(v["name"].as_str().unwrap_or_default(), g))
        .collect()
}
fn aliases(name: &str) -> &'static str {
    match name {
        "agent_note" | "agent_overlay_clear" => "подсказка подсказку заметка поверх экрана",
        "agent_frame_sequence" => "серия кадров интервал",
        "agent_mouse_hold" | "agent_mouse_drag_relative" | "agent_mouse_path" => {
            "мышь кнопка удержание перетаскивание траектория"
        }
        "agent_input_state" | "agent_input_cancel" | "agent_input_test" => {
            "состояние отмена проверка ввода клавиши"
        }
        "agent_key_hold" => "удержание клавиши движение персонажа",
        "agent_mouse_relative" => "мышь поворот камеры обзор",
        "agent_input_sequence" => "последовательность ввод движение мышь клавиши камера",
        "agent_ocr" => "распознавание текста распознать текст экран",
        "agent_zoom" => "увеличить масштаб",
        "workspace_find_duplicates" => "дубликаты одинаковые файлы",
        "workspace_delete" => "удалить корзина",
        "workspace_replace_all" => "замена заменить текст",
        "workspace_copy" => "копировать копия",
        "workspace_compare" => "сравнить папки",
        "workspace_sync" => "синхронизация синхронизировать",
        "workspace_metadata" => "метаданные кодировка",
        "workspace_restore" | "workspace_checkpoint" => "восстановить контрольная точка",
        _ => match group(name) {
            "files" => "файлы папка",
            "vision" => "экран скриншот",
            "desktop" => "окно интерфейс мышь клавиатура",
            "audio" => "звук аудио громкость",
            "browser" => "браузер сайт",
            "terminal" => "команда терминал",
            "project" => "проект задачи",
            _ => "инструменты каталог",
        },
    }
}
fn tool_example(t: &Value) -> Value {
    let session = "<approved session ID>";
    match t["name"].as_str() {
        Some("agent_frame_sequence") => json!({"session_id":session,"count":3,"interval_ms":300}),
        Some("agent_mouse_hold") => {
            json!({"session_id":session,"button":"right","duration_ms":400})
        }
        Some("agent_mouse_drag_relative") => {
            json!({"session_id":session,"button":"left","duration_ms":400,"dx":80,"dy":0})
        }
        Some("agent_mouse_path") => {
            json!({"session_id":session,"points":[{"dx":10,"dy":10,"duration_ms":150}]})
        }
        Some("agent_key_hold") => json!({"session_id":session,"key":"W","duration_ms":800}),
        Some("agent_mouse_relative") => {
            json!({"session_id":session,"dx":90,"dy":0,"duration_ms":300})
        }
        Some("agent_input_sequence") => {
            json!({"session_id":session,"steps":[{"keys":["W"],"duration_ms":500},{"keys":["W"],"dx":90,"duration_ms":300}]})
        }
        _ => example(&t["inputSchema"]),
    }
}
fn example(schema: &Value) -> Value {
    if let Some(v) = schema.get("default").or_else(|| schema["enum"].get(0)) {
        return v.clone();
    }
    match schema["type"].as_str() {
        Some("object") => {
            let mut result = json!({});
            for k in schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                result[k] = match k {
                    "path" | "source" => json!("example.txt"),
                    "destination" => json!("copy.txt"),
                    "session_id" => json!("<approved session ID>"),
                    "query" => json!("screenshot"),
                    "name" => json!("workspace_metadata"),
                    "text" => json!("Example"),
                    _ => example(&schema["properties"][k]),
                };
            }
            result
        }
        Some("integer" | "number") => schema.get("minimum").cloned().unwrap_or(json!(1)),
        Some("boolean") => json!(false),
        Some("array") => json!([example(&schema["items"])]),
        _ => json!("<value>"),
    }
}
pub(super) fn lookup(
    n: &str,
    args: &Value,
    allowed: &[Value],
    scope: Option<&str>,
) -> Result<Value, String> {
    let category = args
        .get("category")
        .map(|v| {
            v.as_str()
                .filter(|c| GROUPS.contains(c))
                .ok_or("Invalid category")
        })
        .transpose()?;
    let listed = |name: &str| scope.is_none_or(|g| in_group(name, g));
    let summarize = |t: &Value| {
        let name = t["name"].as_str().unwrap();
        json!({"name":name,"category":group(name),"allowed":allowed.contains(&t["name"]),"listed":listed(name)})
    };
    let tools = catalog();
    match n {
        "tool_catalog" => {
            let compact = args
                .get("compact")
                .map(|v| v.as_bool().ok_or("Invalid compact"))
                .transpose()?
                .unwrap_or(false);
            let mut denied = Vec::new();
            let mut unlisted = Vec::new();
            let mut groups = json!({});
            for g in GROUPS.iter().copied().chain(["common"]) {
                if category
                    .is_none_or(|c| c == g || g == "common" || c == "vision" && g == "desktop")
                {
                    groups[g] = json!(
                        tools
                            .iter()
                            .filter(|t| {
                                let n = t["name"].as_str().unwrap();
                                group(n) == g && category.is_none_or(|c| in_group(n, c))
                            })
                            .map(|t| {
                                if !compact {
                                    return summarize(t);
                                }
                                if !allowed.contains(&t["name"]) {
                                    denied.push(&t["name"]);
                                }
                                if !listed(t["name"].as_str().unwrap()) {
                                    unlisted.push(&t["name"]);
                                }
                                t["name"].clone()
                            })
                            .collect::<Vec<_>>()
                    );
                }
            }
            let mut result = json!({"groups":groups,"total":tools.len(),"profile":scope,"endpoint":"/mcp/{category}","default":"/mcp"});
            if compact {
                result["denied"] = json!(denied);
                result["unlisted"] = json!(unlisted);
            }
            Ok(result)
        }
        "tool_inspect" => {
            let t = tools
                .iter()
                .find(|t| t["name"] == args["name"])
                .ok_or("Unknown tool")?;
            Ok(
                json!({"tool":t,"status":summarize(t),"example_arguments":tool_example(t),"note":"Template only. Supply actual paths, observations, permissions and IDs."}),
            )
        }
        "tool_search" => {
            let q = args["query"]
                .as_str()
                .map(str::trim)
                .filter(|q| !q.is_empty() && q.chars().count() <= 100)
                .ok_or("Invalid query")?
                .to_lowercase();
            let mut matches = Vec::new();
            for t in tools {
                let name = t["name"].as_str().unwrap();
                if category.is_some_and(|c| !in_group(name, c)) {
                    continue;
                }
                let keys = t["inputSchema"]["properties"]
                    .as_object()
                    .map(|o| {
                        o.keys()
                            .filter(|k| {
                                !matches!(
                                    k.as_str(),
                                    "activity_label" | "activity_progress" | "agent_session_id"
                                ) || q.split_whitespace().any(|word| word == k.as_str())
                            })
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let index = format!(
                    "{} {} {} {} {}",
                    name,
                    group(name),
                    aliases(name),
                    t["description"],
                    keys
                )
                .to_lowercase();
                if q.split_whitespace().all(|word| index.contains(word)) {
                    let mut hit = summarize(t);
                    hit["description"] = t["description"].clone();
                    matches.push(hit);
                }
            }
            matches.sort_by_key(|t| {
                let name = t["name"].as_str().unwrap();
                (name != q, !name.starts_with(&q), !name.contains(&q))
            });
            Ok(json!({"matches":matches}))
        }
        "connector_diagnostics" => {
            let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
            let expected: Vec<_> = names.iter().copied().filter(|s| listed(s)).collect();
            let mut result = json!({"server":server_capabilities(),"profile":scope,"expected_count":expected.len(),"allowed_count":allowed.iter().filter(|v|listed(v.as_str().unwrap_or_default())).count(),"comparison":null,"profiles":GROUPS,"default":"/mcp"});
            if let Some(hash) = args.get("catalog_sha256") {
                let h = hash
                    .as_str()
                    .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or("Invalid SHA-256")?;
                result["full_catalog_matches"] = json!(
                    server_capabilities()["catalog_sha256"]
                        .as_str()
                        .unwrap()
                        .eq_ignore_ascii_case(h)
                );
            }
            if let Some(items) = args.get("client_tools") {
                let mut client = std::collections::BTreeSet::new();
                for item in items
                    .as_array()
                    .filter(|v| v.len() <= 256)
                    .ok_or("Invalid client_tools")?
                {
                    client.insert(
                        item.as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 100)
                            .ok_or("Invalid tool name")?,
                    );
                }
                let missing: Vec<_> = expected
                    .iter()
                    .copied()
                    .filter(|s| !client.contains(s))
                    .collect();
                let unexpected: Vec<_> = client
                    .iter()
                    .copied()
                    .filter(|s| !expected.contains(s))
                    .collect();
                result["comparison"] = json!({"reported_count":client.len(),"missing":missing,"unexpected":unexpected});
            }
            Ok(result)
        }
        _ => Err("Unknown discovery tool".into()),
    }
}
