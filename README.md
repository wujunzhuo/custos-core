# custos-core

Open-source Custos core: MCP protocol and tools, microVM sandbox lifecycle, session files, execution admission/redaction, plus a database-free standalone service.

The crate is both a **library** (used by the closed-source `custos-server` shim for multi-tenant deployments) and a **binary** (`custos-core`) for single-space, config-only deployments.

## Standalone service (no database)

```sh
cp config.example.yaml config.yaml
cargo run --bin custos-core
```

- One semantic space from `skill_space_id` (default `custos_team`), injected as the server-derived `CUSTOS_CONTEXT.space`; not a UUID or account id.
- Single YAML config file: `server`, `sandbox`, `storage`, `logging`, `env`, `profile`, `skills_dir`, optional `auth_token`, `skill_space_id`.
- `skills/<skill_id>/skill.yaml` + `resources/` hold the Skill definitions and static files. **Dynamic reload**: changing a YAML file or resource is picked up on the next request and advances `get_space_version`; no restart.
- `env` holds server-side Skill env values injected into each execution only (redacted from stdout/stderr and audit logs). This is how private keys stay out of client-side Skills: a Skill declares `required_env_var`, while the actual secret lives in server config (or the shim's encrypted env table). See `skills/remote-code-demo` for the pattern.
- Audit records are appended as JSONL under `storage.local_root/sandbox_log.jsonl`.
- `CUSTOS_CONFIG=path/to/config.yaml` overrides the default config path. `/docs` is public; set `auth_token` when binding beyond loopback.

### Bundled demo skills (neutral, no customer data)

| Skill | Demonstrates |
|---|---|
| `centralized-prompt` | centrally managed `system_prompt_snippet` and `output_schema` |
| `remote-code-demo` | `read_skill_resource` + `run_code` in the remote sandbox + server-side `DEMO_API_TOKEN` injected via `env`, never exposed to the client |

## Library architecture

```
host / shim
  ├─ authentication → Extension<ConsumerPrincipal>
  ├─ SkillCatalog / EnvProvider / AuditSink (Postgres in shim, YAML in standalone)
  └─ router::router(CoreState) + CoreState::reap()
        └─ custos-core
             ├─ mcp.rs + mcp_config/ + bundle.rs + service.rs
             ├─ execution.rs (admission/LRU, CUSTOS_CONTEXT, redaction)
             ├─ sandbox/ (microVM runner, TTL, idle stop, caps)
             └─ sandbox_files.rs (bind-mounted uploads/ and outputs/)
```

`custos-core` has no `sqlx`, no account/key management, and no master key. Ports are defined in [`src/ports.rs`](src/ports.rs). `CoreState::with_microsandbox(...)` wires them with the built-in runner, `LocalBlobStore` and `SandboxFiles`.

## Agent-facing docs

See [docs/index.md](docs/index.md) for the guide set (conventions, role guides, integration).

## Tests

`cargo test` runs without PostgreSQL (46 core tests + 3 standalone tests).
