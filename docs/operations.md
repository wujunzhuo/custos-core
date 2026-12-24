# Operations Guide

Read [Conventions](conventions.md) first. This guide describes configuration, dynamic loading, env injection, operational tracing and lifecycle of the standalone service.

## Configuration

One YAML config file (`config.yaml`, or the path from `CUSTOS_CONFIG`) holds:

| Section | Purpose |
|---|---|
| `skill_space_id` | Single space scope injected into `CUSTOS_CONTEXT.space` and used for cache/session-file directories |
| `skills_dir` | Directory of `skills/<skill_id>/skill.yaml` + `resources/` |
| `auth_token` | Optional shared bearer token for local mode with a fixed principal; `/docs` is public |
| `service_token`, `service_key_id` | Static service token with the fixed `x-custos-on-behalf-of` header for per-subject principals; takes precedence over `auth_token` |
| `env` | Server-side Skill env values injected into each execution only |
| `profile` | Optional `cpus`, `memory_mib`, `timeout_secs` overrides |
| `server`, `sandbox`, `storage`, `logging` | Listener, sandbox limits/lifecycle, local blobs and tracing |

Request bodies have route-specific limits. `server.body_limit_bytes` is a
hard ceiling; `server.mcp_body_limit_bytes` applies to MCP JSON requests and
`server.upload_body_limit_bytes` applies to multipart uploads. The effective
limit for each route is the smaller of its route limit and the hard ceiling.
Defaults are 2 MiB for MCP and 101 MiB for uploads (100 MiB file plus framing).
Raise the hard ceiling and upload limit together if a deployment needs uploads
larger than the defaults.

## Dynamic Skill loading

A directory signature over all `skill.yaml` and resource files is checked on each catalog call. Any add, edit or delete is picked up without restart, and `get_space_version` advances. Resource bytes are stored content-addressed under `storage.local_root`.

## Lifecycle and logging

- The standalone binary does not persist execution logs. It emits operational tracing only; library hosts may provide their own `AuditSink` implementation.
- Reaper runs every 30 minutes: running/paused sandboxes idle beyond `idle_stop_minutes` (default 15) stop to release memory; memory sessions expire after a fixed 2-hour sliding TTL, while persistent sandboxes use `ttl_seconds` (default 6 hours, maximum 7 days). Persistent execution/read activity renews the sandbox lease; stopped sandboxes over per-principal (5) / per-space (50) caps are deleted.
- Session files under `$HOME/uploads` and `$HOME/outputs` survive sandbox recreation. Memory-session files share the fixed 2-hour sliding TTL; persistent sessions default to 72 hours, with upload overrides from 1 hour to 14 days. Execution, upload and read activity renew file TTLs. Per-principal/space byte caps apply.

## Verification and stop conditions

Verify config parses, `get_space_version` and `list_skills` reflect YAML edits, `run_code` sees configured env without echoing it, and output/file reads apply best-effort redaction. Stop when credentials appear in config paths shared with clients, env values are printed by a script, or file lifecycle expectations conflict with backup requirements.
