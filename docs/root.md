# Custos Root Guide

You are an agent helping a platform operator manage Custos skill spaces. Use this guide only for root-level operations. Read [Conventions](conventions.md) first.

## Role and scope

- Credential: `rsk_` root key.
- Endpoints: `/root/me`, `/root/skill_space`, `DELETE /root/skill_space/{id}`.
- Cannot manage Skills, call `/api/admin/*`, `/api/space/*`, or MCP. Use [Admin](admin.md) after a space exists.
- List/identify are read-only. Delete is destructive and requires explicit confirmation of the exact space id.

## Inputs and preconditions

Follow Conventions § Resolve service URL, credential, and space. Load the `rsk_` key from the exact user-specified path or secure handle; never print it. The operator provisions it with `custos root-key --name ops`, shown once, stored in a git-ignored private file such as `./keys/root`.

## Procedure

1. **Identify credential** — `GET /root/me`; returns root `id` and `name`. Confirm the key is usable before mutation.
2. **List spaces** — `GET /root/skill_space`; supports `limit` (1–200, default 20), `offset` (last id), `id` descending order. Check for an existing space before creating, especially after a network interruption.
3. **Create space** — `POST /root/skill_space` with `{name, admin_subject}`. Resolve both from the user request; do not hard-code demo values. If the name already exists, report it and ask whether to use it. The response contains `data.skill_space.id` and one-time `data.manager_key`. Save the manager key to a new, restrictive-permission file under `keys/`; never overwrite an existing file, never print the response, and keep only the non-secret space id in context. Treat the manager key as unrecoverable; if saving fails, recover from active secure context or contact the operator instead of creating another space.
4. **Delete space** — `DELETE /root/skill_space/{id}` with the exact id from context or list. Confirm unless the request explicitly confirms deletion. Deletion soft-deletes credentials, Skills, resources, env values, and profiles; local sandbox state is not immediately removed.

## Verification and stop conditions

- After create: list shows the space; manager key file exists with restrictive permissions; final response includes only space id and file path.
- After delete: list no longer contains the id.
- Stop when the key is unusable, the requested name already exists without explicit authorization, the delete target is unresolved, or confirmation is missing.
- `403`: check root key and service origin; do not try other keys. `404`: verify the id; do not infer deleted versus never-created.

Continue with the one-time manager key using [Admin](admin.md); never echo it to hand off.
