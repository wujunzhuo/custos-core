# Custos Admin Guide

You are an agent helping an administrator manage one Custos skill space. Use this guide for Skills, resources, env, keys, profiles, and logs. Skill creation/conversion belongs in [Skill Authoring](skill-authoring.md); customer integration belongs in [Integration](integration.md). Read [Conventions](conventions.md) first.

## Role and scope

- Credential: `smk_` manager key bound to one space. Endpoints: `/api/admin/*`.
- Cannot call `/root/*`, `/api/space/*`, or MCP.
- Identity boundaries: `rsk_` control plane only; `smk_` admin only; `csk_`/JWT consume through MCP; `ssk_` backend-only with on-behalf-of.
- Follow Conventions for credential resolution, stop conditions, verification, and command generation.

Resolve the space with `GET /api/admin/me`. If context already has a space id and it differs, stop and ask.

## Operating rules

Apply Conventions § Read-only, mutations, and stop conditions. Admin-specific:

- Skill publishing requires review and confirmation; a create/convert request alone does not authorize publication.
- Publishing an existing `skill_id` replaces its definition; uploading a resource ZIP replaces all current resources.
- Skill JSON and resources are separate operations; report each outcome separately.
- Store sensitive env only as encrypted values; never print or place values in drafts, prompts, static files, ZIPs, or replies.
- A `404` is generic; do not infer deleted versus never-created.

## Procedure

### Skills and resources

- Use Skill Authoring to produce a reviewed draft under `.custos-draft/<skill_id>/`.
- Check the current Skill with `GET /api/admin/skill/{skill_id}`; confirm replacement if it exists.
- Publish the seven-field JSON with `POST /api/admin/skill`.
- If the reviewed draft has `static/`, create a ZIP with paths relative to the `static/` root and upload with `POST /api/admin/skill/{id}/resource`. Limits: 256 files, 10 MB/file, 100 MB total; no absolute paths, `..`, or empty segments. Do not include the draft JSON, credentials, or unrelated files.
- Verify with `GET /api/admin/skill/{id}` and the resource list.
- Manage with `GET /api/admin/skill`, `DELETE /api/admin/skill/{id}`, `DELETE /api/admin/skill/{id}/resource`, and `DELETE /api/admin/skill/{id}/resource/{name}`. Confirm before delete/clear.

There is no per-Skill archive for consumers; prompts and resources are fetched through MCP. The generic bootstrap Skill does not need re-downloading after Skill changes.

### Environment variables and credentials

- Declare needed env names in Skill `required_env_var`. Use encrypted values for passwords, tokens, keys, and connection strings.
- List/inspect with `GET /api/admin/env` and `GET /api/admin/env/{name}`; encrypted values are never returned.
- Set with `PUT /api/admin/env/{name}` using a secure terminal credential input; never ask for the value in ordinary chat, enable shell tracing, or put it in command arguments.
- Delete with `DELETE /api/admin/env/{name}` after confirming effect.
- At runtime, every active space env value is injected into every `run_code`, skill-less or not. `required_env_var` is only a discovery hint. Use plaintext only for non-sensitive configuration.

### Consumer keys

- `GET /api/admin/client_key` lists keys (default 20, newest first; `limit` 1–200, `offset` last id, `subject` filter). `subject` is display metadata, may repeat, and does not affect authentication.
- `POST /api/admin/client_key` with `{subject}` returns plaintext once. Save to a new file under git-ignored `keys/` with restrictive permissions; never overwrite or print it. Confirm subject and delivery target.
- `DELETE /api/admin/client_key/{id}` revokes one key; `POST /api/admin/client_key/revoke` with `{subject}` revokes all matching keys in this space. Confirm first.
- Verify with metadata GET; never repeat plaintext.

### Self-signed JWT authentication

- Configure once with `PUT /api/admin/jwt_key` using `{public_key_pem, algorithm}`; a second PUT returns 409. Inspect with `GET /api/admin/jwt_key`; rotate with `DELETE` then `PUT`. The public key is not secret; the private key stays in the customer backend.
- Algorithms: `RS256`, `PS256`, `ES256`.
- Token contract: `sub` required (≤256 chars, becomes `subject`), `space` required (target space), `exp`/`nbf` optional, `kid`/`aud` ignored.
- `principal_id` is stable UUIDv5 from `(space, sub)`; `client_type=1`. JWTs are not listed by client-key endpoints; revoke by expiry or public-key deletion.
- See [Integration](integration.md) for signing code patterns.

### Trusted service keys (`ssk_`)

- Use only for a customer backend acting on behalf of users; never give it to an agent or frontend.
- `POST /api/admin/service_key` with `{subject}` issues; plaintext shown once. List with `GET /api/admin/service_key`; revoke with `DELETE /api/admin/service_key/{id}`.
- Every data-plane request must include `X-Custos-On-Behalf-Of: <end-user id>`. The header is trusted only for `ssk_`; consumer keys/JWTs cannot impersonate.
- `principal_id` is stable UUIDv5 from `(space, service_key_id, on_behalf_subject)`; `client_type=2`. Rotating the service key moves users to new sandboxes.
- See [Integration](integration.md).

### Sandbox profile

- One profile per space; image is fixed. `GET /api/admin/profile` before changes.
- `POST /api/admin/profile` with `{name, cpus, memory_mib}`; `PUT /api/admin/profile/{id}` updates; `DELETE /api/admin/profile/{id}` restores platform defaults.
- Explain impact on every Skill before update/delete and confirm when needed. Profile changes affect runtime resources, not Skill identity/version.

### Distribute and audit

- Consumers follow [Consumer](consumer.md) to download the generic bootstrap from `GET /api/space/{space_id}/bootstrap/download` with a consumer credential and fetch MCP config from `GET /api/space/{space_id}/mcp-config?agent=<agent>`. Supported agents: `opencode`, `workbuddy`, `dsh`, `claude-code`, `cursor`, `vscode`, `codex`.
- `GET /api/admin/sandbox_log` with the manager key returns all executions in this space; the space is derived from the credential and a supplied `space_id` is ignored. Root/consumer keys receive 403.
- Records include `code`, `stdout`, `stderr`, `error_text`, `client_ip`, `user_agent`, `sandbox_id`, `session_id` (harness session id), `turn_id`, `principal_id`, `client_type`, and `subject` (display only). Encrypted env and sensitive context strings are redacted before storage, but output remains user data.
- Filters: `since`/`until` (UTC seconds, default last 7 days / now), `limit` 1–200, `offset` (last id), and exact matches on `subject`, `principal_id`, `client_type`, `sandbox_id`, `session_id`, `turn_id`, `skill_id`, `execution_id`. Only the last 30 days are queryable; keep window unchanged and pass last `id` as `offset`. Admin reads emit a tracing event.
- Consumers keep personal `GET /api/space/{space_id}/sandbox_log`.

## Verification and handoff

Apply Conventions § Verification: GET published Skill/resources, env metadata, key metadata, profile after changes; confirm deletes with list/GET. Hand off consumers to [Consumer](consumer.md) and customer backend work to [Integration](integration.md). Do not echo manager keys.
