# Custos Conventions

You are an agent using the Custos guides. Read this once before acting on a Custos request. Role guides add details but do not override these rules unless stated explicitly.

## Commands and API list

These guides define endpoints, parameters, effects, and safety rules. Generate `curl`, Python, or other commands from the project API list; do not treat this document as a script library. Keep credentials in environment variables or secure handles, never in command arguments, code, prompts, or final responses.

## Guide map

- [Index](index.md) — route a request.
- [Root Guide](root.md) — `rsk_` control plane: list/create/delete spaces.
- [Admin Guide](admin.md) — `smk_` space management.
- [Skill Authoring Guide](skill-authoring.md) — create or convert a reviewable Skill draft.
- [Consumer Guide](consumer.md) — `csk_` / JWT MCP installation and tool use.
- [Integration Guide](integration.md) — customer backend/frontend integration.
- This document — shared terminology and rules.

## Terminology

| Term | Meaning |
|---|---|
| skill space / `skill_space_id` | tenant and management boundary |
| `CUSTOS_URL` | service origin, no path or trailing slash |
| `rsk_` / `smk_` / `csk_` / `ssk_` | root / manager / consumer / service credentials |
| JWT | short-lived consumer credential signed by the customer's identity system |
| `principal_id` | stable, server-derived, space-scoped caller id |
| `subject` | authenticated display subject; metadata, not a unique account key |
| `client_type` | `0` consumer key, `1` JWT, `2` service key |
| sandbox id | `session_id` tool argument/return; selects a persistent sandbox |
| harness session id | `_meta` correlation id; stored as `sandbox_log.session_id` |
| `turn_id` | optional harness turn correlation |
| `Skill updated_at` | per-Skill cache token from `list_skills` / `get_skill_info` |
| space version | `get_space_version`: max Skill `updated_at`, including soft-deleted rows |
| bootstrap Skill | one generic local Skill folder covering all published Skills |
| `CUSTOS_CONTEXT` | JSON injected into every `run_code`; identity server-derived, `data` optional/untrusted |

When a guide says `session_id` without a qualifier, it means **sandbox id**. Never use it as user identity. The log correlation field is always called **harness session id**.

## Resolve service URL, credential, and space

1. Reuse service URL, space id, key path, and env-var name from context. Ask only for missing or ambiguous values.
2. Infer the origin from the docs URL; default `https://skill.vivgrid.com`. Use another deployment only when specified.
3. Use the credential required by the role; never try another credential type after 403.
4. Load credentials from the exact user-specified path or secure handle. Do not scan, enumerate env vars, or ask for secrets in chat.
5. Never print a credential or full auth response; never save it in a tracked file, prompt, Skill, ZIP, log, or response. Local key files belong in a git-ignored `keys/` directory with restrictive permissions.
6. Resolve the space id from `/root/me`, `/api/admin/me`, or `/api/me`. Mismatch with context means stop and ask.
7. No usable or ambiguous credential means stop and ask.

## Read-only, mutations, and stop conditions

- GET/list requests can proceed directly; use responses as id sources.
- Mutations require a clear target and effect. Ask before overwriting a Skill, replacing resources, deleting/clearing, revoking keys, deleting a space, changing a shared profile, or using an unclear credential.
- **Stop** on credential/space mismatch, unresolved id, unconfirmed destructive action, or unavailable secure secret handling.
- `403 permission denied`: check service, credential type, space; stop.
- `404 not found`: generic; do not infer deleted versus never-created.
- `400 unsupported agent`: use a documented `agent` value.
- Report each request separately; do not claim a multi-step operation succeeded if any step failed.

## Verification

Verify before reporting success:

- key saved: file exists with restrictive permissions, content not printed;
- env set: GET metadata (encrypted values never returned);
- key issued: GET metadata; plaintext shown once and never repeated;
- Skill published: GET definition and resource list;
- MCP configured: server entry present, tool reloaded, `/api/me` or `list_skills` succeeds, agent tool list shows tools;
- bootstrap installed: Skill visible in that tool's Skill list;
- `run_code`: check `exit_code`, `timed_out`, `session_id`, and deliver files with `read_sandbox_file` or the session file download API;
- delete/revoke: GET/list confirms absence.

Final responses include non-secret ids, paths, and outcomes only.

## Skill discovery cache state machine

Cache per space: version, Skill list, `get_skill_info` by `skill_id` + `updated_at`, timestamp.

1. New turn or cache older than 15 minutes: call `get_space_version`.
2. No cached version or version changed: call `list_skills`, replace list and timestamp. Otherwise reuse cached list.
3. Soft deletion removes a Skill from `list_skills` and advances the version.
4. Select a Skill by name/description.
5. No cached info or cached `updated_at` differs from the list: call `get_skill_info`, store result and its `updated_at`.
6. Use `read_skill_resource` and `run_code` as needed. Do not call `get_skill_info` every turn when nothing changed.

This is the single source for cache behavior.

## Session files and temporary storage

- `$HOME/uploads` holds files uploaded by the user; `$HOME/outputs` holds generated results. Both are host directories bind-mounted into the sandbox, keyed by `(space, principal, sandbox_id)`, and survive sandbox recreation.
- They are temporary: reclaimed after inactivity (72 hours default, 1 hour to 14 days on upload for persistent sessions; matches the memory session TTL for memory-only sessions), `run_code`/upload/download refresh the activity marker, and byte caps protect host disk. `delete_session_sandbox` does not delete them.
- Never treat uploaded files or generated outputs as durable storage. Always tell the user to download and back up important files; prompts are soft constraints, not a guarantee against automatic deletion.

## Security boundaries

- Private keys, service keys, JWTs, consumer keys, and backend tokens belong only in the backend, secure store, or encrypted env values.
- `CUSTOS_CONTEXT` identity fields are server-derived; `data` is caller-controlled and untrusted. Never use `data` for identity or authorization.
- MCP auth tokens are never injected into the sandbox. Backend credentials come from encrypted space env values.
- Use `space` + `principal_id` for user-scoped access; `subject` is metadata only.
- Redaction is best-effort: do not print or persist `CUSTOS_CONTEXT`, env values, tokens, or raw backend responses.
- `required_env_var` is a discovery hint, not an allowlist: every active space env value is injected into every run.
