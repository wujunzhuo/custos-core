# Operations Guide

Read [Conventions](conventions.md) first. This guide describes configuration, dynamic loading, env injection, audit and lifecycle of the standalone service.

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

## Dynamic Skill loading

A directory signature over all `skill.yaml` and resource files is checked on each catalog call. Any add, edit or delete is picked up without restart, and `get_space_version` advances. Resource bytes are stored content-addressed under `storage.local_root`.

## Audit and lifecycle

- One redacted JSON line per execution is appended to `storage.local_root/sandbox_log.jsonl`.
- Reaper runs every 30 minutes: running/paused sandboxes idle beyond `idle_stop_minutes` (default 15) stop to release memory; sandboxes past `ttl_seconds` (default 6 hours, sliding) and stopped sandboxes over per-principal (5) / per-space (50) caps are deleted.
- Session files under `$HOME/uploads` and `$HOME/outputs` survive sandbox recreation, with their own inactivity TTL (72 hours default, up to 14 days on upload) and byte caps.

## Verification and stop conditions

Verify config parses, `get_space_version` and `list_skills` reflect YAML edits, `run_code` sees configured env without echoing it, and audit records are redacted. Stop when credentials appear in config paths shared with clients, env values are printed by a script, or file lifecycle expectations conflict with backup requirements.
