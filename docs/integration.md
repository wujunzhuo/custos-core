# Custos Integration Guide

You are an agent helping a customer connect their own backend and frontend to Custos. Use this guide when the customer has a user system and a data API, and wants published Skills to query user-specific data. Do not name any specific customer in your output.

Read the [Custos Conventions](conventions.md) first. It is authoritative for credentials, identity, stop conditions, verification, cache behavior, and security boundaries. Use the [Admin Guide](admin.md) to configure the space, the [Skill Authoring Guide](skill-authoring.md) to write the Skill, and the [Consumer Guide](consumer.md) to install MCP for an agent tool.

## Role and scope

- Customer backend: holds signing keys or service keys, maps users to data, authorizes requests.
- Customer frontend / agent: obtains a credential and configures MCP; it never holds private keys or service keys.
- Skill: runs in the sandbox, reads `CUSTOS_CONTEXT`, and calls the customer backend with an encrypted env credential.

Only implement code the customer is authorized to change. Never print or persist secrets, tokens, keys, or raw backend responses.

## Choose an identity mode

| Mode | Who calls MCP | Credential location | Use when |
|---|---|---|---|
| Self-signed JWT | agent/frontend calls MCP directly | backend holds private key; Custos holds uploaded public key | the customer's user system signs short-lived tokens for end users |
| Service key (`ssk_`) | customer backend calls or proxies data-plane requests | backend holds `ssk_`; supplies `X-Custos-On-Behalf-Of` | a trusted backend acts for users and the agent should not hold the credential |

Prefer JWT for a direct agent integration. Use a service key only when the backend is the caller. Both modes are configured in the Admin Guide.

## Inputs and preconditions

Resolve from the customer's request and existing context:

- service URL and `skill_space_id`;
- which identity mode to use;
- the customer's stable user id field (`sub` or on-behalf-of value);
- the backend API base URL and the env-var name that will hold its credential;
- the target agent tool and frontend framework, if generating frontend code.

Ask for missing values only when they materially change the code. Never ask for a private key or token in ordinary chat; use the customer's secure credential mechanism.

## Backend responsibilities

### JWT mode

1. The administrator uploads a public key and algorithm (`RS256`, `PS256`, or `ES256`) through the Admin Guide. The private key stays in the backend.
2. Expose an endpoint that issues a short-lived token for the currently authenticated user:
   - `sub`: stable customer user id, at most 256 characters;
   - `space`: target `skill_space_id`;
   - `exp` / `nbf`: optional, interpreted by the signer;
   - `kid` and `aud`: ignored by Custos, do not rely on them.
3. Return the token only to the authenticated frontend user. Do not log, commit, or print it.
4. Keep a mapping from `sub` to the user record so the backend can authorize data access independently.

### Service key mode

1. The administrator issues an `ssk_` key through the Admin Guide; it stays in the backend.
2. Every data-plane request includes `X-Custos-On-Behalf-Of: <end-user id>`.
3. The backend maps the on-behalf-of id to its user record and authorizes each request.
4. Rotating the service key moves users to new sandboxes; plan before revocation.

## Frontend and agent responsibilities

1. Obtain a token from the customer backend; never handle private keys or service keys in the frontend.
2. Follow the Consumer Guide to fetch `/api/space/{space_id}/mcp-config?agent=<agent>`, set `key_env`, merge only that entry, and restart/reload the agent tool.
3. Pass extra business parameters through MCP `_meta.vivgrid/context` (or legacy `_meta.context`) when needed. `data` is optional and is not required for identity.
4. Verify with `/api/me`, `list_skills`, and the agent tool's tool list before running a Skill.

## What the sandbox receives

Every `run_code` execution injects `CUSTOS_CONTEXT` as JSON:

- `principal_id`: stable, space-scoped id derived by Custos; `(space, sub)` for JWT, `(space, service_key_id, on_behalf_subject)` for a service key;
- `client_type`: `0` consumer key, `1` JWT, `2` service key;
- `subject`: display subject; `sub` for JWT, on-behalf-of id for a service key; metadata only;
- `space`: the `skill_space_id` scoping the call;
- `data`: caller-supplied parameters from MCP `_meta`, or `null`.

The JWT, consumer key, and service key are never injected. Identity fields cannot be forged by the caller; `data` is untrusted. See Conventions § Terminology and § Security boundaries for exact names.

## Skill-side data access pattern

1. Configure the customer's backend API credential as an encrypted space env value through the Admin Guide.
2. Declare its name in `required_env_var`. Remember it is a discovery hint, not an allowlist.
3. In the Skill script, read `CUSTOS_CONTEXT` and use `space` + `principal_id` as the user key for backend queries.
4. Use `subject` for display/filtering only; validate `data` as ordinary input; never use it for identity or authorization.
5. Let the backend perform its own authorization against its user mapping. `principal_id` identifies a caller but does not grant permissions.
6. Keep identity, env values, tokens, and backend responses out of stdout, stderr, prompts, static resources, and generated files. Redaction is best-effort.

## Customer-specific security rules

Conventions § Security boundaries is authoritative. Additionally:

- private keys and service keys must not appear in frontend code, agent config, prompts, static resources, or version control;
- JWT claims must include `sub` and `space`; expiry should be short; do not rely on `kid`/`aud`;
- MCP URL must be `/mcp/<space_id>` and the credential supplied only through Authorization/env;
- `CUSTOS_CONTEXT.data == null` or invalid `data` must be handled without guessing identity;
- treat service-key rotation as a sandbox move, not an in-place credential refresh.

**Recommended flow:** frontend authenticates user → backend issues short-lived JWT (or calls Custos with `ssk_` and on-behalf-of) → agent configures MCP with that credential → Skill reads server-derived `CUSTOS_CONTEXT` and calls the backend with an encrypted env credential → backend authorizes by `space` + `principal_id` and returns only that user's data.

## Verification and review checklist

Before reporting an integration complete:

- no private key, service key, JWT, or backend token in frontend code, agent config, prompts, static resources, or logs;
- JWT claims include `sub` and `space` with short expiry; or service key calls include on-behalf-of;
- MCP URL is `/mcp/<space_id>`; credential is only in Authorization/env;
- backend credential is an encrypted space env value declared in `required_env_var`;
- Skill uses `space` + `principal_id`, treats `subject` as metadata and `data` as untrusted;
- backend performs its own user authorization;
- scripts handle `data == null` and invalid `data`;
- no sensitive values are printed or persisted;
- `/api/me`, `list_skills`, and one `run_code` call succeed after setup.

## Stop conditions

Stop and ask when the identity mode is unclear, the frontend would need to hold a private key or service key, the backend cannot authorize by user, a secure credential store is unavailable, or any verification step fails.

## References

- [Admin Guide](admin.md) — JWT public keys, service keys, encrypted env values, Skills.
- [Skill Authoring Guide](skill-authoring.md) — per-user identity rules for Skill authors.
- [Consumer Guide](consumer.md) — bootstrap and MCP installation for supported agent tools.
- [Conventions](conventions.md) — shared terminology and security rules.
