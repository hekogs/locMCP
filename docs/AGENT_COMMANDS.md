# locMCP command reference

On `/mcp`, `tools/list` lists all 128 Windows MCP tools and their exact argument schemas. Check `policy_status.available_tools` for what the current connection can use, then call the tool through `tools/call`. Some calls also require an authorized window, browser, or other resource session.

## Command catalog

### Access and registries

| Tool | What it does |
| --- | --- |
| `task_manage` | Manage persistent task rooms, tasks, steps, checkpoints and reviews. Keep room capabilities private. Resume records state; it does not run commands. |
| `artifact_manage` | Publish immutable workspace files, inspect or retrieve them in chunks, or remove published copies. Local download links expire; remote clients can use authenticated chunk reads. |
| `policy_status` | Read server version, tool catalog fingerprint, process permissions, workspace, active mode and grants. Tool discovery is stable; permissions are checked at execution. |
| `skill_manage` | List, read or locate Markdown skill packages; in Write or higher, manage workspace versions and activation. Installing a package does not execute it. |

### Workspace files

| Tool | What it does |
| --- | --- |
| `workspace_list` | List workspace entries. |
| `workspace_read` | Read a UTF-8 workspace file; result also includes a single-use observation_id for mutation. |
| `workspace_observe` | Observe a regular file up to 64 MiB (including binary) without returning contents. Pass observation_id to the next edit/write/move in scoped modes. |
| `workspace_info` | Read file or directory metadata: size, timestamps and read-only flag. Does not return contents. |
| `workspace_search` | Search workspace entry names or UTF-8 file contents by literal text or regex. Check truncation and skipped entries. |
| `workspace_write` | Create, replace or append UTF-8 text. Creates never overwrite; existing-file writes check the exact prior contents. |
| `workspace_mkdir` | Create one new workspace-relative directory; parent must already exist. Never replaces existing entries. |
| `workspace_move` | Move or rename one regular file inside the workspace. Destination parent must exist; never overwrite or move directories. Read or search the source first. |
| `workspace_create` | Create a new UTF-8 workspace file; never overwrite. |
| `workspace_edit` | Replace exact UTF-8 text. scope=file checks the entire file (default). scope=fragment requires exactly one nonempty literal match. Preserve line endings. Read again after conflicts. |

### Terminal

| Tool | What it does |
| --- | --- |
| `terminal_start` | Start an owned PowerShell or CMD process in Full or Unlock. Arbitrary commands run with current Windows user rights, can access outside workspace, and are not sandboxed. Use cwd to select the initial directory. |
| `terminal_elevated_start` | Request one visible elevated PowerShell command through Windows UAC in Unlock. The resulting process is not managed like an ordinary terminal session. |
| `terminal_elevated_status` | Check the state of an elevated local process. |
| `terminal_list` | List owned terminal process sessions. |
| `terminal_read` | Read a bounded slice of merged stdout/stderr and process exit state. Absolute byte offsets: start_offset is oldest retained byte; gap=true indicates dropped older output. Use next_offset for subsequent reads. |
| `terminal_input` | Queue text to the owned process stdin. |
| `terminal_interact` | Queue stdin once and wait for fresh output or a literal prompt. Returns at most 16 KiB. Continue with terminal_read at next_offset. Timeout never cancels queued input. Never resend automatically. |
| `terminal_resize` | Resize an owned ConPTY session. |
| `terminal_eof` | Close stdin of an owned process, after queued input is delivered. |
| `terminal_stop` | Terminate the owned process tree. |
| `terminal_close` | Close an owned session and release its resources. |
| `terminal_run` | Run a predefined PowerShell diagnostic in the workspace. Arbitrary scripts are not enabled. |

### Browser

