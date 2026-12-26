# locMCP 0.1.10 on Windows

The Rust core owns workspaces, endpoints and agent sessions. The GPUI application selects the active endpoint, mode and workspace. The server runs independently of the GPUI application.

## Discovery and execution

The default Windows `tools/list` response contains 128 entries. Its names, descriptions, schemas, annotations and order remain constant across mode and permission changes. Initialization advertises `listChanged: false`. Each response carries the caller's JSON-RPC id.

- `src/server.rs` owns shared state, startup, local approvals, revocation and shutdown.
- `src/server/catalog.rs` constructs the process-wide catalog and serialized result lazily. The catalog fingerprint covers the ordered array of tools.
- `policy_status.available_tools` is computed for the current connection. The Grants filter uses current mode and permission flags. Status also incorporates registry operations and connection-specific restrictions.
- `src/server/router.rs` handles HTTP, JSON-RPC, audit metadata and dispatch. The handlers under `src/server/router/` check mode, grants, session identity and other operation-specific conditions at execution. Discovery grants no access.
- `src/server/artifacts.rs` handles download links, screenshot publication and trace export.

- `src/server/discovery.rs` derives seven smaller endpoint catalogs from the same definitions. Endpoint filtering applies to listing and execution. Every call still requires normal authentication and grants. The server can compare an explicit client list but cannot inspect or refresh a remote connector's cache.
- `src/activity_hud.rs` shows the latest active call and holds its caption for three seconds when all calls finish. Caller-provided captions and step counts are public display data. The router strips them before tool execution.
- `src/server/router/extra/bulk.rs` handles bounded workspace operations. Replacement and sync previews produce arguments tied to observed versions of existing files.

- `src/server/router/extra/timed.rs` validates bounded foreground input plans. The worker holds the desktop coordinator across steps, uses monotonic deadlines and checks focus, input activity and revocation. `src/physical_input.rs` tracks injected key-down events and handles cleanup.

## Modes and lifetime

| Mode | Operations |
| --- | --- |
| Read | Workspace listing, metadata, observations, search and reads. Registry operations enforce their own read requirements. |
| Write | Adds guarded workspace changes and registry mutations. |
| Full | Adds command execution, browser and desktop operations under the applicable permissions. Native workspace file tools remain scoped to the selected root. |
| Unlock | Also permits ordinary absolute local drive paths for native file tools, dedicated elevation requests and visible consoles under their respective conditions. |

Ordinary PowerShell and CMD sessions in Full and Unlock run with the Windows user's rights. The initial working directory does not confine commands to the workspace. Browser access is configured locally. Desktop permissions follow the confirmed mode: Full enables whole-monitor capture and global mouse; Unlock additionally enables clipboard, panels, extended window shortcuts, drag between windows and graceful external close. See the [desktop permission matrix](AGENT_COMMANDS.md#desktop-permissions-and-explicit-scope).

The endpoint survives a mode change. Privileged sessions and temporary grants are revoked on actual transitions. Disconnect and window close start the same shutdown flow. Access is revoked before waiting for the tunnel, terminal jobs and workers. Failed shutdown retains pending handles for retry. Operations already dispatched to Windows may have effects after revocation.

## Agent and interface

- `src/agent.rs` binds a Windows UI Automation session to a window and process. Snapshot, actions, pointer, input, keyboard, window management and drag code share this session under `src/agent/`.
- `src/agent_sequence.rs` counts serialized result bytes for each step. Crossing 1,000,000 bytes stops the sequence after executing the step. The response identifies the zero-based step and retains earlier results.
- `src/agent_cursor.rs` owns a reusable GDI surface on the overlay thread. Movement can reuse the idle bitmap. The click animation runs for 480 ms. The overlay hides after 1.5 seconds of inactivity.
- `ui/src/main.rs`, `browser_settings.rs` and `desktop_bindings.rs` render settings and apply changes through the selected server. The main console coordinates the connection lifecycle.

## Retention

- Terminal sessions have a limit of 32 active jobs and 128 tracked records. Completed entries are evicted first. Each terminal defaults to a short private TEMP/TMP path unless `temp_mode=inherit` is selected.
- Task rooms persist per workspace. Pass the room capability with each operation. Reattaching a room or resuming a task does not restart an application. Checkpoints store progress metadata.
- Published artifacts are immutable copies on disk, scoped to the workspace. The limits are 64 MiB per file and 512 MiB total. Retention ranges from 60 to 604800 seconds and defaults to 86400 seconds. Signed loopback links expire within ten minutes or on disconnect. Remote callers can transfer chunks up to 256 KiB via MCP.

## Compatibility

Windows CI checks both locked dependency graphs with Rust 1.99.1. GPUI 0.2.2 pulls in stacksafe 0.1.4 and stacksafe-macro 0.1.4. Their dependency proc-macro-error2 2.0.1 emits a future compatibility warning (E0365). Recheck the Cargo report before changing toolchains. See [testing](TESTING.md) for commands and integration requirements.
