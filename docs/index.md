# Custos Agent Guides

Use Custos directly from a local agent. Start here, route the request to the right guide, and read the Conventions before acting. These guides are instructions for agents, not human manuals: reuse context, avoid asking for known values, verify changes, and never expose credentials.

## Guides

- [Conventions](conventions.md) — read first: terminology, credential handling, stop conditions, verification, Skill cache state machine, and security boundaries.
- [Root Guide](root.md) — use an `rsk_` root key to list, create, and delete skill spaces; securely save the space's manager key.
- [Admin Guide](admin.md) — use an `smk_` manager key to manage Skills, resources, encrypted env, keys, profiles, and audit logs.
- [Skill Authoring Guide](skill-authoring.md) — create or convert a Skill into a reviewable JSON + `static/` draft.
- [Consumer Guide](consumer.md) — use a `csk_` key or JWT to discover Skills, install the optional bootstrap Skill, configure MCP, and call MCP tools.
- [Integration Guide](integration.md) — build customer backend/frontend code that signs JWTs or uses a service key and enables user-scoped Skill queries.

## Typical end-to-end workflow

1. The platform operator provides a root key. Follow Root to create a skill space and save the one-time manager key.
2. Follow Admin and Skill Authoring to prepare, review, and publish a Skill; configure encrypted env values and issue consumer keys or JWT public keys.
3. Follow Consumer to optionally install the generic bootstrap Skill and merge the MCP configuration for the chosen agent tool.
4. The agent uses MCP tools to discover Skills, load details, run code, and deliver generated files. Follow Conventions § Skill discovery cache state machine.
5. For a customer application that signs tokens or queries user data, follow Integration after Admin and before Consumer.

## Service and credentials

When these guides are fetched from `https://skill.vivgrid.com/docs/`, the service origin is `https://skill.vivgrid.com`. Otherwise infer the origin from the guide URL or use the deployment already specified by the user.

Conventions § Resolve service URL, credential, and space is the single source for credential handling. Reuse known ids, paths, env names, and secure handles from the current context. Never print or commit root, manager, consumer, service, or JWT credentials; keep local key files in a git-ignored `keys/` directory with restrictive permissions.

## Example requests

> Read the Custos guides at `https://skill.vivgrid.com/docs/`, starting with Conventions. Use my local `./keys/root` key to create a `demo-space`, save the manager key under `./keys/`, publish one Skill that calls `<service>` with `<token>` as an encrypted env value, issue separate consumer keys for Alice and Bob, and configure my WorkBuddy with Alice's key. Show me the Skill draft before publishing and confirm before any overwrite or destructive action.

> I am integrating my own user system with Custos. Use Conventions and the Integration Guide to generate backend code that signs short-lived JWTs with `sub` and `space`, frontend code that configures MCP for Codex, and a Skill that queries my backend by `space` + `principal_id` using an encrypted env credential. Do not put signing keys in the frontend or generated Skill files.

The agent should read Conventions first, then follow the referenced role guides in order: [Root](root.md) → [Admin](admin.md) and [Skill Authoring](skill-authoring.md) → [Consumer](consumer.md). Add [Integration](integration.md) for customer backend/frontend work.
