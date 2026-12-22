# Shared action history
Start agent_session with operation start. Pass the returned agent_session_id on related tool calls, alongside any window, app, browser or terminal session_id required by the tool. No extra permissions are granted.

Use agent_trace with agent_session_id to inspect outcomes. Stop with agent_session and operation stop. To save the metadata before cleanup use agent_trace with operation export and format json, jsonl or html (interactive offline timeline). Use artifact_manage with the returned artifact ID. Cleanup discards stopped histories. Close resource sessions independently when appropriate.
