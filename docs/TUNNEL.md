# Secure MCP Tunnel integration

locMCP supervises the official OpenAI Windows tunnel-client as an owned outbound process. The local MCP server remains loopback-only. No inbound firewall rule is required.

## Local setup
1. In Settings > MCP tunnel, enter the tunnel ID and runtime API key for the intended OpenAI organization/workspace, with Tunnels Read + Use. Provisioning a tunnel separately requires the appropriate management permission.
2. Save. The key is encrypted with Windows DPAPI for the current Windows account. The app returns to Home.
3. Use the central button on Home. The local server and the bundled official Windows tunnel client start together; the remote endpoint has its own bearer and starts in Read. No executable selection or manual tunnel startup is required. Without saved credentials, Home still offers local-only server startup.
4. Yellow Ready means the gateway is listening or the tunnel client reports readiness via /readyz. Green Connected confirms that the service has handled a successful authenticated MCP request during this connection. Local requests only confirm the gateway. Requests through the tunnel confirm both indicators. The tunnel needs fresh confirmation after losing readiness. Connected does not guarantee that the next request will succeed. Add/select the tunnel in the appropriate ChatGPT workspace, then verify an authenticated workspace_list or workspace_read call on disposable data.
5. Once you have verified the trusted private connector, use Home > Remote access mode to select Write, Full or Unlock. Each increase requires a local confirmation. Full permits workspace-scoped native file operations and arbitrary PowerShell/CMD commands under the Windows user, plus visible-window control, whole-monitor screenshots, global mouse input and installed application launch. Full is not a sandbox: commands can access files outside the workspace. Unlock extends native file tools to absolute local drive paths and protected paths and enables the dedicated Windows UAC tool. It also enables the clipboard, Windows panels, extended window shortcuts, drag between windows and graceful external app close. Elevated processes may outlive server stop.
6. Disconnect stops both endpoints and terminates the owned tunnel process tree. Never share the API key, local bearer or raw logs.

## Distribution
Cargo stages the pinned official distribution from vendor/tunnel-client/v0.0.23 into tunnel-client/v0.0.23 beside locmcp.exe. Keep the entire adjacent directory when distributing the app, including cloudflared.exe, manifest and licenses. Missing bundle files produce a reinstall message. Old saved custom executable paths are ignored.

## Security and current limits
- API key and local bearer are passed via the child environment only. Config files contain environment references, not plaintext secrets. Explicit per-run config pins the OpenAI endpoint, and runtime health listens on loopback. No inherited arbitrary tunnel/proxy configuration. Warn-level logs are transient; unsafe raw HTTP logging is off.
- Every start begins in Read. A local confirmation can enable Write, Full or Unlock for the entire tunnel. All callers of that tunnel share the same permissions and mode-authorized capabilities; use only a trusted private connector. The original local endpoint stays Read while the tunnel is running. This is endpoint isolation, not per-chat identity. Stop or select Read to revoke control.
- Local and remote servers have separate endpoints, bearer credentials, mode state and process registries. This is not proof of per-chat identity or OS sandboxing.
- Official v0.0.23 Windows amd64 archive matched GitHub release SHA-256. All seven extracted bundle files have pinned SHA-256 checks at build and startup; provenance signature not independently verified. Known dependency findings are tracked upstream; see the [pinned client release](https://github.com/openai/tunnel-client/releases/tag/v0.0.23).
- The real official executable was tested against a local mock control plane and disposable MCP server. It authenticated, forwarded workspace_read, posted the exact result, and returned local readiness. No real cloud credential was used. Live OpenAI connector provisioning and verification remain required and are reserved for the operator's own testing.

References:
- https://developers.openai.com/api/docs/guides/secure-mcp-tunnels
- https://github.com/openai/tunnel-client/releases/tag/v0.0.23
- https://github.com/openai/tunnel-client/blob/master/docs/configuration.md
- https://github.com/openai/tunnel-client/blob/master/docs/protocol.md

## Local Tunnel UI
When the tunnel is running, right-click the locMCP notification-area icon and choose **Open Tunnel UI**. This opens the official v0.0.23 embedded dashboard in the default Windows browser, at http://127.0.0.1:<current health port>/ui. The port is dynamically assigned and read from this run's health.url; no fixed port, credentials in the URL, or additional web server. The menu is disabled while disconnected or stopping. No browser is opened automatically when connecting. The embedded UI supplies its own overview, metrics, auth, Harpoon, system, logs, control-plane, channel and raw status surfaces; available data depend on tunnel capabilities and connection state.
The health/admin listener is loopback-only; remote UI access, Harpoon payload capture and unsafe raw HTTP logging are explicitly disabled. Admin UI is not added as an MCP channel or tool. Native file policy protects locMCP/tunnel-runs in scoped modes. Local diagnostics may still include operational information; do not share diagnostic exports or raw status indiscriminately. Loopback is not an authentication boundary against arbitrary local processes or unsandboxed shell commands. The official dashboard stops with its owned tunnel process; an already open browser tab is not forcibly closed.
