<p align="center">
  <img src="Image/banner_locmcp.png" alt="locMCP - local MCP gateway for Windows." width="100%" />
</p>

<p align="center">
  <a href="https://github.com/hekogs/locMCP/releases/latest"><img src="https://img.shields.io/github/v/release/hekogs/locMCP" alt="Release"></a>
  <a href="https://github.com/hekogs/locMCP/releases"><img src="https://img.shields.io/github/downloads/hekogs/locMCP/total" alt="Downloads"></a>
  <img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-22B8FF" />
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20x64-2563EB" />
  <img alt="MCP tools" src="https://img.shields.io/badge/MCP%20tools-128-2DE0D8" />
</p>

<p align="center"><b>English</b> · <a href="README.ru.md">Русский</a></p>

# locMCP

locMCP is an open-source MCP gateway for Windows, built with Rust and GPUI. It connects ChatGPT to the local Windows environment, providing 128 MCP tools for working with files, the terminal, the browser, and the desktop.

> [!IMPORTANT]
> By default, locMCP operates in **read-only** mode. Extended capabilities require explicit user permission, and access rights are managed directly within the application.

## Preview

<p align="center">
  <img src="Image/cpanel.png" alt="Control Panel" width="430" />
</p>

The locMCP Control Panel allows users to monitor connection status, switch access levels, select a workspace, manage desktop settings, and configure the MCP connection. All essential settings are available directly within the application.

## Quick Start

<p align="center">
  <img src="Image/connect_panel_en.png" alt="locMCP Quick Start" width="100%" />
</p>

**1. Launch locMCP**
- Download the locMCP archive from the latest GitHub release.
- Extract the archive to a convenient folder.
- Run locmcp.exe.
- Select the workspace that the application will be allowed to access.

