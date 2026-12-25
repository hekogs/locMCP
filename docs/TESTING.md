# Build and test locMCP on Windows

Use Windows x64, the Rust MSVC toolchain and Visual Studio Build Tools with the C++ workload and Windows SDK. Keep the pinned `vendor/tunnel-client/v0.0.23` distribution in the source tree. Run commands from the repository root.

## Build and automated checks

```powershell
cargo build --manifest-path ui/Cargo.toml --locked --release
cargo test --locked --lib -- --test-threads=1
cargo test --manifest-path ui/Cargo.toml --locked -- --test-threads=1
```

The release executable is `ui/target/release/locmcp.exe`. `./scripts/check.ps1` also checks all targets and runs Clippy. With cargo-audit and cargo-deny installed, add `-Security` to check the locked dependencies. These checks do not audit every bundled executable.

## Windows integration checks

Use a disposable workspace, test windows and, where needed, a separate user profile. Do not use production credentials, your usual browser profile or a live remote connection.

- **Desktop:** `./scripts/check.ps1 -InteractiveDesktop` exercises desktop control and HUD rendering. Run it in an unlocked test session with a secondary Explorer desktop; the HUD test temporarily switches desktops. Manually check that Settings shows **Agent desktops → Bind** with an independent Activity HUD toggle.
- **Access modes:** `cargo test --locked --lib desktop_profile_permissions_follow_mode_and_revoke` checks the permission matrix, switching and revocation without sending real mouse input or capturing a live monitor.
- **Browser:** `cargo run --locked --example browser_agent_acceptance` uses installed Edge or Chrome and local fixture pages, not a personal browser profile. See [Browser workflows](AGENT_COMMANDS.md#browser-workflows).
- **Window OCR:** `cargo run --locked --example ocr_mcp_smoke` opens its own fixture and needs the English Windows OCR pack. Add `-- --russian` when the Russian pack is installed.
- **Tunnel:** `cargo test --manifest-path ui/Cargo.toml --locked official_client_loopback -- --ignored --nocapture` uses the pinned client and a local fixture. Passing it does not verify a live connection.

Run `./scripts/package-release.ps1` after a release build to produce and verify the portable ZIP and checksum. The script refuses to overwrite an existing release.

## Portable updates on Windows x64

The Updates panel checks the public GitHub repository `hekogs/locMCP` at startup by default. Users can turn this off and check manually. No GitHub token or tunnel credentials are needed. The first release has to be installed manually. Before any stable release is published, the app reports that no releases are available.

To publish an update, increment both Cargo package versions and the UI's exact dependency on the core, refresh both lockfiles, and build the portable ZIP. Pass the matching version to `scripts/package-release.ps1 -Version X.Y.Z`. Publish a stable release with the tag `vX.Y.Z` or `X.Y.Z` and attach:

- `locMCP-X.Y.Z-windows-x64.zip`
- `SHA256SUMS.txt` (a SHA-256 hex digest, two spaces and the exact ZIP filename per line), or the generated `.zip.sha256` sidecar if no combined file is provided.

The updater trusts the fixed GitHub repository and HTTPS. It requires GitHub SHA-256 asset digests and checks the ZIP against the supplied checksum file and each payload file against the embedded inventory. These checks do not provide an independent publisher signature. The portable package format includes the seven tunnel files, README, tunnel guide, executable and internal inventory, with optional LICENSE and third-party notices. Changes to that layout may require a manual update.

After confirmation, locMCP stages the files, stops the connection and starts a temporary helper. The helper backs up replaced files, restarts locMCP and waits up to 45 seconds for the expected version to initialize. An install or launch failure triggers rollback. In case of power loss or an incomplete rollback, retain the backup in `.locmcp-update-*/old` and recover manually. The updater does not replace Logs, workspace, or the local user settings. Reconnect manually after restart.

Run the normal UI tests for local fixtures, including rollback. The optional `update::tests::live_github` test contacts GitHub. For `update::tests::real_package`, set `LOCMCP_TEST_ZIP` to the current portable ZIP path and run the test with `--ignored`.

## Timed input checks for 0.1.9

1. In a disposable foreground test window with Unlock and input approval, hold W for 800 ms. Record a single key-down and key-up. Verify release after the command.
2. Send relative mouse counts in each direction. Verify the sign and check that no click occurs.
3. Use the two-step example in AGENT_COMMANDS.md. Verify W remains held across the step boundary, with 90 relative counts on X and zero on Y. Compare requested and elapsed times.
4. Repeat in the test window and switch focus halfway through, then separately move the physical mouse and revoke access. Verify the plan stops and no keys remain held. Confirm the agent never reactivates the old window.
5. Repeat with invalid step data, an inactive session and Full mode. Expect rejection before any delivery.

## Manual Windows checks for 0.1.8

Use a disposable test folder and a dedicated test window. Run interactive checks only with the local operator present.

1. Compare the names returned by `tools/list` with the client list via `policy_status`. Verify 128 unique names on Windows and check the permissions reported for the current mode.
2. Compare two captures before and after changing a label. Verify zoom, annotations, RGB values and template coordinates at two DPI settings. For each setting capture a template at the matching scale.
3. Test window layout, focus loss, input pause, dialog cancellation and duplicate labels. Verify macros stop on a failed step. Verify that sessions without screenshot or input permission reject those actions.
4. Test ZIP extraction into a new directory, patch previews, changed observations and selective restore. Verify that an existing destination is preserved.
5. With permission, test playback levels and app routing. Record initial settings and restore them afterwards. Reject a recording request and verify that no file appears. With explicit consent capture a short test tone and check the visible indicator, cancellation and WAV playback.


### Activity and pointer checks

1. On Desktop 1 and a secondary desktop, make a workspace read. Check that the upper-left panel rotates its icon, uses the selected language, passes clicks through and hides after completion. Verify the toggle persists after restart.
2. With the HUD disabled, replace a hint, clear twice, then allow a two-second hint to expire. Revoke desktop access while a hint is showing.
3. Move a physical mouse while a foreground drag is running in a test window. Verify cancellation, button release and a fresh observation before retry. Check that background reads continue. Test shutdown during a drag and verify the user's own keys remain untouched.

### Captions, catalogs and workspace operations

1. Send three calls less than three seconds apart. Alternate short and long labels, add progress and finish with an automatic caption. Check for a single panel, smooth resizing, readable steps, a three-second hold after the last reply and a short fade. Check that hints still expire separately.
2. Query the default and all seven category paths with the same test credentials. Verify the union, reject out-of-category calls and compare the actual client names with connector_diagnostics. Recheck after refreshing the connector.
3. In a disposable workspace preview a replacement and a sync. Change one target manually and confirm stale apply_args fail. Check copy collisions, duplicates, metadata and empty directories. Verify Read cannot mutate files.
4. On a disposable local file decline the recycle prompt and verify the file remains. With a fresh observation, confirm locally and verify the file is in the Windows Recycle Bin. Restore the test file. The automated suite simulates refusal only.
