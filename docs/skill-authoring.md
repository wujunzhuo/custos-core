# Skill Authoring Guide

You are an agent working for a Custos space administrator. Use this guide to create a Skill from a requirement or convert a Skill from a local directory into a reviewable draft. Do not publish or overwrite a remote Skill without authorization; after review, use the [Admin Guide](admin.md) to publish.

Read the [Custos Conventions](conventions.md) first for shared terminology, credential rules, stop conditions, and verification. For customer backend/frontend integration, see the [Integration Guide](integration.md).

## Role and scope

- Output artifacts: `.custos-draft/<skill_id>/<skill_id>.remote.json` and optional `static/`.
- Default draft location: `.custos-draft/<skill_id>/` in the current project. Do not overwrite the source directory or existing published resources.
- Read-only inspection of a user-identified local directory is allowed. Do not execute untrusted local scripts; if execution is necessary to understand behavior, explain the risk and get explicit permission first.
- A draft is not a publication. Show it to the user and wait for review or edits.

## Inputs and preconditions

Resolve from the current request and conversation:

- the Skill purpose, target user, workflow, inputs, outputs, and boundaries;
- the local directory to convert, if any;
- any environment-variable names the Skill needs (never values);
- required static files and their logical resource paths.

Ask a focused question only when an unresolved business rule would materially change the result. Do not ask the user to paste secrets.

## Procedure

### 1. Create from a requirement

1. Analyze the target user, scenario, inputs, workflow, outputs, and boundaries.
2. Implement the one capability the user requested; prefer a small, coherent Skill over unrelated abilities.
3. Put stable workflow guidance in `system_prompt_snippet`; move long procedures, templates, examples, and executable logic into `static/` and refer to them by logical path.
4. Define a useful output format; use `output_schema` when structured output helps, otherwise `{}`.
5. Validate the draft and hand the complete draft to the user for review.

### 2. Convert a local Skill

1. Inspect only the directory the user identified. Read `SKILL.md` including frontmatter, scripts, references, assets, and relevant dependency files. List files before deciding what belongs in the remote Skill.
2. Summarize purpose, workflow, inputs/outputs, dependencies, environment variables, file references, and side effects. Call out missing information or behavior that may change during conversion. Do not silently remove behavior whose importance is unclear.
3. Copy needed resources to `static/` preserving useful relative paths. Exclude caches, version-control directories, installed dependencies, and unrelated files. Preserve binary assets unchanged.
4. Review scripts individually. Do not assume the remote sandbox has the source machine's absolute paths, installed packages, or private executables. Adapt scripts to resource names, sandbox-relative paths, and available runtimes.
5. Distill the workflow into concise dynamic instructions; move long documentation, references, templates, and code into static files.
6. Validate the draft and present the migration summary, differences, required env-variable names, JSON, and static file tree for review.

## Skill definition format

`<skill_id>.remote.json` contains exactly these seven fields:

| Field | Type | Constraint |
|---|---|---|
| `skill_id` | string | 1–64 chars; lowercase letters/digits separated by single hyphens, e.g. `paper-literature-review` |
| `name` | string | at most 128 chars |
| `description` | string | at most 2,000 chars |
| `system_prompt_snippet` | string | at most 32,000 chars; only Skill-specific workflow and rules |
| `outline` | array | at most 32 items; `title` ≤128 chars, optional `guidance` ≤2,000 chars; use `[]` if none |
| `output_schema` | object | JSON object; use `{}` when no structured output is needed |
| `required_env_var` | array | at most 32 names matching `[A-Z_][A-Z0-9_]*` |

## Product and runtime design

### Instructions and static resources

- Keep `system_prompt_snippet` focused; use it for decision rules, workflow steps, resource selection, and output requirements.
- When guidance becomes long, move detailed procedures and templates into static files. State **when to read each file and how to use it**; do not inline entire documents or source files.
- Read static resources on demand with logical names such as `resources/references/policy.md`; ensure every referenced path exists.
- Deterministic, repetitive, data-heavy work is better implemented as a script. The sandbox provides Python 3 and Node.js; prefer `uv` and `pnpm`. Scripts should validate inputs, handle errors, and write outputs at predictable relative paths.
- Do not make scripts depend on the administrator's machine, absolute host paths, local home layout, or undeclared executables.

### Environment variables and credentials

- Declare the names of env variables the Skill actually needs in `required_env_var`. Values are never part of the Skill artifacts.
- Never put API keys, tokens, passwords, connection strings, private keys, or real private data in JSON, prompts, static resources, examples, source files, ZIPs, or terminal output.
- In the draft summary, list only each variable name and its purpose, never its value.
- Configure sensitive values as encrypted space env values through the Admin Guide. `required_env_var` is a discovery hint returned by `get_skill_info`, not an allowlist: every active space env value is injected into every run, including skill-less runs. Use plaintext values only for non-sensitive configuration.

### Per-user identity and backend credentials

Apply Conventions § Security boundaries. Custos injects `CUSTOS_CONTEXT` into every `run_code` execution, including skill-less runs. Its identity fields are server-derived; `data` is caller-supplied, optional, and untrusted.

For a Skill that queries user-scoped backend data:

- Use `space` + `principal_id` as the lookup key. `principal_id` is stable and server-derived; `subject` is display/filter metadata and may repeat.
- Read backend credentials from encrypted space env values; declare their names in `required_env_var`.
- Validate `CUSTOS_CONTEXT.data` as ordinary input; use it only for request parameters, never for identity or authorization.
- If `data` is null, continue with non-user-specific behavior or fail with a clear message. Never guess an identity from a prompt, tool argument, or sandbox id.
- The JWT, consumer key, or service key used to authenticate MCP is never injected into the sandbox. Do not ask the user for it and do not try to pass it through `data`.
- Keep identity values and credentials out of stdout, stderr, prompts, static resources, and generated files. Redaction is best-effort, not a security boundary.

For a full backend/frontend implementation, use the [Integration Guide](integration.md).

### Business safety and resources

- For actions that write, delete, send messages, spend money, change permissions, or affect external systems, define the target and impact clearly. Prefer preview/draft behavior; do not perform irreversible actions without user authorization.
- Use safe relative POSIX paths for static resources: no absolute paths, `..`, or empty segments. Limits are 256 files, 10 MB per file, and 100 MB total.
- Copy binary resources unchanged; do not decode or rewrite them as text.
- Check for missing prompt/resource references, undeclared env variables, hard-coded credentials, and dependencies on source-machine paths.

## Pre-review validation

Validate the draft in its temporary directory and report:

1. JSON parses and contains exactly the required fields with correct types.
2. Skill id, field lengths, outline limits, and env names satisfy the contract.
3. Static resource paths are safe and unique; count and size limits are met.
4. Every resource named by the prompt exists; scripts document their inputs, dependencies, env variables, and output paths.
5. No credentials, `.env` files, unintended personal data, absolute paths, or irrelevant files are present.
6. For a conversion, the user is told what was not migrated, excluded, or changed.

## Handoff and stop conditions

Show the user the Skill's purpose, expected inputs/outputs, draft directory, full JSON, static file tree with purposes and sizes, required env-variable names (never values), checks passed, and unresolved questions.

Stop and ask before:

- overwriting an existing local draft or source directory;
- requesting a secret value in chat;
- running an untrusted local script;
- publishing or overwriting a remote Skill.

After the user authorizes publication, follow the [Admin Guide](admin.md). A request to create or convert alone does not imply permission to publish.
