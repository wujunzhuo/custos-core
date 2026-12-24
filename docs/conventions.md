# Conventions

Read this first. These are contracts and state machines, not a script library.

## Terminology

| Term | Meaning |
|---|---|
| `space` | Single scope from `skill_space_id` in the config file; injected as the server-derived `CUSTOS_CONTEXT.space` |
| `principal` | Server-derived caller identity injected by the host; never taken from request data |
| `sandbox_id` | Selects the persistent microVM; may come from MCP `_meta.session_id`, the tool argument, or be generated |
| `session_id` / `turn_id` | Harness correlation fields from `_meta`, stored separately from `sandbox_id` |
| Skill | YAML-defined prompt, outline, output schema, static resources and `required_env_var` names |
| `CUSTOS_CONTEXT` | Always injected envelope with server-derived `principal_id`, `client_type`, `subject`, `space`, and optional untrusted `data` |

## Resolve service URL and credential

1. Use the deployment origin specified by the user or inferred from the guide URL.
2. If `auth_token` is configured, send `Authorization: Bearer <token>`. If `service_token` is configured, send `Authorization: Bearer <service_token>` plus the fixed `x-custos-on-behalf-of` header carrying the end-user subject; the principal id is derived from `(space, service_key_id, subject)`. Never try another credential type on 401.
3. Space path segments in `/mcp/{space_id}` and `/api/space/{space_id}/...` must equal the configured `skill_space_id`.

## Verification

- `get_space_version`: non-empty version string; changes after Skill YAML or resource edits.
- `get_skill_info`: check `updated_at`, prompt, outline, output schema, resources and `required_env_var`.
- `run_code`: check `exit_code`, `timed_out` and `session_id`; pass `session_id` back to reuse the sandbox.
- Session files: check `sandbox_path`, `expires_at` and the backup notice.

## Stop conditions

Stop and ask when:

- the deployment origin or token is unclear;
- a 401 persists after checking `auth_token` / `service_token` and the on-behalf-of header;
- a Skill requires a secret that is not configured in server `env`;
- a request would place credentials in a Skill file, prompt or client config;
- verification fails.

## Skill discovery cache state machine

Cache per space: version, Skill list, `get_skill_info` by `skill_id` + `updated_at`, timestamp.

1. New turn or cache older than 15 minutes: call `get_space_version`.
2. No cached version or version changed: call `list_skills`, replace list and timestamp. Otherwise reuse the cached list.
3. Select a Skill by name/description; call `get_skill_info` only when no cached info exists or `updated_at` changed.
4. Use `read_skill_resource` and `run_code` as needed. Do not call `get_skill_info` every turn when nothing changed.

## Session files and temporary storage

- `$HOME/uploads` holds uploaded user files; `$HOME/outputs` holds generated outputs. They are host directories bind-mounted into the sandbox and survive sandbox recreation.
- Memory sessions are created when `run_code` omits `session_id`; their sandbox and files use a fixed, non-configurable 2-hour sliding TTL. Reusing the returned id keeps the session in memory mode. Caller-supplied persistent session IDs use a 6-hour default sandbox TTL (up to 7 days) and a 72-hour file TTL (uploads may set 1 hour to 14 days). Execution and successful read operations refresh persistent sandbox leases; file activity is refreshed by execution, upload and reads. `delete_session_sandbox` does not delete files.
- Always tell the user to download and back up important files; prompts are soft constraints, not a guarantee against automatic deletion.

## Security boundaries

- `CUSTOS_CONTEXT` identity fields are server-derived; `data` is caller-controlled and untrusted. Never use `data` for identity or authorization.
- Secrets live in the server config `env` section and are injected only for one execution; they are redacted best-effort from stdout, stderr and file reads. Standalone mode does not persist execution audits; a library host may add its own audit sink. Never put credentials in Skill YAML, prompts, static resources or generated files.
- `required_env_var` is a discovery hint, not an allowlist: every configured env value is injected into every run.
- Redaction is best-effort: do not print or persist `CUSTOS_CONTEXT`, env values or tokens.