| Tool | What it does |
| --- | --- |
| `browser_session` | Start/stop dedicated Chromium in headless mode or headed on a private desktop; manage up to eight pages. No physical desktop input or personal browser attachment. |
| `browser_pages` | List owned tabs, including popups; label a tab or explicitly activate one. |
| `browser_navigate` | Navigate an owned page to an HTTP(S) URL. |
| `browser_viewport` | Set viewport dimensions for all owned pages in a browser session. |
| `browser_wait` | Wait without input for a URL, text, document readiness, or element state. Supports nested all/any. An old selector wait still checks attachment. |
| `browser_history` | Navigate back, forward or reload the current owned page. |
| `browser_download` | Save one file to a new workspace-relative path, or arm, finish or cancel a one-file download. The export limit is 1 MiB. |
| `browser_upload_preview` | Preview policy-approved workspace files and the destination before a one-time browser upload. |
| `browser_diagnostics` | Inspect bounded console and network events. Detailed sessions include console counts and request origin/method; no console values, full URLs, headers or bodies. |
| `browser_dialog` | Inspect or explicitly accept/dismiss an observed JavaScript dialog. |
| `browser_frames` | List owned page frames and paths, including verified cross-origin targets. |
| `browser_snapshot` | Read accessibility snapshot with fresh references; optional compact or differential view. |
| `browser_find` | Find by role/name, label, text, CSS or testid. Ambiguous results do not choose a target. |
| `browser_get` | Read a safe property from a unique locator or fresh reference. |
| `browser_is` | Read the requested live state of a unique element. |
| `browser_read_text` | Read bounded visible article or main content without menus or form values. |
| `browser_action` | Act on an owned page via CDP; requires a fresh observation. File inputs support only explicit workspace-relative uploads (1 MiB per file); no password fields or arbitrary JavaScript. |
| `browser_action_batch` | Run up to 20 steps in one observed document. Stops on failure, a dialog or a document change; read the completed count before continuing. |
| `browser_screenshot` | Capture viewport, region, an observed element or an annotated image. Compare to one in-memory baseline. |

### Windows desktop and applications

| Tool | What it does |
| --- | --- |
| `agent_app` | Start or inspect an approved app, request a graceful close, or stop an owned process tree. Closing an external app by PID and window ID requires Unlock. |
| `agent_apps` | Group visible desktop windows by process. Returns PID, executable basename when accessible and opaque window IDs for agent_open. |
| `agent_surface_open` | Open or focus a Windows panel using a fixed shortcut. Unlock only. |
| `agent_windows` | List visible Windows applications with title, class and an opaque endpoint-local window_id. IDs expire after 60 seconds without refresh or when access is revoked. Full/Unlock required; do not target security or consent dialogs. |
| `agent_open` | Open a window session. Supply exactly one of window_id from agent_windows (preferred, supports identical titles) or an exact unique title. Full/Unlock mode is the local authorization; screenshots and window input are available. This is not a security sandbox. |
| `agent_close` | Release an agent window session without closing the application. |
| `agent_cursor` | Check or temporarily change the visual cursor overlay. It starts enabled in Full and Unlock; overrides reset on mode change or stop. |
| `agent_session` | Start a shared activity history for this endpoint. Pass agent_session_id on related calls, alongside required resource session_id. Stop seals the history without closing resources. Cleanup deletes stopped histories only, optionally by ID. Full/Unlock. All callers of the endpoint share this registry. |
| `agent_trace` | Read outcome metadata for a window or shared activity session. Shared traces can be exported without raw arguments or results. |
| `agent_sessions` | List locally approved window sessions and capabilities. Shared local MCP credential; not separate chat security boundaries. |
| `agent_snapshot` | Inspect the approved Windows UI Automation tree. Returns short-lived element references, roles, names, automation IDs, bounds and available actions. Protected controls are omitted. |
| `agent_find` | Search the approved Windows UI by role (e.g. button, textfield, checkbox), accessible name or exact Automation ID. The legacy query remains a case-insensitive name substring. Supply at least one filter; all supplied filters must match. |
| `agent_get` | Read a live property of a fresh element reference from agent_snapshot or agent_find. Values are limited to supported non-protected UIA value controls. |
| `agent_is` | Check one live element state from a fresh reference. Unsupported or indeterminate states return null, not false. |
| `agent_wait` | Wait for a window, text, element state, menu or event without sending input. Window checks use a title or ID; scoped UI checks need a session. |
| `agent_surfaces` | List menus, panels, tooltips and dialogs in an approved window. Desktop-wide discovery requires Unlock. |
| `agent_window_info` | Inspect geometry and visibility of the approved window. |
| `agent_monitors` | List monitor_id, display bounds and work areas. No session needed with desktop access. |
| `agent_inspect_batch` | Run up to three read-only inspections in sequence. |
| `agent_action_batch` | Run up to 20 ordered window calls or up to five mixed action/read steps in one window. Stops on failure without rollback; inspect completed steps before continuing. |
| `agent_action` | Act on a fresh reference in an approved window. Desktop-scope mouse input is available in Full and Unlock; cross-window drag and extended window shortcuts require Unlock. |
| `agent_window_action` | Move, resize, focus or change the state of an approved window and verify the result. Direct close requires Unlock; use `agent_app` to close an owned app. |
| `agent_clipboard_read` | Read clipboard text or get a PNG image. Unlock only, with an approved foreground window. |
| `agent_clipboard_write` | Replace the clipboard with text or a PNG. Unlock only, with an approved foreground window. |
| `agent_clipboard_clear` | Clear current clipboard formats, not Windows clipboard history. Unlock only, with an approved foreground window. |
| `agent_screenshot` | Capture an approved window, or a whole monitor in Full or Unlock. Supply `session_id` or `monitor_id`, not both. |
| `agent_ocr` | Recognize visible text locally in a screenshot-authorized window without returning its image. Prefer UI Automation when it exposes the text. |
| `agent_desktop_bindings` | Read locally configured Explorer virtual desktop bindings. Reserve a bound desktop through agent_desktop_manage before launching. |
| `agent_desktop_manage` | Inspect the bound desktop pool, start control on a free secondary desktop and stop an explicit lease. Stopping shared Explorer control does not close its applications. |