**2. Create an OpenAI Tunnel**
- Go to [OpenAI Platform — Tunnels](https://platform.openai.com/settings/organization/tunnels).
- Create a new tunnel.
- Save the settings and copy the resulting Tunnel ID.

**3. Create an API Key**
- Go to [OpenAI Platform — API Keys](https://platform.openai.com/settings/organization/api-keys).
- Create a key and save it.

**4. Configure locMCP**
- Open locMCP settings.
- Go to the MCP tunnel configuration section.
- Enter the Tunnel ID and Runtime API Key you obtained earlier.
- Save the settings.
- Return to the home screen and click the central circle to establish the connection.
- Wait for the yellow **Ready** indicator. Once ChatGPT sends a successful MCP request through the tunnel, both the gateway and tunnel indicators turn green (**Connected**).

**5. Create a Plugin in ChatGPT**
- Open the Plugins section in ChatGPT.
- Click “+” → Add custom MCP server.
- Enter the configuration details.
- Confirm plugin creation.
- Check the list of discovered tools.

> [!IMPORTANT]
> locMCP uses Windows DPAPI to protect the Runtime API Key. The local MCP server does not require inbound ports to be opened and starts in Read mode by default.

> [!CAUTION]
> Do not share your API key with third parties or publish it on GitHub.

## Access Profiles

- **Read** - the default mode. Read files, view directory contents and metadata, and search within the selected workspace without modifying data.
- **Write** - extends Read by allowing files to be created, edited, and moved within the workspace. Data freshness is verified before modifications.
- **Full** - adds terminal access, Windows application control, full-monitor screenshots, desktop mouse control, and browser automation.
- **Unlock** - the most extensive access profile, with additional system capabilities subject to Windows permissions. Adds clipboard access, system panels, advanced keyboard shortcuts within the selected window, dragging between windows, and graceful closing of third-party applications. Intended exclusively for trusted connections.

> [!IMPORTANT]
> With every new connection, locMCP returns to Read mode. Increasing the access level requires local user confirmation.
>
> **Full and Unlock modes are not isolated sandboxes and do not override Windows ACL or UAC restrictions.**

## Architecture

<p align="center">
  <img src="Image/arh_loc_en.png" alt="locMCP Architecture" width="100%" />
</p>

```text
ChatGPT / MCP Client
    ↕ OpenAI Secure MCP Tunnel
locMCP Core (Rust)
    ├── MCP Server
    │   ├── Catalog of 128 MCP tools
    │   └── Permission enforcement
    ├── Workspace
    │   └── File operations
    ├── Agent Runtime
    │   ├── Task Rooms
    │   ├── Artifacts
    │   └── Skills
    ├── Terminal Runtime
    ├── Browser Runtime
    ├── Windows Desktop Runtime
    └── Security Audit

locMCP UI (GPUI)
    └── Connection and permission management
```

**locMCP** is divided into two main components: a core written in **Rust** and a graphical interface built with **GPUI**. The **OpenAI Secure MCP Tunnel** provides the connection to the MCP client, while the local **locMCP** core checks the active access profile and any additional permissions before performing operations.

## MCP Tools

The current version of locMCP provides **128 MCP tools**, divided into the following categories:
- Policy & Registries - permission checks and management of tasks, artifacts, and Skills.
- Workspace — read, search, create, edit, move, copy and recycle files. Compare folders, preview replacements, sync selected files, inspect metadata and find duplicates.
- Terminal - terminal session management.
- Browser - browser interaction and browser session management.
- Windows vision and automation — screenshot comparison, template matching, window layouts, event waits and macros.
- Audio — devices, sessions, volume and locally approved system audio recording.
- Development — file checkpoints, ZIP, SHA-256, build diagnostics and process monitoring.
- Windows Computer Use - interaction with application interfaces and the Windows desktop.

The MCP tool catalog remains unchanged when switching access profiles. Discovering a tool does not mean that its execution is permitted: every request is checked against the current profile and applicable permissions by locMCP.

> [!IMPORTANT]
> Interaction with Windows applications is based on Windows UI Automation (UIA). Screenshots and optical character recognition (OCR) provide additional visual context.
>
> Operations requiring elevated system privileges are subject to the standard Windows security mechanisms. locMCP does not bypass UAC or system access restrictions.

The complete tool catalog is documented in [AGENT_COMMANDS.md](docs/AGENT_COMMANDS.md).

### Timed keyboard and mouse input

With Unlock and an approved foreground window, ChatGPT can hold a key with `agent_key_hold`, move the mouse by relative amounts with `agent_mouse_relative`, or combine both in `agent_input_sequence`. For example, it can turn a camera while holding W. If the window loses focus or you move the mouse, locMCP stops the sequence and attempts to release the keys it pressed. You can also hold mouse buttons, drag, scroll and stop input on a visual change. With window capture permission, `agent_frame_sequence` returns a timed series of images. After upgrading, refresh the tools in the ChatGPT connection.

## Desktop Pool

Desktop 1 is reserved for the user. Additional Windows virtual desktops can be bound to locMCP under **Settings → Agent Desktops**.

Bound desktops form a shared pool. Each agent receives a separate available desktop. Simultaneous control of the same desktop by multiple agents is not permitted.

Bindings are stored locally and use unique Windows virtual desktop identifiers (GUIDs), allowing them to persist when desktops are reordered or locMCP is restarted.

The optional **Activity HUD** shows the current MCP operation in the upper-left corner of the active desktop, including Desktop 1. Turn it off under **Settings → Agent desktops**. Text hints expire automatically and work independently of this setting.

The panel adapts to the text width, fades in and changes captions smoothly. Consecutive calls reuse it. It stays visible for three seconds after the last call finishes, then fades out. A client can supply a public `activity_label` and a known step via `activity_progress`. Otherwise locMCP uses a local description. Keep private data out of captions.

Use `tool_catalog`, `tool_search`, `tool_inspect` and `connector_diagnostics` to compare server tools with the client. The default endpoint is `/mcp`. Clients that load only part of the catalog can use smaller endpoints such as `/mcp/files` or `/mcp/vision`. See [Agent commands](docs/AGENT_COMMANDS.md) for details.

Application, browser, and terminal sessions have their own lifecycles, independent of virtual desktop control.

> [!IMPORTANT]
> Agent Desktop is not an isolated system sandbox. Existing locMCP permissions and Windows restrictions continue to apply.

## Security

- **Local MCP server.** The locMCP server accepts connections only through the local network interface (127.0.0.1). Remote connections use the OpenAI Secure MCP Tunnel without requiring inbound ports to be opened.
- **Access profiles.** Each new connection starts in Read mode. Increasing the access level requires local user confirmation. Permissions are checked immediately before MCP operations are executed.
- **Workspace protection.** In Read, Write, and Full modes, built-in file tools are restricted to the selected workspace. Path checks prevent escaping its boundaries through symbolic links and Windows reparse points.
- **Sensitive data protection.** In restricted access profiles, files containing credentials, keys, confidential settings, and other sensitive data are excluded from available file operations.
- **Safe file editing.** When modifying existing files in restricted modes, locMCP verifies that the observed file state is still current, preventing edits to stale versions and accidental overwrites.
- **Process management.** Terminal and application sessions are managed through internal locMCP identifiers. The number of active sessions and their execution history are limited.
- **Windows Computer Use.** Interaction with application interfaces is based on Windows UI Automation. UI element references are tied to the current window state and the corresponding session. Changes in the interface state may require a fresh observation.
- **Agent Desktop.** Additional virtual desktops are reserved for individual agents. This mechanism is not a system sandbox.
- **Browser Automation.** locMCP uses its own managed Chromium sessions through the Chrome DevTools Protocol (CDP). Connecting to the user's existing personal browser session is not supported.
- **Task Rooms.** Task state is stored locally and bound to the selected workspace. Task access is verified using separate identifiers and permissions.
- **Artifacts.** Published artifacts are stored as separate immutable copies. Limits apply to their size, retention period, and total data volume.
- **API key protection.** The Runtime API Key is protected by Windows DPAPI and bound to the current Windows user account.
- **Security audit log.** The audit records operation metadata, access profile, execution time, and result. File contents, terminal commands, API keys, screenshots, and other confidential data are not recorded in the audit log.
- **Log rotation.** Each log is limited to 10 MiB. Up to four archived copies are retained.
- **Security limitations.** Full and Unlock modes are not isolated sandboxes. System operations are performed within the permissions of the Windows user account and do not bypass Windows ACL or UAC.
- **Connection termination.** When disconnected, locMCP revokes permissions and initiates the shutdown of managed resources. System operations that have already been performed are not automatically undone.

> [!IMPORTANT]
> Report vulnerabilities through the [private GitHub vulnerability reporting form](https://github.com/hekogs/locMCP/security/advisories/new), not through public Issues.

## System Tray Behavior
- Closing the window (×) - hides the Control Panel in the system tray while keeping the connection active.
- Open - restores the Control Panel.
- Close app - stops the MCP gateway and tunnel processes launched by locMCP, then exits the application.
- Externally managed tunnel processes are not stopped by locMCP.

> [!IMPORTANT]
> locMCP is distributed in a portable format and does not require installation. When application files are deleted, any user data located inside the deleted folder is also removed.

## Development and Build

Development requires **Windows x64, Rust (MSVC), Visual Studio Build Tools** with the C++ components and Windows SDK.

Check the source code, run Clippy static analysis, and execute automated tests:

```text
.\scripts\check.ps1
```

For local development, the following command compiles the locMCP core and the GPUI graphical interface, then launches the current version of the application:

```text
cargo run --manifest-path ui/Cargo.toml --locked
```

Build the complete Windows x64 release:

```text
cargo build --manifest-path ui/Cargo.toml --locked --release
.\scripts\package-release.ps1
```

The release build process includes compilation of the Rust core and the GPUI graphical interface, embedding application resources, verifying the integrity of tunnel components, preparing a portable ZIP archive, verifying the executable architecture, generating SHA-256 checksums, and rechecking archive contents after extraction.

Completed release archives and checksums are saved in the releases/ directory.

## Release Verification

After the release build, a ZIP archive and its corresponding .sha256 checksum file are created in the releases/ directory. The archive also contains a SHA256SUMS.txt file with component checksums.

```text
Get-FileHash .\releases\locMCP-0.1.10-windows-x64.zip -Algorithm SHA256
```

> [!IMPORTANT]
> Before extracting and running the application, compare the resulting checksum with the contents of the corresponding .sha256 file.

## Project Documentation

- [`SECURITY.md`](SECURITY.md) - security policy and vulnerability reporting guidance.
- [`docs/AGENT_COMMANDS.md`](docs/AGENT_COMMANDS.md) - complete MCP tool catalog.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) - architecture and internal structure of locMCP.
- [`docs/PORTABLE.md`](docs/PORTABLE.md) - guide to running the portable version.
- [`docs/TESTING.md`](docs/TESTING.md) - application build, testing, and verification.
- [`docs/TUNNEL.md`](docs/TUNNEL.md) - configuration and connection of the OpenAI Secure MCP Tunnel.

## License

locMCP is licensed under the **Apache License 2.0**. See [`LICENSE`](LICENSE).
- [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) — third-party component licenses.
