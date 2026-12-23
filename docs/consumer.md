# Consumer Guide

Read [Conventions](conventions.md) first. This guide covers MCP tools and session files.

## MCP tool contracts

| Tool | Contract |
|---|---|
| `get_space_version` | Returns the current catalog version string; call at new turn or when cache is older than 15 minutes |
| `list_skills` | Returns `skill_id`, `name`, `description`, `updated_at` for published Skills |
| `get_skill_info` | Returns prompt, outline, output schema, `required_env_var`, static resource metadata and `updated_at` |
| `read_skill_resource` | Reads one static resource by `name`, optionally mirroring it into the sandbox `$HOME/resources/<skill_id>/...` |
| `run_code` | Runs a self-contained Bash script in the persistent sandbox; optional `skill_id`, `session_id`, `ttl_seconds` (1s–7d, default 6h, sliding) |
| `read_sandbox_file` | Reads a generated file by path relative to sandbox `$HOME` (UTF-8 text or base64) |
| `delete_session_sandbox` | Deletes the sandbox on explicit user request to reset the environment; session files are kept |

`CUSTOS_CONTEXT` is always injected with server-derived identity and optional `data`.

## Session files

- `POST /api/space/{space_id}/sandbox/{sandbox_id}/file`: multipart `file` plus optional `ttl_seconds` (1s–14d, default 72h inactivity); writes to `$HOME/uploads/<name>`.
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file`: lists `uploads/` and `outputs/` with `expires_at` and a backup notice.
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file?path=outputs/<name>`: streams the file and refreshes its inactivity TTL. Only `uploads/` and `outputs/` paths are allowed.

## Verification and stop conditions

Verify `exit_code`, `timed_out`, `session_id`, `updated_at`, and delivered file paths. Stop when Skill selection is ambiguous, a path falls outside `uploads/`/`outputs/`, or a secret would be echoed or placed in a Skill file. Always remind the user that uploaded and generated files are temporary and must be backed up.