## Windows and workspace workflows

- **Windows:** `agent_windows` → `agent_open` with a fresh `window_id` → `agent_snapshot` or `agent_find` → `agent_action`. Use fresh references after changes. Use `agent_wait`, `expect`, or `observe_after` to verify the result. If delivery is uncertain, inspect before retrying. A batch can stop after partially completing; it does not roll back.
- **Workspace:** Read or observe the file before modifying it. For a fragment edit, pass the exact original text and its observation ID; the fragment must occur exactly once.
- **Terminal:** Use `terminal_interact` to send input once and wait for new output or a prompt. A timeout does not cancel queued input. Continue with `terminal_read` at `next_offset` instead of resending.
- **Traces and skill packages:** Tag related calls with an `agent_session_id` to collect trace metadata; use `artifact_manage` to read exported traces. Use `skill_manage` to list or manage Markdown packages; packages are not executed.

### Desktop permissions and explicit scope

Desktop permissions follow the locally confirmed mode. **Read and Write:** no desktop access.

| Capability | Full | Unlock |
| --- | --- | --- |
| Visible cursor by default, whole-monitor capture, global mouse | On | On |
| Clipboard in an approved foreground window; open and discover Windows panels; extended shortcuts in an approved foreground window; cross-window drag; graceful external app close | Off | On |

Desktop mouse calls use `scope: "desktop"` and screen coordinates without a window reference. Global input can affect other apps and the physical pointer. Extended window shortcuts do not accept the Windows key or known system-wide combinations. Use `Settings → Agent desktops → Bind` to bind an existing secondary desktop; binding does not change the access mode.

## Browser workflows

- Start a dedicated browser through `browser_session`. Use `browser_pages` or `browser_frames` to pick a target, then obtain a fresh `browser_snapshot` or `browser_find` observation. This does not attach to a personal browser.
- Use `browser_action` or `browser_action_batch`; verify the result and refresh references after navigation. Use `browser_wait` to observe without sending input.
- Preview uploads with `browser_upload_preview` before `set_files`; use `browser_download` to save to a new workspace path. Inspect dialogs before accepting or dismissing them.

See [Architecture](ARCHITECTURE.md), [Tunnel setup](TUNNEL.md), and [Testing](TESTING.md) for details outside this reference.

## Windows tools added in 0.1.7

Pass the client-visible list of names as `client_tools` to `policy_status` to compare it with the server catalog. This diagnostic cannot refresh a cached client schema. Check mode permissions separately.

### Vision

| Command | Arguments (required in bold) | Behavior |
| --- | --- | --- |
| `agent_screen_diff` | **session_id**, reset | Compare approved window to previous frame. First call records baseline. Returns changed crop. |
| `agent_zoom` | **session_id**, **x**, **y**, **width**, **height**, scale | Magnify an approved window region 1–6x. |
| `agent_visual_find` | **session_id**, **template**, tolerance | Find a workspace PNG template inside an approved window. Returns window pixel coordinates. Pixel tolerance 0–40 per RGB channel. Match at original size. |
| `agent_visual_wait` | **session_id**, **template**, tolerance, absent, timeout_ms | Wait for a workspace PNG to appear or disappear. Pixel tolerance 0–40 per RGB channel. Match at original size. |
| `agent_screen_annotate` | **session_id** | Number interactive controls on a fresh window capture and return references. |
| `agent_color_picker` | **session_id**, **x**, **y**, width, height | Mean pixel color in a window region, default one pixel. |

