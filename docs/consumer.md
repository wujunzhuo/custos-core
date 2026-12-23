# Custos Consumer Guide

You are an agent helping a consumer install and use published Custos Skills. Use a `csk_` key or JWT to call MCP and optionally install the generic bootstrap Skill. Manager/root keys cannot be used. Read [Conventions](conventions.md) first; see [Integration](integration.md) for customer token-signing code.

## Role and scope

- Credentials: `csk_` or JWT in `Authorization: Bearer <credential>`.
- Endpoints: `/api/me`, `/api/space/{space_id}/skill*`, `/api/space/{space_id}/bootstrap/download`, `/api/space/{space_id}/mcp-config`, `/api/space/{space_id}/sandbox_log`, `POST /mcp` and `POST /mcp/{space_id}`.
- Discovery and log reads are read-only. Bootstrap install, MCP merge, key setup, and sandbox deletion are mutations; confirm ambiguous targets.
- You may call MCP tools on the user's behalf after configuration. Never print credentials or full context.

## Inputs and preconditions

Follow Conventions § Resolve service URL, credential, and space. Reuse service URL, space id, Skill id, credential/env name, agent tool, and project directory from context. If space id is unknown, use `GET /api/me`; if it conflicts with context, stop and ask.

Identity modes: `csk_` (`client_type=0`), JWT with `sub`/`space` signed by the customer backend (`client_type=1`), or `ssk_` backend-only with on-behalf-of (`client_type=2`, see Integration). Never place a private key or service key in the frontend or project.

## Procedure

### Discover Skills

Use MCP `list_skills` or HTTP `GET /api/space/{space_id}/skill` / `.../skill/{skill_id}`. HTTP responses are `{"ok":true,"data":...}`; MCP tool returns `{"skills":[...]}`. Items contain `skill_id`, `name`, `description`, `updated_at`; no prompt body.

Follow Conventions § Skill discovery cache state machine: `get_space_version` at new turn or after 15 minutes, `list_skills` only on version change/no cache, `get_skill_info` only for a matching Skill with no cache or changed `updated_at`. Clients with MCP resources can read `custos://skills/index`; legacy clients get workflow in `initialize.instructions`; modern clients use `server/discover`, resources, and tool descriptions.

### Install the optional bootstrap Skill

Some agent tools only load local Skill folders and cannot consume MCP resources. Install the single space-scoped bootstrap ZIP from `GET /api/space/{space_id}/bootstrap/download`. It contains `<server_name>-bootstrap/SKILL.md` and `<PREFIX>-SETUP.txt`; no key, no per-Skill prompt, no re-download needed when Skills change.

Install at `~/.agents/skills/<server_name>-bootstrap/` by default; if the user clearly requested one tool, use only that tool's Skills directory; if unclear, ask. Verify the Skill appears in that tool's Skill list. Installing the folder does not install the MCP connection.

### Configure MCP

Fetch `GET /api/space/{space_id}/mcp-config?agent=<agent>` with the consumer credential. Supported agents: `opencode`, `workbuddy`, `dsh`, `claude-code`, `cursor`, `vscode`, `codex`.

Fields: `agent`, `format`, `config_path` (may be null), `merge_key`, `server_name`, `key_source`/`key_env`, `config`/`config_text`, `apply_command`, `notes`. Prefer `config_text` from the endpoint; never write a key into config unless the user explicitly requires a tool without env support. Merge at `merge_key`; preserve other servers. Restart/reload the agent.

Verification hints (endpoint is authoritative):

| Agent | `config_path` | `merge_key` | Key handling |
|---|---|---|---|
| `opencode` | `opencode.jsonc` | `mcp.servers.<server_name>` | `Bearer {env:<key_env>}` |
| `workbuddy` | user-supplied | `mcpServers.<server_name>` | replace config placeholder; protect file |
| `dsh` | `dsh-<server_name>.patch.yml` | standalone patch | `process.env.<key_env>`; run `apply_command` |
| `claude-code` | `.mcp.json` | `mcpServers.<server_name>` | `Bearer ${<key_env>}`; `"type":"http"` |
| `cursor` | `.cursor/mcp.json` | `mcpServers.<server_name>` | `Bearer ${env:<key_env>}`; `~/.cursor/mcp.json` for global |
| `vscode` | `.vscode/mcp.json` | `servers.<server_name>` | native `servers`, not `mcpServers` |
| `codex` | `~/.codex/config.toml` | `mcp_servers.<server_name>` | `bearer_token_env_var`; seconds |

Set `key_env` before starting the agent (WorkBuddy uses a config placeholder). Never commit a config containing a real key. Verify with `/api/me` or `list_skills` and the agent's tool list.

### Use MCP tools

1. Follow the cache state machine; select a matching Skill; call `get_skill_info` only when needed.
2. Follow the returned workflow, output requirements, and env names; use `read_skill_resource` for static files.
3. `run_code` with a self-contained Bash script; pass the returned `session_id` back to reuse the sandbox. `ttl_seconds` optional (6 hours sliding default, 7 days max); it bounds disk retention. A sandbox idle for 15 minutes is stopped to free memory (files/packages remain until resume); sandboxes are capped per principal (5) and space (50), including stopped ones, and least-recently-used sandboxes may be reclaimed before TTL. Do not treat sandboxes as durable storage.
4. `read_sandbox_file` or `GET /api/space/{space_id}/sandbox/{sandbox_id}/file?path=outputs/<name>` delivers outputs; `POST .../file` uploads user files to `$HOME/uploads/`. `delete_session_sandbox` only on explicit user request and keeps session files. Session files are temporary (72h inactivity default, 14d max on upload; memory sessions 2h) and may be automatically deleted even though they survive sandbox recreation — tell the user to download and back up important files.
5. Every `run_code` injects `CUSTOS_CONTEXT` with server-derived identity and optional `data`; see Conventions § Security boundaries and Skill Authoring.

### Sandbox logs

Use `GET /api/space/{space_id}/sandbox_log` with the consumer credential; only your records are returned. Filters: `since`/`until` (UTC seconds, default last 7 days / now), `limit` 1–200, `offset` (last id), exact matches on `subject`, `sandbox_id`, `session_id`, `turn_id`, `skill_id`, `execution_id`. `since <= until`, 30-day retention; page by passing the last `id` as `offset`. Records include `id`, `sandbox_id`, `session_id` (harness session id), `turn_id`, `principal_id`, `client_type` (`0`/`1`), `client_ip`, `user_agent`. The space admin can inspect full output with a manager key.

## Verification and stop conditions

Verify server entry/tool list, bootstrap visibility, discovery, `exit_code`/`timed_out`/`session_id`, and log paging. Stop when space/agent choice is ambiguous, credential handling is unsafe, or reset is unconfirmed.

- `403`: verify consumer credential and space id; manager/root keys are invalid.
- `404`: check Skill/space id with admin.
- `400 unsupported agent`: use a documented value.
- Tools absent: check merged entry, env visibility, restart, `/mcp/<space_id>` URL.
- Outdated instructions: follow cache state machine; do not re-download bootstrap.
- Missing files/packages: pass previous `run_code` `session_id`; sandboxes may be reclaimed by limits/TTL, and session files by inactivity/byte caps.

Do not paste credentials into support messages.
