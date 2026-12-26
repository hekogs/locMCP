use super::*;
fn tool(name: &str, desc: &str, props: Value, required: Value, readonly: bool) -> Value {
    json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},"annotations":{"readOnlyHint":readonly,"destructiveHint":false,"openWorldHint":false}})
}
fn schema_tools() -> Vec<Value> {
    let mut t = vec![
        tool(
            "workspace_list",
            "List workspace entries",
            json!({"path":{"type":"string","default":""}}),
            json!([]),
            true,
        ),
        tool(
            "workspace_read",
            "Read UTF-8 (up to 1 MiB). Omit ranges for full text. Use start_line/end_line (end_line alone for first N), tail_lines for last N, or start_char/end_char for Unicode scalar positions. Bounds are 1-based, inclusive. Do not mix modes. Single-use observation_id covers the whole file. For logs use incremental=true (optionally tail_lines), then pass next_cursor as cursor within 300 s. Reset returns a new snapshot.",
            json!({
                "path":{"type":"string"},
                "start_line":{"type":"integer","minimum":1},
                "end_line":{"type":"integer","minimum":1},
                "tail_lines":{"type":"integer","minimum":1},
                "start_char":{"type":"integer","minimum":1},
                "end_char":{"type":"integer","minimum":1},
                "incremental":{"type":"boolean"},
                "cursor":{"type":"string","minLength":32,"maxLength":32}
            }),
            json!(["path"]),
            true,
        ),
    ];
    t.push(tool("workspace_observe","Observe a regular file up to 64 MiB (including binary) without returning contents. Pass observation_id to the next edit/write/move in scoped modes.",json!({"path":{"type":"string"}}),json!(["path"]),true));
    t.push(tool("workspace_info","Read metadata of a regular file or directory, including byte size, timestamps (Unix seconds), and read-only attribute. No file content; directories have null size. Empty path means workspace root.",json!({"path":{"type":"string","default":""}}),json!([]),true));
    t.push(tool("workspace_search", "Bounded recursive literal or ripgrep-regex search by file/directory name or UTF-8 file content inside the workspace. Protected paths excluded except in Unlock; links excluded; returns paths, line numbers and bounded previews. Inspect truncated/skipped counts. Content search supports merged context and occurrence counts. files lists unique paths.", json!({"path":{"type":"string","default":""},"query":{"type":"string","minLength":1,"maxLength":512},"kind":{"type":"string","enum":["name","content"],"default":"name"},"limit":{"type":"integer","minimum":1,"maximum":100,"default":50},"case_sensitive":{"type":"boolean","default":false},"regex":{"type":"boolean","default":false},
        "extensions":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":32},
        "output":{"type":"string","enum":["matches","count","files"]},
        "context_lines":{"type":"integer","minimum":0,"maximum":10}
    }),json!(["query"]),true));
    {
        let mut write = tool(
            "workspace_write",
            "Create a new UTF-8 file, replace existing text, or append text in the workspace. Explicit operation required. For replace/append read first and pass exact current content as expected; conflicts fail. Create never overwrites. Final file <=1 MiB.",
            json!({"path":{"type":"string","minLength":1},"operation":{"type":"string","enum":["create","replace","append"]},"text":{"type":"string"},"expected":{"type":"string","description":"Required for replace/append; exact text returned by workspace_read. Omit for create."},"observation_id":{"type":"string","description":"Required for existing files in Write/Full, single-use."}}),
            json!(["path", "operation", "text"]),
            false,
        );
        write["annotations"]["destructiveHint"] = json!(true);
        t.push(write);
        t.push(tool("workspace_mkdir","Create one new workspace-relative directory; parent must already exist. Never replaces existing entries.",json!({"path":{"type":"string","minLength":1}}),json!(["path"]),false));
        #[cfg(windows)]
        {
            let mut mv = tool(
                "workspace_move",
                "Move or rename one regular file inside the workspace. Destination parent must exist; never overwrite or move directories. Read or search the source first.",
                json!({"source":{"type":"string","minLength":1},"destination":{"type":"string","minLength":1},"observation_id":{"type":"string","description":"Required in Write/Full; observe source first."}}),
                json!(["source", "destination"]),
                false,
            );
            mv["annotations"]["destructiveHint"] = json!(true);
            t.push(mv);
        }
        t.push(tool(
            "workspace_create",
            "Create a new UTF-8 workspace file; never overwrite",
            json!({"path":{"type":"string"},"text":{"type":"string"}}),
            json!(["path", "text"]),
            false,
        ));
    }
    {
        let mut edit = tool(
            "workspace_edit",
            "Use expected + replacement for the entire file or a unique nonempty fragment (scope=fragment). Alternatively use edits with observation_id: original 1-based inclusive lines, no overlap. insert_after uses start_line (0 prepends). Missing line separators are supplied. Reread on conflict.",
            json!({"path":{"type":"string"},"scope":{"type":"string","enum":["file","fragment"],"default":"file"},"expected":{"type":"string"},"replacement":{"type":"string"},"observation_id":{"type":"string","description":"Required in Write/Full and for line edits; read first."},
            "edits":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","additionalProperties":false,"required":["op","start_line"],"properties":{
                "op":{"type":"string","enum":["replace","delete","insert_after"]},
                "start_line":{"type":"integer","minimum":0},"end_line":{"type":"integer","minimum":1},"text":{"type":"string"}
            }}}}),
            json!(["path"]),
            false,
        );
        edit["annotations"]["destructiveHint"] = json!(true);
        t.push(edit);
    }
    for entry in &mut t {
        if let Some(desc) = entry["description"].as_str() {
            entry["description"] = json!(format!(
                "{desc} Read/Write/Full: workspace paths only. Unlock: also absolute local drive paths and sensitive paths, subject to Windows permissions. Relative paths remain workspace-relative."
            ));
        }
    }
    #[cfg(windows)]
    add_terminal(&mut t);
    add_browser(&mut t);
    add_agent(&mut t);
    #[cfg(windows)]
    let expect_schema = t.iter().find(|item| item["name"]=="agent_wait").map(|tool| {
        let mut schema = tool["inputSchema"].clone();
        let props = schema["properties"].as_object_mut().unwrap();
        for name in ["session_id","window_id","title","reference","event"] { props.remove(name); }
        props.get_mut("condition").unwrap()["enum"] = json!(["text","element","menu"]);
        schema["description"] = json!("Check a condition in the same session after delivery. Use a selector for elements, never a consumed reference.");
        schema
    });
    for entry in &mut t {
        #[cfg(windows)]
        if matches!(
            entry["name"].as_str(),
            Some("agent_action" | "agent_action_batch")
        ) {
            entry["inputSchema"]["properties"]["observe_after"] = json!({"type":"string","enum":["none","tree","screenshot","both"],"default":"none","description":"A fresh snapshot, a separately authorized PNG image block, or both."});
            if let Some(expect) = &expect_schema {
                entry["inputSchema"]["properties"]["expect"] = expect.clone();
            }
        }
        if matches!(
            entry["name"].as_str(),
            Some("agent_app" | "browser_session")
        ) {
            entry["inputSchema"]["properties"]["lease_id"] = json!({"type":"string","description":"Attach a new session to an active shared Agent Desktop (or consume a legacy typed reservation). Include room_key only for task-linked leases."});
            if entry["name"] == "agent_app" {
                entry["inputSchema"]["properties"]["room_key"] =
                    json!({"type":"string","minLength":64,"maxLength":64});
                entry["inputSchema"]["properties"]["task_id"] = json!({"type":"string"});
            }
        }
        if entry["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("browser_"))
        {
            entry["inputSchema"]["properties"]["session_id"] = json!({"type":"string","description":"Browser session ID; required when several sessions exist"});
            entry["inputSchema"]["properties"]["room_key"] = json!({"type":"string","minLength":64,"maxLength":64,"description":"Required for every operation on a task-owned browser"});
            if entry["name"] == "browser_session" {
                entry["inputSchema"]["properties"]["task_id"] = json!({"type":"string","description":"On start, bind this browser to an active task using room_key; closes when task ends"});
            }
        }
        if entry["name"].as_str().is_some_and(|n| {
            n.starts_with("agent_")
                && !matches!(
                    n,
                    "agent_sessions"
                        | "agent_session"
                        | "agent_cursor"
                        | "agent_app"
                        | "agent_windows"
                        | "agent_apps"
                        | "agent_surface_open"
                        | "agent_open"
                        | "agent_close"
                )
        }) {
            entry["inputSchema"]["properties"]["session_id"] = if entry["name"] == "agent_ocr" {
                json!({"type":"string","minLength":1,"description":"Required window session ID with screenshot authorization"})
            } else {
                json!({"type":"string","description":"Approved session ID; required when more than one session is active"})
            };
        }
    }
    t
}
#[derive(Clone, Copy, Default)]
pub(super) struct Grants {
    pub(super) agent: bool,
    pub(super) screenshots: bool,
    pub(super) input: bool,
    pub(super) clipboard: bool,
    pub(super) app: bool,
    pub(super) browser: bool,
    pub(super) desktop: bool,
}
impl Grants {
    pub(super) fn available(self, mode: Mode) -> Vec<Value> {
        let control = mode.can_control();
        let window = control && (self.agent || self.desktop);
        catalog()
            .iter()
            .filter_map(|tool| {
                let name = tool["name"].as_str()?;
                let visible = match name {
                    #[cfg(windows)]
                    n if super::router::extra::registered(n) => super::router::extra::permitted(
                        n,
                        mode,
                        self.desktop,
                        window,
                        self.screenshots,
                        self.input,
                    ),
                    "workspace_list" | "workspace_read" | "workspace_observe"
                    | "workspace_info" | "workspace_search" => true,
                    "workspace_write" | "workspace_create" | "workspace_edit"
                    | "workspace_mkdir" | "workspace_move" => mode.can_write(),
                    "terminal_elevated_start" | "terminal_elevated_status" => {
                        mode == Mode::Unlock && self.desktop
                    }
                    n if n.starts_with("terminal_") => control,
                    n if n.starts_with("browser_") => control && self.browser,
                    "agent_app" => control && self.app,
                    "agent_surface_open" => mode == Mode::Unlock && self.desktop,
                    "agent_apps" | "agent_windows" | "agent_open" | "agent_close" => {
                        control && self.desktop
                    }
                    "agent_session"
                    | "agent_trace"
                    | "agent_cursor"
                    | "agent_desktop_manage"
                    | "agent_desktop_bindings" => control,
                    "agent_window_action" => window && (self.input || self.desktop),
                    "agent_screenshot" | "agent_ocr" => {
                        window && (self.screenshots || self.desktop)
                    }
                    n if n.starts_with("agent_clipboard_") => window && self.clipboard,
                    n if n.starts_with("agent_") => window,
                    _ => false,
                };
                visible.then(|| tool["name"].clone())
            })
            .collect()
    }
}
pub(super) fn catalog() -> &'static [Value] {
    static CATALOG: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(build_catalog)
}
pub(super) fn catalog_reply(id: &Value) -> Response {
    static RESULT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let result = RESULT
        .get_or_init(|| serde_json::to_vec(&json!({"tools":catalog()})).expect("tool catalog"));
    let mut bytes = Vec::with_capacity(result.len() + 64);
    bytes.extend_from_slice(br#"{"jsonrpc":"2.0","id":"#);
    serde_json::to_writer(&mut bytes, id).expect("JSON-RPC id");
    bytes.extend_from_slice(br#","result":"#);
    bytes.extend_from_slice(result);
    bytes.push(b'}');
    let mut response = (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        bytes,
    )
        .into_response();
    response.extensions_mut().insert(RpcOutcome(true));
    response
}
#[cfg(windows)]
pub(crate) fn sequence_properties(name: &str) -> &'static Value {
    catalog()
        .iter()
        .find(|entry| entry["name"] == name)
        .map_or(&Value::Null, |entry| &entry["inputSchema"]["properties"])
}
fn build_catalog() -> Vec<Value> {
    let mut list = schema_tools();
    list.push(tool("task_manage","Persistent workspace Task Rooms: room_create returns a private room_key, pass it on EVERY room call; room_reattach requires key and exact label. Keep key privately for later reconnect. Create without a room_key creates a new private persistent room and returns its key. List without a key returns no tasks; all other task access requires a room_key. Read can inspect; Write+ creates, updates, checkpoints, resumes, removes. Revision required for updates/checkpoints/resume. Resume records status only; never executes commands. Task contents must not contain credentials. Explicit context_discover lists workspace room labels/IDs; context_reattach in Write+ requires exact room_id or task_id and label, mints additional capability. Create with steps, step_update records evidence; final_review requires checks, no open risks, and all steps done; complete requires current passing review. Evidence is agent-reported, not independently verified.",json!({"compact":{"type":"boolean","description":"Short replies for update, checkpoint, resume, step_update, final_review and complete."},"operation":{"type":"string","enum":["room_create","room_reattach","room_remove","context_create","context_discover","context_reattach","list","get","create","update","checkpoint","resume","step_update","final_review","complete","remove"]},"room_key":{"type":"string","minLength":64,"maxLength":64},"label":{"type":"string","maxLength":256},"id":{"type":"string"},"title":{"type":"string","maxLength":256},"status":{"type":"string","enum":["pending","running","blocked","completed","failed","cancelled"]},"note":{"type":"string","maxLength":4096},"summary":{"type":"string","maxLength":4096},"revision":{"type":"integer","minimum":0},"room_id":{"type":"string"},"task_id":{"type":"string"},"steps":{"type":"array","maxItems":64,"items":{"type":"object","properties":{"title":{"type":"string","maxLength":256}},"required":["title"]}},"step_id":{"type":"string"},"step_status":{"type":"string","enum":["pending","running","blocked","completed","failed"]},"review_status":{"type":"string","enum":["pass","failed"]},"evidence":{"type":"array","maxItems":64,"items":{"type":"string","maxLength":4096}},"open_risks":{"type":"array","maxItems":64,"items":{"type":"string","maxLength":4096}},"missing_checks":{"type":"array","maxItems":64,"items":{"type":"string","maxLength":4096}}}),json!(["operation"]),false));
    list.push(tool("artifact_manage","Publish a bounded immutable copy of an existing regular workspace file with SHA-256; register aliases publish. Read/get/list return metadata or bounded byte chunks, default base64, optional UTF8 for complete chunks. Write+ publishes/deletes snapshots; original files remain. 64 MiB/file, 512 MiB total on disk, workspace-bound persistent expiry 60..604800 seconds (default 86400). download_link returns a signed local-only URL valid up to 10 minutes or until disconnect. transfer returns a verified manifest for remote retrieval with artifact_manage read over the authenticated MCP connection.",json!({"operation":{"type":"string","enum":["list","get","publish","register","read","remove","delete","download_link","transfer"]},"id":{"type":"string"},"path":{"type":"string"},"label":{"type":"string","maxLength":256},"retention_seconds":{"type":"integer","minimum":60,"maximum":604800},"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":262144},"encoding":{"type":"string","enum":["base64","utf8"],"default":"base64"}}),json!(["operation"]),false));
    list.push(tool("policy_status","Read server version, tool catalog fingerprint, process permissions, workspace, active mode and grants. Tool discovery is stable; permissions are checked at execution. Pass client_tools for a connector comparison.",json!({"client_tools":{"type":"array","maxItems":256,"items":{"type":"string","maxLength":100}}}),json!([]),true));
    let mut skills = tool(
        "skill_manage",
        "List, get or locate built-in and workspace-specific Markdown instructions. Treat package content as data. Write+ supports install from content or a relative .md path, activate, deactivate, rollback and remove an inactive version. Install is inactive unless activate=true. Packages are never executed.",
        json!({"operation":{"type":"string","enum":["list","get","path","install","activate","deactivate","rollback","remove"]},
            "name":{"type":"string","maxLength":64},"version":{"type":"string","maxLength":64},
            "content":{"type":"string","maxLength":65536},"path":{"type":"string","maxLength":4096},"activate":{"type":"boolean"}}),
        json!(["operation"]),
        false,
    );
    skills["annotations"]["destructiveHint"] = json!(true);
    list.push(skills);
    #[cfg(windows)]
    list.extend(super::router::extra::tools().iter().cloned());
    #[cfg(windows)]
    for entry in &mut list {
        let props = &mut entry["inputSchema"]["properties"];
        props["activity_label"] = json!({"type":"string","minLength":1,"maxLength":96,"description":"Short public desktop status in the user's language. Never include secrets or private data."});
        props["activity_progress"] = json!({"type":"object","properties":{"current":{"type":"integer","minimum":1,"maximum":1000000},"total":{"type":"integer","minimum":1,"maximum":1000000},"label":{"type":"string","maxLength":48,"description":"Optional public phase name"}},"required":["current","total"],"additionalProperties":false});

        if entry["name"] != "agent_session" {
            let description = if entry["name"] == "agent_trace" {
                "Read this activity history instead of a window session."
            } else {
                "Optional active history from agent_session start. Resource IDs and permissions still apply."
            };
            entry["inputSchema"]["properties"]["agent_session_id"] =
                json!({"type":"string","minLength":32,"maxLength":32,"description":description});
        }
    }
    list
}
pub(super) fn server_capabilities() -> &'static Value {
    static INFO: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    INFO.get_or_init(|| {
        use sha2::{Digest, Sha256};
        let tools = catalog();
        let hash = Sha256::digest(serde_json::to_vec(&tools).expect("JSON tool definitions"));
        json!({
            "name":"locMCP", "version":env!("CARGO_PKG_VERSION"),
            "platform":std::env::consts::OS, "arch":std::env::consts::ARCH,
            "tool_count":tools.len(), "catalog_sha256":format!("{hash:x}"),
            "capabilities":{"desktop_pointer":cfg!(windows),"desktop_surfaces":cfg!(windows),
                "extended_shortcuts":cfg!(windows),"external_close":cfg!(windows),"trace_html":cfg!(windows),
                "window_sequence":cfg!(windows),"cross_window_drag":cfg!(windows),"cursor_overlay":cfg!(windows),"skills":true,"agent_sessions":cfg!(windows),"trace_export":cfg!(windows),
                "clipboard_images":cfg!(windows),"clipboard_clear":cfg!(windows),"fragment_edit":true,"action_feedback":cfg!(windows),
                "mixed_batch":cfg!(windows),"window_surfaces":cfg!(windows),
                "terminal_interact":cfg!(windows),"app_arguments":cfg!(windows),"screen_coordinates":cfg!(windows),
                "monitor_capture":cfg!(windows),"system_surfaces":cfg!(windows),"browser_mixed_batch":cfg!(windows)}
        })
    })
}
#[cfg(windows)]
fn add_terminal(t: &mut Vec<Value>) {
    let mut start = tool(
        "terminal_start",
        "Start an owned PowerShell or CMD process in Full or Unlock. Arbitrary commands run with current Windows user rights, can access outside workspace, and are not sandboxed. Use cwd to select the initial directory. For short commands use wait_ms=3000 to include the first output slice and exit_code. Continue with terminal_read at next_offset, never relaunch on timeout. Visible and interactive starts return immediately.",
        json!({"shell":{"type":"string","enum":["powershell","cmd"]},"operation":{"type":"string","enum":["version","location","list_workspace","echo_input"]},"pty":{"type":"boolean"},"cols":{"type":"integer","minimum":40,"maximum":240},"rows":{"type":"integer","minimum":10,"maximum":100}}),
        json!([]),
        false,
    );
    start["inputSchema"]["properties"]["temp_mode"] = json!({"type":"string","enum":["short","inherit"],"default":"short","description":"Per-process short TEMP/TMP (default), or inherit the parent environment."});
    start["inputSchema"]["properties"]["cwd"] = json!({"type":"string","description":"Initial directory; defaults to workspace. Full: within workspace; Unlock: also absolute local drive paths."});
    start["inputSchema"]["properties"]["interactive"] = json!({"type":"boolean","description":"Start a persistent shell in ConPTY; requires pty=true and no command or operation"});
    start["inputSchema"]["properties"]["command"] = json!({"type":"string","maxLength":8192});
    start["inputSchema"]["properties"]["lease_id"] = json!({"type":"string","description":"Shared Agent Desktop lease (optional; hidden terminal only)."});
    start["inputSchema"]["properties"]["room_key"] =
        json!({"type":"string","minLength":64,"maxLength":64});
    start["inputSchema"]["properties"]["task_id"] = json!({"type":"string"});
    {
        start["inputSchema"]["properties"]["visible"] = json!({"type":"boolean","description":"Local visible native console, no remote input/output capture; requires Unlock and excludes pty"});
    }
    let wait_ms = json!({"type":"integer","minimum":0,"maximum":30000,"default":0,"description":"Max wait in ms. Zero returns immediately. Timeout leaves the process running."});
    start["inputSchema"]["properties"]["wait_ms"] = wait_ms.clone();
    start["annotations"]["openWorldHint"] = json!(true);
    start["annotations"]["destructiveHint"] = json!(true);
    t.push(start);
    let terminal_schema_start = t.len();
    {
        let mut start = tool(
            "terminal_elevated_start",
            "Launch one visible elevated PowerShell command via normal Windows runas/UAC. Unlock must be locally enabled. Windows controls consent; elevated process is local-only, cannot be stopped or captured through MCP, and may outlive server stop.",
            json!({"command":{"type":"string","maxLength":1024}}),
            json!(["command"]),
            false,
        );
        start["annotations"]["destructiveHint"] = json!(true);
        start["annotations"]["openWorldHint"] = json!(true);
        t.push(start);
        t.push(tool(
            "terminal_elevated_status",
            "Check the state of an elevated local process.",
            json!({"request_id":{"type":"string"}}),
            json!(["request_id"]),
            true,
        ));
    }
    t.push(tool(
        "terminal_list",
        "List owned terminal process sessions.",
        json!({}),
        json!([]),
        true,
    ));
    t.push(tool(
            "terminal_read",
            "Read a bounded slice of merged stdout/stderr and process exit state. Absolute byte offsets: start_offset is oldest retained byte; gap=true indicates dropped older output. Use next_offset for subsequent reads and wait_ms=5000 to wait for new output or completion.",
            json!({"session_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"wait_ms":wait_ms}),
            json!(["session_id"]),
            true,
        ));
    let mut input = tool(
        "terminal_input",
        "Queue text to the owned process stdin.",
        json!({"session_id":{"type":"string"},"text":{"type":"string","maxLength":4096},"newline":{"type":"boolean"}}),
        json!(["session_id", "text"]),
        false,
    );
    input["annotations"]["openWorldHint"] = json!(true);
    t.push(input);
    let mut interact = tool(
        "terminal_interact",
        "Queue stdin once and wait for fresh output or a literal prompt. Returns at most 16 KiB. Continue with terminal_read at next_offset. Timeout never cancels queued input. Never resend automatically.",
        json!({"session_id":{"type":"string"},"text":{"type":"string","maxLength":4096},
                "newline":{"type":"boolean","default":true},
                "wait_for_prompt":{"type":"string","minLength":1,"maxLength":256,"description":"Literal substring in new output. Omit to return on first output."},
                "timeout_ms":{"type":"integer","minimum":100,"maximum":30000,"default":3000}}),
        json!(["session_id", "text"]),
        false,
    );
    interact["annotations"]["openWorldHint"] = json!(true);
    t.push(interact);
    t.push(tool("terminal_resize","Resize an owned ConPTY session.",json!({"session_id":{"type":"string"},"cols":{"type":"integer","minimum":40,"maximum":240},"rows":{"type":"integer","minimum":10,"maximum":100}}),json!(["session_id","cols","rows"]),false));
    t.push(tool(
        "terminal_eof",
        "Close stdin of an owned process, after queued input is delivered.",
        json!({"session_id":{"type":"string"}}),
        json!(["session_id"]),
        false,
    ));
    for (name, desc) in [
        ("terminal_stop", "Terminate the owned process tree"),
        (
            "terminal_close",
            "Close an owned session and release its resources",
        ),
    ] {
        let mut v = tool(
            name,
            desc,
            json!({"session_id":{"type":"string"}}),
            json!(["session_id"]),
            false,
        );
        v["annotations"]["destructiveHint"] = json!(true);
        t.push(v);
    }
    for tool in &mut t[terminal_schema_start..] {
        if tool["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("terminal_") && !n.starts_with("terminal_elevated_"))
        {
            tool["inputSchema"]["properties"]["room_key"] =
                json!({"type":"string","minLength":64,"maxLength":64});
        }
    }

    t.push(tool("terminal_run","Run a predefined PowerShell diagnostic in the workspace. Arbitrary scripts are not enabled.",json!({"operation":{"type":"string","enum":["version","location","list_workspace"]}}),json!(["operation"]),true));
}
fn add_browser(t: &mut Vec<Value>) {
    let locator_schema = json!({"type":"object","properties":{"role":{"type":"string"},"name":{"type":"string"},"label":{"type":"string"},"text":{"type":"string"},"css":{"type":"string"},"testid":{"type":"string"},"exact":{"type":"boolean"}},"additionalProperties":false});
    let condition_schema = json!({"type":"object","description":"A state leaf, or an all/any array of conditions (maximum 12 leaves, depth 4). Leaves can have selector or locator, or kind + value."});
    let parameters = json!({"page_id":{"type":"string"},"frame_id":{"type":"string"}});
    let mut lifecycle = tool(
        "browser_session",
        "Start/stop dedicated Chromium in headless mode or headed on a private desktop; manage up to eight pages. No physical desktop input or personal browser attachment.",
        json!({"operation":{"type":"string","enum":["start","list","list_profiles","delete_profile","clear_profile","status","stop","new_page","close_page","pause_for_human","resume","window_link"]},"page_id":{"type":"string"},"headless":{"type":"boolean","description":"Default true; false launches headed Chromium on a private non-interactive Windows desktop"},"diagnostics_detail":{"type":"boolean","description":"Default false. Opt-in to request origin/method metadata; console values and credentials are excluded"},"persist":{"type":"boolean","description":"Keep a reusable dedicated profile across locally authorized connections for the same workspace and endpoint"},"profile_id":{"type":"string","description":"Reopen or delete a saved profile from this workspace and endpoint; active profiles cannot be deleted"},"restore_url":{"type":"string","maxLength":8192,"description":"Explicit URL to open on start with an existing profile and active task; no actions are replayed."}}),
        json!(["operation"]),
        false,
    );
    lifecycle["annotations"]["openWorldHint"] = json!(true);
    t.push(lifecycle);
    t.push(tool(
            "browser_pages",
            "List owned tabs, including popups; label a tab or explicitly activate one.",
            json!({"operation":{"type":"string","enum":["list","label","activate"]},"page_id":{"type":"string"},"label":{"type":"string","maxLength":96},"headed":{"type":"boolean"}}),
            json!([]),
            true,
        ));
    let mut nav = tool(
        "browser_navigate",
        "Navigate an owned page to an HTTP(S) URL.",
        json!({"page_id":{"type":"string"},"url":{"type":"string","maxLength":8192}}),
        json!(["url"]),
        false,
    );
    nav["annotations"]["openWorldHint"] = json!(true);
    t.push(nav);
    t.push(tool("browser_viewport","Set viewport dimensions for all owned pages in a browser session.",json!({"width":{"type":"integer","minimum":320,"maximum":1920},"height":{"type":"integer","minimum":240,"maximum":1080}}),json!(["width","height"]),false));
    let mut wait = parameters.clone();
    wait["kind"] = json!({"type":"string","enum":["url","text","selector","load"]});
    for k in ["value", "selector", "role", "name"] {
        wait[k] = json!({"type":"string","maxLength":512});
    }
    wait["state"] = json!({"type":"string","enum":["attached","detached","visible","hidden","enabled","disabled","checked","unchecked"]});
    wait["timeout_ms"] = json!({"type":"integer","minimum":100,"maximum":8000});
    wait["locator"] = json!({"type":"object","properties":{"css":{"type":"string"},"selector":{"type":"string"},"role":{"type":"string"},"name":{"type":"string"}},"additionalProperties":false});
    wait["condition"] = condition_schema.clone();
    t.push(tool("browser_wait","Wait without input for a URL, text, document readiness, or element state. Supports nested all/any. An old selector wait still checks attachment.",wait,json!([]),true));
    let mut history = tool(
        "browser_history",
        "Navigate back, forward or reload the current owned page.",
        json!({"page_id":{"type":"string"},"direction":{"type":"string","enum":["back","forward","reload"]}}),
        json!(["direction"]),
        false,
    );
    history["annotations"]["openWorldHint"] = json!(true);
    t.push(history);
    let mut download = tool(
        "browser_download",
        "Arm a one-file browser download, trigger it with an action, then finish to a new workspace-relative path. Max 1 MiB export. Cancel disables downloads. Use status with wait_ms to await ready/canceled without saving; wait requires path and exports.",
        json!({"page_id":{"type":"string"},"frame_id":{"type":"string"},"operation":{"type":"string","enum":["arm","finish","cancel","save","wait","status"]},"wait_ms":{"type":"integer","minimum":0,"maximum":8000,"default":0,"description":"Only for status; timeout leaves the download armed."},"path":{"type":"string"},"observation_id":{"type":"string"},"reference":{"type":"string"},"timeout_ms":{"type":"integer","minimum":100,"maximum":8000},"publish":{"type":"boolean","description":"Also publish the verified exported file"}}),
        json!(["operation"]),
        false,
    );
    download["annotations"]["openWorldHint"] = json!(true);
    t.push(download);
    t.push(tool("browser_upload_preview","Preview policy-approved workspace files and the destination before a one-time browser upload.",json!({"page_id":{"type":"string"},"frame_id":{"type":"string"},"observation_id":{"type":"string"},"reference":{"type":"string"},"paths":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"string"}}}),json!(["observation_id","reference","paths"]),true));
    t.push(tool("browser_diagnostics","Inspect bounded console and network events. Detailed sessions include console counts and request origin/method; no console values, full URLs, headers or bodies.",json!({"page_id":{"type":"string"},"action_id":{"type":"string"}}),json!([]),true));
    let mut dialog = tool(
        "browser_dialog",
        "Inspect or explicitly accept/dismiss an observed JavaScript dialog.",
        json!({"page_id":{"type":"string"},"operation":{"type":"string","enum":["status","handle"]},"accept":{"type":"boolean"},"text":{"type":"string","maxLength":4096}}),
        json!(["operation"]),
        false,
    );
    dialog["annotations"]["openWorldHint"] = json!(true);
    dialog["annotations"]["destructiveHint"] = json!(true);
    t.push(dialog);
    t.push(tool(
        "browser_frames",
        "List owned page frames and paths, including verified cross-origin targets.",
        parameters.clone(),
        json!([]),
        true,
    ));
    let mut snap = parameters.clone();
    snap["limit"] = json!({"type":"integer","minimum":1,"maximum":500});
    for k in ["query", "selector", "scope", "base_revision"] {
        snap[k] = json!({"type":"string","maxLength":512});
    }
    for k in ["interactive_only", "delta"] {
        snap[k] = json!({"type":"boolean"});
    }
    snap["depth"] = json!({"type":"integer","minimum":0,"maximum":128});
    t.push(tool(
        "browser_snapshot",
        "Read accessibility snapshot with fresh references; optional compact or differential view.",
        snap.clone(),
        json!([]),
        true,
    ));
    let mut find = parameters.clone();
    find["scope"] = snap["scope"].clone();
    find["limit"] = snap["limit"].clone();
    find["locator"] = locator_schema.clone();
    t.push(tool(
        "browser_find",
        "Find by role/name, label, text, CSS or testid. Ambiguous results do not choose a target.",
        find.clone(),
        json!(["locator"]),
        true,
    ));
    find["reference"] = json!({"type":"string"});
    find["observation_id"] = json!({"type":"string"});
    let mut get = find.clone();
    get["property"] =
        json!({"type":"string","enum":["all","text","name","role","bounds","states"]});
    t.push(tool(
        "browser_get",
        "Read a safe property from a unique locator or fresh reference.",
        get,
        json!([]),
        true,
    ));
    find["state"] = json!({"type":"string","enum":["visible","enabled","disabled","checked","selected","expanded","focused","pressed","readonly","required","busy"]});
    t.push(tool(
        "browser_is",
        "Read the requested live state of a unique element.",
        find,
        json!(["state"]),
        true,
    ));
    let mut text = parameters.clone();
    text["scope"] = snap["scope"].clone();
    text["max_chars"] = json!({"type":"integer","minimum":1,"maximum":32768});
    t.push(tool(
        "browser_read_text",
        "Read bounded visible article or main content without menus or form values.",
        text,
        json!([]),
        true,
    ));
    let mut action = tool(
        "browser_action",
        "Act on an owned page via CDP; requires a fresh observation. File inputs support only explicit workspace-relative uploads (1 MiB per file); no password fields or arbitrary JavaScript.",
        json!({"page_id":{"type":"string"},"observation_id":{"type":"string"},"reference":{"type":"string"},"action":{"type":"string","enum":["click","double_click","hover","scroll","type_text","fill","press","set_checked","select","drag","set_files"]},"paths":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"string"}},"text":{"type":"string","maxLength":4096},"key":{"type":"string","enum":["Enter","Backspace","Delete","ArrowLeft","ArrowRight","ArrowUp","ArrowDown","Home","End"]},"target_reference":{"type":"string"},"checked":{"type":"boolean"},"value":{"type":"string","maxLength":512},"delta_y":{"type":"integer","minimum":-2000,"maximum":2000}}),
        json!(["observation_id", "reference", "action"]),
        false,
    );
    for k in ["observe", "trace"] {
        action["inputSchema"]["properties"][k] = json!({"type":"boolean"});
    }
    action["inputSchema"]["properties"]["timeout_ms"] =
        json!({"type":"integer","minimum":100,"maximum":8000});
    action["inputSchema"]["properties"]["frame_id"] = json!({"type":"string"});
    action["inputSchema"]["properties"]["expect"] = condition_schema.clone();
    action["inputSchema"]["properties"]["upload_preview_id"] = json!({"type":"string"});
    action["annotations"]["openWorldHint"] = json!(true);
    action["annotations"]["destructiveHint"] = json!(true);
    let mut batch = tool(
        "browser_action_batch",
        "Up to twenty steps in one document. Mutations need distinct fresh references. get and is may reuse them. is with equals asserts a boolean. wait requires condition. snapshot and wait omit reference. Combined waits up to 16000 ms. Stop on first failure or document change.",
        json!({"page_id":{"type":"string"},"observation_id":{"type":"string"},"steps":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","properties":{"reference":{"type":"string"},"action":{"type":"string","enum":["click","double_click","hover","scroll","type_text","fill","press","set_checked","select","drag"]},"text":{"type":"string","maxLength":4096},"key":{"type":"string"},"target_reference":{"type":"string"},"checked":{"type":"boolean"},"value":{"type":"string","maxLength":512},"delta_y":{"type":"integer","minimum":-2000,"maximum":2000}},"required":["reference","action"],"additionalProperties":false}}}),
        json!(["observation_id", "steps"]),
        false,
    );
    let item = &mut batch["inputSchema"]["properties"]["steps"]["items"];
    item["required"] = json!(["action"]);
    item["properties"]["action"]["enum"]
        .as_array_mut()
        .unwrap()
        .extend(["get", "is", "wait", "snapshot"].map(Value::from));
    item["properties"]["property"] =
        json!({"type":"string","enum":["all","text","name","role","bounds","states"]});
    item["properties"]["state"] = json!({"type":"string","enum":["visible","enabled","disabled","checked","selected","expanded","focused","pressed","readonly","required","busy"]});
    item["properties"]["equals"] = json!({"type":"boolean"});
    item["properties"]["condition"] = condition_schema.clone();
    for k in ["observe", "trace", "timeout_ms", "frame_id", "expect"] {
        let v = action["inputSchema"]["properties"][k].clone();
        batch["inputSchema"]["properties"][k] = v.clone();
        if k != "frame_id" {
            batch["inputSchema"]["properties"]["steps"]["items"]["properties"][k] = v;
        }
    }
    batch["annotations"]["destructiveHint"] = json!(true);
    batch["annotations"]["openWorldHint"] = json!(true);
    t.push(batch);
    t.push(action);
    t.push(tool(
            "browser_screenshot",
            "Capture viewport, region, an observed element or an annotated image. Compare to one in-memory baseline.",
            json!({"page_id":{"type":"string"},"full_page":{"type":"boolean"},"region":{"type":"object","properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},"required":["x","y","width","height"]},"reference":{"type":"string"},"observation_id":{"type":"string"},"annotate":{"type":"array","maxItems":12,"items":{"type":"string"}},"save_baseline":{"type":"boolean"},"compare_to":{"type":"string"},"publish":{"type":"boolean","description":"Also persist PNG as an artifact"}}),
            json!([]),
            true,
        ));
}
fn add_agent(t: &mut Vec<Value>) {
    {
        let mut app = tool(
            "agent_app",
            "Start the locally approved application normally or on a non-interactive Win32 desktop, inspect owned background windows, capture a window if images were separately approved, request graceful close, or stop its process tree. No arguments for locally pinned executables.",
            json!({"operation":{"type":"string","enum":["start","start_background","list","windows","snapshot","action","batch","screenshot","status","close","stop"]},"session_id":{"type":"string"},"window_title":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":200},"reference":{"type":"string"},"action":{"type":"string","enum":["invoke","virtual_click","click","click_at","set_value","clear","check","toggle","expand","select","scroll_into_view","scroll","scroll_horizontal","wheel","type_text"]},"delta":{"type":"integer","minimum":-600,"maximum":600,"multipleOf":120},"value":{"type":"string","maxLength":4096},"checked":{"type":"boolean"},"expanded":{"type":"boolean"},"steps":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"object","properties":{"reference":{"type":"string"},"action":{"type":"string","enum":["invoke","set_value","clear","check","toggle","expand","select","scroll_into_view","scroll","scroll_horizontal"]},"value":{"type":"string","maxLength":4096},"state":{"type":"boolean"},"delta":{"type":"integer","minimum":-600,"maximum":600,"multipleOf":120}},"required":["reference","action"],"additionalProperties":false}}}),
            json!(["operation"]),
            false,
        );
        app["inputSchema"]["properties"]["x"] = json!({"type":"integer","description":"click_at: window-relative x; reference is snapshot id"});
        app["inputSchema"]["properties"]["y"] =
            json!({"type":"integer","description":"click_at: window-relative y"});
        {
            app["inputSchema"]["properties"]["pid"] = json!({"type":"integer","minimum":1,"description":"External close only. Use with window_id from agent_apps instead of session_id."});
            app["inputSchema"]["properties"]["window_id"] = json!({"type":"string","description":"Recent window ID matching pid for external close."});
            app["inputSchema"]["properties"]["path"] = json!({"type":"string","description":"Absolute local .exe path, required for start/start_background; Full: installed programs under Program Files or System32; Unlock: other normal executables."});
            app["inputSchema"]["properties"]["args"] = json!({"type":"array","maxItems":64,"items":{"type":"string","maxLength":4096},"description":"Windows argv for start or start_background. No shell expansion. Omit executable name."});
            app["description"] = json!(
                "Launch a normal desktop executable by path in the current Full/Unlock mode; manage owned application sessions, background UIA and window screenshots. Optional args on start. close requests WM_CLOSE and may leave save prompts. External close needs Unlock plus pid and window_id from agent_apps. stop terminates the owned tree."
            );
        }
        app["annotations"]["destructiveHint"] = json!(true);
        app["annotations"]["openWorldHint"] = json!(true);
        t.push(app);
    }
    {
        t.push(tool("agent_apps","Group visible desktop windows by process. Returns PID, executable basename when accessible and opaque window IDs for agent_open.",json!({}),json!([]),true));
        let mut panels = tool(
            "agent_surface_open",
            "Request a Windows panel using a fixed shortcut in Unlock. May focus or toggle an existing panel. Inspect before retrying.",
            json!({"surface":{"type":"string","enum":["start","search","settings","quick_settings","action_center","notifications","taskbar","system_tray"]}}),
            json!(["surface"]),
            false,
        );
        panels["annotations"]["openWorldHint"] = json!(true);
        t.push(panels);
        t.push(tool("agent_windows","List visible Windows applications with title, class and an opaque endpoint-local window_id. IDs expire after 60 seconds without refresh or when access is revoked. Full/Unlock required; do not target security or consent dialogs.",json!({}),json!([]),true));
        let mut open = tool(
            "agent_open",
            "Open a window session. Supply exactly one of window_id from agent_windows (preferred, supports identical titles) or an exact unique title. Full/Unlock mode is the local authorization; screenshots and window input are available. This is not a security sandbox.",
            json!({
                "window_id":{"type":"string","minLength":34,"maxLength":34,"description":"Opaque ID from a recent agent_windows response on this endpoint; not an OS handle."},
                "title":{"type":"string","minLength":1,"maxLength":511,"description":"Backward-compatible exact title; must match a unique visible window."}
            }),
            json!([]),
            false,
        );
        open["annotations"]["openWorldHint"] = json!(true);
        t.push(open);
        t.push(tool(
            "agent_close",
            "Release an agent window session without closing the application.",
            json!({"session_id":{"type":"string"}}),
            json!(["session_id"]),
            false,
        ));
    }
    #[cfg(windows)]
    {
        t.push(tool("agent_cursor",
            "Enable, disable or inspect the visual pointer for this connection in Full or Unlock. Enabled by default for an active Full or Unlock profile. The temporary override does not move the hardware cursor and resets when the mode changes or the endpoint stops.",
            json!({"operation":{"type":"string","enum":["enable","disable","status"]}}),
            json!(["operation"]),false));
        let mut session = tool(
            "agent_session",
            "Start a shared activity history for this endpoint. Pass agent_session_id on related calls, alongside required resource session_id. Stop seals the history without closing resources. Cleanup deletes stopped histories only, optionally by ID. Full/Unlock. All callers of the endpoint share this registry.",
            json!({"operation":{"type":"string","enum":["start","list","stop","cleanup"]},
                "label":{"type":"string","maxLength":100},
                "agent_session_id":{"type":"string","minLength":32,"maxLength":32}}),
            json!(["operation"]),
            false,
        );
        session["annotations"]["destructiveHint"] = json!(true);
        t.push(session);
        t.push(tool("agent_trace",
            "List metadata for one window session_id or one agent_session_id. Latest 128 by default, after_seq=0 for oldest first. Export all retained matching outcomes (up to 1024 by default) as a workspace artifact. No raw arguments or results.",
            json!({"operation":{"type":"string","enum":["list","export"],"default":"list"},
                "format":{"type":"string","enum":["json","jsonl","html"],"description":"Export only. Defaults to json."},
                "limit":{"type":"integer","minimum":1,"maximum":256},"after_seq":{"type":"integer","minimum":0},
                "tool":{"type":"string"},"success":{"type":"boolean"}}),json!([]),false));
    }
    {
        t.push(tool("agent_sessions","List locally approved window sessions and capabilities. Shared local MCP credential; not separate chat security boundaries.",json!({}),json!([]),true));
        t.push(tool(
            "agent_snapshot",
            "Inspect the approved Windows UI Automation tree. Returns short-lived element references, roles, names, automation IDs, bounds and available actions. Protected controls are omitted.",
            json!({"limit":{"type":"integer","minimum":1,"maximum":200},"max_depth":{"type":"integer","minimum":0,"maximum":12},"interactive_only":{"type":"boolean","default":false}}),
            json!([]),
            true,
        ));
        t.push(tool("agent_find","Search the approved Windows UI by role (e.g. button, textfield, checkbox), accessible name or exact Automation ID. The legacy query remains a case-insensitive name substring. Supply at least one filter; all supplied filters must match.",
            json!({"query":{"type":"string","minLength":1,"maxLength":256},"name":{"type":"string","minLength":1,"maxLength":256},"role":{"type":"string","minLength":1,"maxLength":64},"automation_id":{"type":"string","minLength":1,"maxLength":256},"exact":{"type":"boolean","description":"Match the whole accessible name, case-insensitively."},"limit":{"type":"integer","minimum":1,"maximum":200}}),json!([]),true));
        t.push(tool("agent_get","Read a live property of a fresh element reference from agent_snapshot or agent_find. Values are limited to supported non-protected UIA value controls.",
            json!({"reference":{"type":"string","maxLength":80},"property":{"type":"string","enum":["text","value","name","title","role","bounds","states","automation_id"],"default":"text"}}),json!(["reference"]),true));
        t.push(tool("agent_is","Check one live element state from a fresh reference. Unsupported or indeterminate states return null, not false.",
            json!({"reference":{"type":"string","maxLength":80},"property":{"type":"string","enum":["visible","enabled","checked","focused","expanded","selected"],"default":"visible"}}),json!(["reference"]),true));
        #[cfg(windows)]
        t.push(tool("agent_wait","Wait for a Windows window, text, element state, menu or transition within a bounded time, without sending input. For window conditions use title or a recent window_id. Text, element, menu and scoped events require session_id. Window-open events require a title. Events compare observations after the wait begins.",
            json!({
                "condition":{"type":"string","enum":["window","text","element","menu","event"]},
                "title":{"type":"string","maxLength":511},"window_id":{"type":"string","maxLength":34},
                "session_id":{"type":"string","maxLength":64},"text":{"type":"string","maxLength":256},
                "reference":{"type":"string","maxLength":80},"name":{"type":"string","maxLength":256},
                "role":{"type":"string","maxLength":64},"automation_id":{"type":"string","maxLength":256},
                "property":{"type":"string","enum":["exists","visible","enabled","checked","focused","expanded","selected"],"default":"exists"},
                "expected":{"type":"boolean","description":"Window visibility, element state or menu visibility. Use false for disappearance. Defaults to true."},
                "exact":{"type":"boolean","description":"Case-insensitive exact rather than substring match for title, text or name."},
                "count":{"type":"integer","minimum":1,"maximum":200,"description":"Minimum matching UI elements for text mode."},
                "event":{"type":"string","enum":["window_opened","window_closed","window_title_changed","focus_changed","menu_opened","menu_closed"]},
                "timeout_ms":{"type":"integer","minimum":100,"maximum":30000,"default":5000}
            }),json!(["condition"]),true));
        t.push(tool(
            "agent_surfaces",
            "List menus, panels, tooltips and dialogs. Default window scope. Desktop scope requires Unlock and no session_id.",
            json!({"scope":{"type":"string","enum":["window","desktop"],"default":"window"}}), json!([]), true,
        ));
        t.push(tool(
            "agent_window_info",
            "Inspect geometry and visibility of the approved window.",
            json!({}),
            json!([]),
            true,
        ));
        t.push(tool(
            "agent_monitors",
            "List monitor_id, display bounds and work areas. No session needed with desktop access.",
            json!({}),
            json!([]),
            true,
        ));
        t.push(tool("agent_inspect_batch","Run up to three read-only inspections in sequence.",json!({"operations":{"type":"array","items":{"type":"string","enum":["window","monitors","snapshot"]},"minItems":1,"maxItems":3}}),json!(["operations"]),true));
        let mut batch = tool(
            "agent_action_batch",
            "Use sequence for up to 20 ordered tool calls (find, snapshot, action, checks, waits and window operations) in one session. Or use steps for up to five actions and live get/is reads from one fresh snapshot. Each mutation requires a distinct reference. Reads may reuse a reference. Stops on first failure, no rollback or automatic retry. Optional expect and observe_after run after the batch.",
            json!({"steps":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"object","properties":{
                "reference":{"type":"string"},"action":{"type":"string","enum":["invoke","set_value","clear","check","toggle","expand","select","scroll_into_view","scroll","scroll_horizontal","focus","get","is"]},
                "property":{"type":"string","description":"get: text, value, name, title, role, bounds, states, automation_id. is: visible, enabled, checked, focused, expanded, selected."},
                "value":{"type":"string"},"state":{"type":"boolean"},"delta":{"type":"integer","minimum":-600,"maximum":600,"multipleOf":120}},"required":["reference","action"],"additionalProperties":false}}}),
            json!(["steps"]),
            false,
        );
        #[cfg(windows)]
        {
            batch["inputSchema"]["properties"]["sequence"] = crate::agent_sequence::schema();
            batch["inputSchema"]["required"] = json!([]);
            batch["inputSchema"]["oneOf"] =
                json!([{"required":["steps"]},{"required":["sequence"]}]);
        }
        batch["annotations"]["destructiveHint"] = json!(true);
        batch["annotations"]["openWorldHint"] = json!(true);
        t.push(batch);
        let mut action = tool(
            "agent_action",
            "Background-first action in the locally approved window. click prefers UIA Invoke, Toggle or Selection on supported controls; virtual_click uses Invoke, scroll/scroll_horizontal and wheel use UIA scroll patterns, type_text uses native Edit selection or an empty writable value. Unsupported semantic actions fail without foreground approval. Fresh reference required.",
            json!({"reference":{"type":"string"},"action":{"type":"string","enum":["invoke","virtual_click","click","click_at","set_value","clear","check","toggle","expand","select","scroll_into_view","scroll","scroll_horizontal","wheel","type_text"]},"value":{"type":"string"},"state":{"type":"boolean"},"delta":{"type":"integer","minimum":-600,"maximum":600,"multipleOf":120}}),
            json!(["reference", "action"]),
            false,
        );
        action["inputSchema"]["properties"]["x"] = json!({"type":"integer","description":"click_at: window-relative x; reference is snapshot id"});
        action["inputSchema"]["properties"]["y"] =
            json!({"type":"integer","description":"click_at: window-relative y"});
        action["annotations"]["destructiveHint"] = json!(true);
        action["annotations"]["openWorldHint"] = json!(true);
        {
            action["inputSchema"]["properties"]["action"]["enum"] = json!([
                "invoke",
                "virtual_click",
                "set_value",
                "clear",
                "check",
                "toggle",
                "expand",
                "select",
                "scroll_into_view",
                "scroll",
                "scroll_horizontal",
                "click",
                "click_at",
                "point_click",
                "point_double_click",
                "point_right_click",
                "point_hover",
                "point_wheel",
                "double_click",
                "triple_click",
                "right_click",
                "hover",
                "drag_to",
                "drag_to_point",
                "wheel",
                "hotkey",
                "focus",
                "type_text",
                "press_key"
            ]);
            action["inputSchema"]["required"] = json!(["action"]);
            action["inputSchema"]["properties"]["scope"] = json!({"type":"string","enum":["window","desktop"],"default":"window","description":"Window requires reference. Explicit desktop scope requires Full or Unlock and screen coordinates, no session_id, reference or feedback. Cross-window drag requires Unlock. Supports point_* and drag_to with from_x/from_y."});
            for name in ["from_x", "from_y"] {
                action["inputSchema"]["properties"][name] = json!({"type":"integer","description":"Desktop drag_to start. End is x,y. Requires global pointer and drag."});
            }
            action["inputSchema"]["properties"]["destination"] = json!({"type":"string","description":"drag_to: supply either a destination reference from the same snapshot or x and y"});
            action["inputSchema"]["properties"]["x"] = json!({"type":"integer","description":"x for click_at/point_* (snapshot id), drag_to (element reference) or desktop icon drag_to_point (always screen)"});
            action["inputSchema"]["properties"]["y"] =
                json!({"type":"integer","description":"y paired with x"});
            action["inputSchema"]["properties"]["coordinate_space"] = json!({"type":"string","enum":["window","screen"],"default":"window","description":"click_at, point_* and drag_to only. In window scope, screen coordinates must hit the observed window. Desktop scope always requires screen."});
            action["inputSchema"]["properties"]["delta"] =
                json!({"type":"integer","minimum":-600,"maximum":600,"multipleOf":120});
            let mut window = tool(
                "agent_window_action",
                "Change the approved window and verify the result from Windows. Supports set_bounds (move and resize in one request) and optional headed:false for a subset of operations with no requested activation. Explicit window_id selects an already opened, authorized session. Closing a window directly requires Unlock; for an owned application use agent_app. Never retry a dispatched but unverified operation blindly.",
                json!({
                    "operation":{"type":"string","enum":["focus","minimize","maximize","restore","move","drag_window","resize","set_bounds","close"]},
                    "x":{"type":"integer","minimum":-32768,"maximum":32767},
                    "y":{"type":"integer","minimum":-32768,"maximum":32767},
                    "width":{"type":"integer","minimum":100,"maximum":4096},
                    "height":{"type":"integer","minimum":100,"maximum":4096},
                    "window_id":{"type":"string","minLength":34,"maxLength":34,"description":"Recent opaque ID of an already approved window; omit session_id when using this."},
                    "headed":{"type":"boolean","default":true,"description":"Set false to refuse operations that may take focus. Local window-control permission is still required."},
                    "verify_ms":{"type":"integer","minimum":100,"maximum":1500,"default":650}
                }),
                json!(["operation"]),
                false,
            );
            window["annotations"]["destructiveHint"] = json!(true);
            window["annotations"]["openWorldHint"] = json!(true);
            t.push(window);
            action["description"] = json!(
                "Use invoke or virtual_click for UIA buttons. click, wheel and type_text prefer semantic routes. focus uses UIA without clicking. Focus, drag and keys require approved foreground input. drag_to_point only moves a desktop icon to empty space. Keys require a focused target. See value for supported keys. Optional expect checks the result before observe_after returns fresh observations. Never repeat an unverified delivery blindly."
            );
            action["inputSchema"]["properties"]["value"] = json!({"type":"string","description":"Text or key. press_key: Enter, Tab, Escape, Backspace, Delete, Space, PageUp, PageDown, arrows, Home, End, F2, F3. hotkey: Ctrl+A/Z/Y/F/S/H/B/I/U, Ctrl+Left/Right/Home/End, Shift+Tab/arrows/Home/End/PageUp/PageDown. In Unlock, use Ctrl/Shift/Alt chords and F1-F24, letters, digits and navigation keys in an authorized foreground window. Windows system shortcuts are excluded."});
        }
        {
            let mut read = tool(
                "agent_clipboard_read",
                "Read shared clipboard text or return a PNG image block. Requires Unlock and an approved foreground window.",
                json!({"format":{"type":"string","enum":["text","image"],"default":"text"}}),
                json!([]),
                true,
            );
            read["annotations"]["openWorldHint"] = json!(true);
            t.push(read);
            let mut write = tool(
                "agent_clipboard_write",
                "Replace the clipboard with text (16 KiB) or format=image and base64 PNG data (1 MiB decoded). Requires Unlock and an approved foreground window.",
                json!({"format":{"type":"string","enum":["text","image"],"default":"text"},
                    "text":{"type":"string","maxLength":16384},"data":{"type":"string","maxLength":1398104}}),
                json!([]),
                false,
            );
            write["annotations"]["destructiveHint"] = json!(true);
            write["annotations"]["openWorldHint"] = json!(true);
            t.push(write);
            let mut clear = tool(
                "agent_clipboard_clear",
                "Empty all current Windows clipboard formats. Requires Unlock and the approved foreground window. Does not erase Windows clipboard history.",
                json!({}),
                json!([]),
                false,
            );
            clear["annotations"]["destructiveHint"] = json!(true);
            clear["annotations"]["openWorldHint"] = json!(true);
            t.push(clear);
        }
        t.push(action);
        {
            t.push(tool("agent_screenshot","Capture an approved window or a monitor. For display capture in Full or Unlock, omit session_id.",json!({"monitor_id":{"type":"string","description":"Current ID from agent_monitors. Captures the entire visible monitor."},"publish":{"type":"boolean","description":"Also persist screenshot as an artifact"}}),json!([]),true));
            t.push(tool(
                "agent_ocr",
                "Recognize visible text on-device in one locally approved window, without saving or returning its image. Requires Full/Unlock and an explicit screenshot-authorized session_id. The OCR result is returned to the requesting MCP client and may contain sensitive visible text. Use UI Automation first when it exposes the required text.",
                json!({
                    "region":{"type":"object","description":"Optional crop in captured window pixels, relative to the top-left; defaults to the whole window.","properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},"required":["x","y","width","height"],"additionalProperties":false},
                    "language":{"type":"string","description":"Optional BCP-47 recognition language such as en-US or ru-RU; defaults to an installed user-profile language."}
                }),
                json!(["session_id"]),
                true,
            ));
        }
    }
    #[cfg(windows)]
    {
        t.push(tool("agent_desktop_bindings","Read locally configured Explorer virtual desktop bindings. Reserve a bound desktop through agent_desktop_manage before launching.",json!({}),json!([]),true));
        t.push(tool("agent_desktop_manage","Manage Agent Desktop control: status reports the bound pool; start requires an explicit free desktop_number (2 or later); stop requires lease_id and releases the HUD/reservation without closing shared Explorer resource sessions. Before finishing a work step, stop the control lease. For the next work step, inspect status and start a NEW lease explicitly. Browser, owned applications and terminals retain their own session permissions and do not restart the HUD. Take fresh observations after stop. Optional room_key and task_id must be provided together for task-linked control; independently task-scoped resources still expire when their task ends. No default expiry. Legacy create/list and private Win32 or typed leases retain their original resource teardown behavior.",json!({"operation":{"type":"string","enum":["status","start","stop","create","list"]},"kind":{"type":"string","enum":["shared","application","browser"],"default":"shared"},"room_key":{"type":"string","minLength":64,"maxLength":64},"task_id":{"type":"string"},"lease_id":{"type":"string"},"retention_seconds":{"type":"integer","minimum":60,"maximum":3600},"desktop_id":{"type":"string","description":"Legacy create: locally bound secondary Explorer desktop GUID (optional)"},"desktop_number":{"type":"integer","minimum":2,"description":"Required for start; choose a free bound desktop from status"}}),json!(["operation"]),false));
    }
}