### Window actions

| Command | Arguments (required in bold) | Behavior |
| --- | --- | --- |
| `agent_step` | **session_id**, input, sequence, expect, observe_after | Run one agent_action or a mixed sequence with optional expect and observe_after (default tree). |
| `agent_smart_click` | **session_id**, selector, template, tolerance, x, y | Click one unique UIA selector, PNG template match or explicit window point. No blind retries. |
| `agent_window_layout` | **session_ids**, layout | Arrange 1–8 approved windows in columns, rows or grid on primary display. Supply session_ids. |
| `agent_focus_guard` | **session_id**, input | Inspect foreground state. Optional input runs only if the approved window is foreground. |
| `agent_file_dialog` | **session_id**, **path**, confirm | Set a standard English/Russian file dialog filename. Optional confirm invokes Open or Save. Unlock only. |
| `agent_open_folder` | **path**, select_file | Open an existing directory in Explorer or select a file. Workspace only unless Unlock. |
| `agent_screenshot_save` | **session_id**, **path** | Save an approved window as a new PNG on disk. Never overwrites. |

### Windows audio

| Command | Arguments (required in bold) | Behavior |
| --- | --- | --- |
| `audio_devices` | None | List active playback and recording endpoints. |
| `audio_sessions` | None | List audio sessions on playback endpoints. |
| `audio_volume` | endpoint_id, session_key, volume, mute | Read or change endpoint or playback session volume (percent) and mute. Specify endpoint_id or use default output. Changes require Unlock. |
| `audio_monitor` | endpoint_id, duration_ms | Measure peak levels on an audio endpoint. No samples stored. Microphone requires Unlock and local approval. |
| `audio_capture` | **path**, seconds, endpoint_id | Record system playback to a new WAV for 1–10 seconds with visible local approval. Unlock only. |
| `audio_route` | **pid**, endpoint_id | Select a playback endpoint for one app via the Windows volume mixer. Requires a unique matching app and endpoint. Unlock only. |

### Project tools

| Command | Arguments (required in bold) | Behavior |
| --- | --- | --- |
| `workspace_tree` | path, depth, exclude | List relative project tree, omit build, VCS and dependency directories. |
| `workspace_patch` | **edits**, apply | Validate up to 20 whole-text replacements. edits require path, expected, text and observation_id. Preview unless apply=true. |
| `workspace_diff` | **path**, text, checkpoint_id | Compare workspace text to proposed text or a checkpoint. Returns changed lines. |
| `workspace_checkpoint` | **paths** | Save up to 20 UTF-8 files in memory until disconnect. Returns checkpoint_id. |
| `workspace_restore` | **checkpoint_id**, **files**, apply | Preview or restore selected checkpoint files. files contain path and observation_id. Existing files only. |
| `workspace_archive` | **operation**, **path**, paths, destination | Create ZIP of listed relative files or extract a ZIP to a new folder. No overwrite, links or traversal. |
| `workspace_hash` | **path**, sha256 | Calculate SHA-256 for a regular file up to 64 MiB and optionally verify expected digest. |
| `project_diagnostics` | **text** | Parse submitted Cargo JSON lines, MSBuild, test and compiler output into diagnostics. |
| `process_monitor` | **pid**, duration_ms | Sample CPU, working set, and available GPU counters for one PID. |

### Automation

| Command | Arguments (required in bold) | Behavior |
| --- | --- | --- |
| `agent_watch` | **conditions**, match, timeout_ms | Wait until any/all conditions: exists, changed (path, sha256), exited (pid), screen_changed or stable (session_id). |
| `agent_macro` | **operation**, name, session_id, sequence | Save, list, run or remove session-local reusable agent_action_batch sequences. Run needs explicit session_id. |
| `agent_interrupt` | **operation** | Arm, inspect, resume or disarm pause-on-input protection for desktop actions. No keystroke contents collected. Windows can also count synthetic input. |

### Usage notes

