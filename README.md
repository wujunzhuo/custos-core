# custos-core

Open-source Custos core: MCP protocol and tools, microVM sandbox lifecycle, session files, execution admission and redaction.

This crate is a **library**, not a deployable service. It has no database, account system, key management or HTTP auth. A host (such as the closed-source `custos-server` shim, or a single-tenant open-source deployment) supplies the data/audit ports and authentication, then mounts the core router.

## Architecture

```
host / shim
  ├─ authentication → Extension<ConsumerPrincipal>
  ├─ SkillCatalog / EnvProvider / AuditSink (Postgres, keys, migrations)
  └─ router::router(CoreState) + reaper_tick()
        └─ custos-core
             ├─ mcp.rs + mcp_config/ + bundle.rs + service.rs
             ├─ execution.rs (admission/LRU, CUSTOS_CONTEXT, redaction)
             ├─ sandbox/ (microVM runner, TTL, idle stop, caps)
             └─ sandbox_files.rs (bind-mounted uploads/ and outputs/)
```

Dependency rule: `custos-core` does not depend on `sqlx`, does not know key prefixes (`rsk_`/`smk_`/`csk_`/`ssk_`), and never touches the master key or audit tables.

## Ports to implement

See [`src/ports.rs`](src/ports.rs):

- `SkillCatalog`: `version`, `list`, `get_info`, `resources`, `sandbox_overrides`, `spaces`
- `EnvProvider`: `resolve_all` (decrypted values + redaction list for one execution)
- `AuditSink`: `record` (redacted `NewSandboxLog`)

`CoreState::with_microsandbox(...)` wires those ports with the built-in `MicrosandboxRunner`, `LocalBlobStore` and `SandboxFiles`. `CoreState::reap()` runs one tick of sandbox idle-stop/TTL/caps plus session-file TTL/byte caps.

## HTTP routes mounted by the core

- `POST /mcp`, `POST /mcp/{space_id}` — MCP 2025-11-25 legacy + 2026-07-28 stateless
- `POST|GET /api/space/{space_id}/sandbox/{sandbox_id}/file` — session file upload, list and download
- `GET /docs`, `/docs/*.md` — agent-facing guides

The host must authenticate callers and inject `Extension<ConsumerPrincipal>` before these routes; the core router checks `client.skill_space_id` against path parameters.

## Agent-facing docs

See [docs/index.md](docs/index.md) for the guide set (conventions, role guides, integration).

## Tests

`cargo test` runs without PostgreSQL; ports and `SandboxRunner` are faked in unit tests.
