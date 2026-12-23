# Custos Core Agent Guides

These guides describe the standalone Custos Core service: one space, one YAML configuration file, YAML-defined Skills and remote sandbox execution. They are instructions for agents, not human manuals.

## Guides

- [Conventions](conventions.md) — read first: terminology, security boundaries, Skill cache state machine, verification and stop conditions.
- [Skill Authoring Guide](skill-authoring.md) — Skill YAML schema, static resources, `required_env_var` and review rules.
- [Consumer Guide](consumer.md) — MCP tool contracts, session files and backup requirements.
- [Operations Guide](operations.md) — configuration file, dynamic reload, env injection, audit log and lifecycle.

## Service origin and credentials

Infer the service origin from the guide URL or the deployment specified by the user. When `auth_token` or `service_token` is configured, requests to `/mcp` and session-file routes require `Authorization: Bearer <token>`; `/docs` is public. With `service_token`, requests also carry the fixed `x-custos-on-behalf-of` header with the end-user subject. Do not print or commit tokens.

## Verification and stop conditions

Read Conventions before acting. Stop when configuration or Skill intent is unclear, a token cannot be verified, a secret would be placed in a Skill file or prompt, or any verification step fails.
