# custos-core

Open-source Custos core: MCP protocol and tools, microVM sandbox lifecycle, session files, execution admission/redaction, plus a database-free standalone service.

The crate is both a **library** and a **binary** (`custos-core`) for config-only deployments.

## Standalone service (no database)

```sh
cp config.example.yaml config.yaml
cargo run --bin custos-core
```

- `skill_space_id` (default `custos_team`) is injected as the server-derived `CUSTOS_CONTEXT.space`.
- Single YAML config file: `server`, `sandbox`, `storage`, `logging`, `env`, `profile`, `skills_dir`, required `auth_token`, `skill_space_id`.
- `skills/<skill_id>/skill.yaml` + `resources/` hold the Skill definitions and static files. **Dynamic reload**: changing a YAML file or resource is picked up on the next request and advances `get_space_version`; no restart.
- `env` holds server-side Skill env values injected into each execution only (redacted best-effort from stdout/stderr and file reads). A Skill declares `required_env_var` while the value lives in server config; see `skills/remote-code-demo`.
- Standalone mode does not persist execution audit logs. Library hosts may provide an `AuditSink` if they need that capability.
- `CUSTOS_CONFIG=path/to/config.yaml` overrides the default config path. `/docs` is public; `auth_token` is required and protects all other routes. Include `x-custos-on-behalf-of: <subject>` for per-subject principals; without it the subject defaults to the anonymous sentinel `.`.
- Besides MCP, the router exposes `POST /api/space/{space_id}/run_code` for direct execution with the same `ExecutionService`, identity injection, redaction and audit path; see the rendered `/docs` consumer guide for the request/response contract.

### Bundled demo skills (neutral, no customer data)

| Skill | Demonstrates |
|---|---|
| `centralized-prompt` | centrally managed `system_prompt_snippet` and `output_schema` |
| `remote-code-demo` | `read_skill_resource` + `run_code` in the remote sandbox + server-side `DEMO_API_TOKEN` injected via `env`, never exposed to the client |

## Library architecture

```
host
  ├─ authentication → Extension<ConsumerPrincipal>
  ├─ SkillCatalog / EnvProvider / AuditSink implementations
  └─ router::router(CoreState) + CoreState::reap()
        └─ custos-core
             ├─ mcp.rs + mcp_config/ + bundle.rs + service.rs
             ├─ execution.rs (admission/LRU, CUSTOS_CONTEXT, redaction)
             ├─ sandbox/ (microVM runner, TTL, idle stop, caps)
             └─ sandbox_files.rs (bind-mounted uploads/ and outputs/)
```

`custos-core` has no `sqlx`, no account/key management, and no master key. Ports are defined in [`src/ports.rs`](src/ports.rs). `CoreState::with_microsandbox(...)` wires them with the built-in runner, `LocalBlobStore` and `SandboxFiles`.

## Agent-facing docs

The agent-facing guides (conventions, role guides, operations) are served at `/docs` and rendered from the Rust templates in [`src/docs.rs`](src/docs.rs) using the active runtime configuration.

## Tests

`cargo test` runs without PostgreSQL.