- Use a new observation before editing. Preview patches and restores before setting `apply`. Checkpoints live in server memory. Keep permanent backups for important files.
- For template matching, use a PNG at the same pixel scale as the approved window. The difference tool returns one rectangle enclosing the changes.
- Macros are temporary. Recheck the target window after UI changes. Pause-on-input checks the Windows last-input timestamp between actions. Injected input may pause a sequence too.
- For session volume, include the playback endpoint ID and the session identifier. Output routing depends on a uniquely identifiable application and output in the Windows mixer. English and Russian labels are supported.
- Playback capture requires local confirmation. Microphone level measurement also requires local confirmation and does not record audio.


## Timed foreground input in 0.1.9

These tools are available on `/mcp` and `/mcp/desktop`. They require Unlock, desktop control and an active `agent_open` session with foreground input. Verify the window with `agent_window_info` first. The commands use the shared Windows keyboard and mouse. They never bring a window to the front automatically.

| Tool | Arguments in addition to session_id | Behavior |
| --- | --- | --- |
| `agent_key_hold` | `key`, `duration_ms` | Press one physical key, hold it for 1–5000 ms, then release it. |
| `agent_mouse_relative` | `dx` and/or `dy`, optional `duration_ms` | Move by signed relative counts, each axis from −4096 to 4096. Positive values move right or down. At least one axis must be nonzero. Default duration is 16 ms. |
| `agent_input_sequence` | `steps` | Schedule 1–64 steps for up to 10 seconds total. Each step takes 1–5000 ms and may hold up to four keys while moving the mouse. |

Use A–Z and 0–9 for physical US keyboard positions, or `Space`, `Shift`, `Left`, `Right`, `Up`, `Down`. Each step lists all keys to hold. A key present in two consecutive steps stays down. Omitted keys are released at the boundary. A step with only a duration waits with no keys held.

For example, these arguments for `agent_input_sequence` hold W for 800 ms and turn right during the final 300 ms.

```json
{
  "session_id": "<approved window session ID>",
  "steps": [
    { "keys": ["W"], "duration_ms": 500 },
    { "keys": ["W"], "dx": 90, "duration_ms": 300 }
  ]
}
```

The server validates the complete plan before sending events. It checks the target and input state at short intervals. Focus loss, user mouse movement, another active key, revocation or cancellation interrupts the sequence. locMCP attempts to release its own keys on every exit. Use a fresh observation after an interruption. Never blindly replay a partial sequence.

The response includes `steps`, `duration_ms`, `elapsed_ms`, `events_sent` and `released`. Timings are approximate. Windows and application settings determine actual movement. Successful injection alone does not confirm an in-app effect.

### Mouse controls and observation

Use the same approved `session_id` for each call. The following input tools require Unlock.

| Tool | Additional arguments and behavior |
| --- | --- |
| `agent_mouse_hold` | Hold `button` (left, right or middle) for `duration_ms`. |
| `agent_mouse_drag_relative` | Hold `button` while moving by `dx`, `dy` over `duration_ms`. Requires drag permission. |
| `agent_mouse_path` | Supply 1–64 relative `points`, each with dx, dy and duration_ms. |
| `agent_input_state` | Inspect movement keys, mouse buttons and sequence activity. |
| `agent_input_cancel` | Request cancellation from a concurrent call on the same session. |
| `agent_input_test` | Check readiness without input. With explicit `probe: true`, send a small rightward movement and compare window frames. Animation can cause false positives. |

For `agent_input_sequence`, specify the full set of held buttons at each step. A wheel delta of 120 is one positive notch. A screenshot is taken at the step boundary before new presses. Up to eight step screenshots can be requested.

```json
{
  "session_id": "<approved window session ID>",
  "steps": [
    {"keys":["W"],"buttons":["right"],"dx":30,"duration_ms":300,"screenshot":true},
    {"wheel":-120,"duration_ms":200}
  ],
  "stop_when":{"condition":"changed","percent":20},
  "verify":{"condition":"changed","percent":5},
  "settle_ms":200
}
```

Both optional conditions compare the window with its initial frame. Use changed for at least the given percentage or unchanged for less. The server samples during execution and at step boundaries, then checks verify after release and a settling delay (default 150 ms, maximum 2000). Inspect `stopped_early` and `verified` separately. Visual checks and screenshots require capture permission.

For capture alone, call `agent_frame_sequence` with session_id, count (2–8) and interval_ms (50–5000). The requested span must fit within 10 seconds. The response includes ordered PNGs (12 MiB combined limit) and actual capture timings. Slow captures may increase the interval.

