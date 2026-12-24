# Consumer Guide

Read [Conventions](conventions.md) first. This guide covers MCP tools and session files.

## MCP tool contracts

| Tool | Contract |
|---|---|
| `get_space_version` | Returns the current catalog version string; call at new turn or when cache is older than 15 minutes |
| `list_skills` | Returns `skill_id`, `name`, `description`, `updated_at` for published Skills |
| `get_skill_info` | Returns prompt, outline, output schema, `required_env_var`, static resource metadata and `updated_at` |
| `read_skill_resource` | Reads one static resource by `name` and returns its content and metadata |
| `run_code` | Runs a self-contained Bash script; optional `skill_id` auto-syncs that Skill's static resources into `$HOME/resources/<skill_id>/...` on each run. Omitting `session_id` creates a temporary memory session with a fixed 2h sliding lifetime. Supplying a caller-chosen id on the first call creates a persistent sandbox (default 6h sliding, optional `ttl_seconds` 1s–7d); reusing a generated memory-session id does not promote it |
| `read_sandbox_file` | Reads a generated file by path relative to sandbox `$HOME` (UTF-8 text or base64) |
| `delete_session_sandbox` | Deletes the sandbox on explicit user request to reset the environment; session files are kept |

`CUSTOS_CONTEXT` is always injected with server-derived identity and optional `data`.

## Session files

- `POST /api/space/{space_id}/sandbox/{sandbox_id}/file`: multipart `file` plus optional `ttl_seconds` (1h–14d for persistent sessions; default 72h inactivity); writes to `$HOME/uploads/<name>`. Memory-session files use a fixed 2h sliding TTL. One file is limited to 100 MiB; the request also has a separately configured multipart body limit.
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file`: lists `uploads/` and `outputs/` with `expires_at` and a backup notice.
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file?path=outputs/<name>`: streams the file and refreshes its inactivity TTL. Only `uploads/` and `outputs/` paths are allowed.

## Verification and stop conditions

Verify `exit_code`, `timed_out`, `session_id`, `updated_at`, and delivered file paths. Stop when Skill selection is ambiguous, a path falls outside `uploads/`/`outputs/`, or a secret would be echoed or placed in a Skill file. Always remind the user that uploaded and generated files are temporary and must be backed up.