## Windows guidance in 0.1.8

| Tool | Arguments | Purpose |
| --- | --- | --- |
| agent_note | text, optional ttl_seconds | Show one plain-text hint (1–120 characters) on the active desktop. The default is 10 seconds, with a range of 2–60. A new hint replaces the old one. |
| agent_overlay_clear | none | Remove the current hint immediately. Safe when no hint is visible. |

Both tools require Full or Unlock. Clear the hint when its step ends, even on failure. Avoid private information. The hint expires locally even if the client disconnects. The Activity HUD toggle controls only operation labels.

Physical mouse motion suspends shared-pointer actions for 1.2 seconds after the most recent movement. On USER_MOUSE_ACTIVE, let the user finish and observe again. Never replay a partial drag automatically. Background actions can continue. This protection is independent of the optional agent_interrupt guard, which can also react to keyboard and synthetic input.

### Activity captions

Any top-level Windows tool call can include the following optional arguments. The server removes them before dispatch. A hint uses its own lifetime. `agent_note` and `agent_overlay_clear` do not start an activity panel.

```json
{
  "name": "workspace_metadata",
  "arguments": {
    "path": "Cargo.toml",
    "activity_label": "Checking project settings",
    "activity_progress": { "current": 3, "total": 5, "label": "Build preparation" }
  }
}
```

Use a short, public description in the user's language, up to 96 characters. Never include credentials, private paths, commands or file contents. The server falls back to local captions for invalid labels. Supply progress only for known steps, with 1 ≤ current ≤ total ≤ 1,000,000 and an optional public phase of up to 48 characters. Progress comes from the caller. A background terminal process can outlive its launch call. Send the current step with subsequent calls.

### Tool discovery

| Tool | Arguments | Result |
| --- | --- | --- |
| tool_catalog | optional category | Grouped server inventory. `listed` reflects the endpoint and `allowed` reflects current grants. |
| tool_search | query, optional category | Search names, descriptions, argument names and common Russian terms. |
| tool_inspect | name | Exact schema, annotations, status and argument template. Replace placeholders before calling. |
| connector_diagnostics | optional client_tools, catalog_sha256 | Compare the reported names with this endpoint. The optional fingerprint covers the full catalog. No client list means no comparison. |

Use `/mcp` for the full catalog. Smaller endpoints use `/mcp/files`, `/mcp/terminal`, `/mcp/browser`, `/mcp/desktop`, `/mcp/vision`, `/mcp/audio` and `/mcp/project`. Each includes discovery and `policy_status`. Keep the same authentication and ensure the tunnel forwards the path. Re-import the client schema after changing the server or endpoint. A lookup cannot register tools in the client or grant permission. Each endpoint rejects calls outside its advertised set.

### Workspace operations in 0.1.8

These seven tools use relative workspace paths even in Unlock. Existing path, link and sensitive-file checks apply. Use `.` for the root in directory comparisons or duplicate searches.

| Tool | Arguments | Behavior |
| --- | --- | --- |
| workspace_metadata | path | Timestamps, size, read-only flag, encoding estimate and newline counts for recognized text up to 64 MiB. |
| workspace_compare | left, right | Compare directories by relative path and SHA-256. Missing items have a null side. |
| workspace_find_duplicates | path | Group identical files by size and SHA-256. No deletion. |
| workspace_copy | source, destination | Copy a file or directory to a new path with an existing parent. Never overwrite. |
| workspace_replace_all | files, find, replace, optional apply | Preview literal case-sensitive UTF-8 replacements. Each file has a path. Text limit 1 MiB per file and 8 MiB across original and edited content. |
| workspace_sync | files, optional apply | Each item has a source and destination. Create or update selected files only. No deletion. |
| workspace_delete | path, observation_id, confirm | Use a fresh workspace_observe ID and confirm=true for a single regular file on a fixed local drive. The user must also confirm locally within 60 seconds. |

The last four tools require Write, Full or Unlock. Preview replacements or sync with up to 20 files. Review the response and resubmit its `apply_args` to the same tool. It includes single-use observations for existing targets and source hashes for sync. Refresh the preview after any conflict. Tree operations accept at most 500 entries below each root. Tree and sync requests read up to 64 MiB in total. Copy and sync can stop after partial progress. Inspect affected paths before retrying.
