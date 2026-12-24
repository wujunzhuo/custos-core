# Skill Authoring Guide

Read [Conventions](conventions.md) first. Skills are YAML files under `skills/<skill_id>/`, loaded dynamically by the service.

## Layout

```
skills/<skill_id>/
├── skill.yaml
└── resources/          # optional static files, mirrored into the sandbox
```

`skill.yaml` fields:

| Field | Meaning |
|---|---|
| `skill_id` | Identifier, also the directory name and basename-safe string |
| `name`, `description` | Shown in `list_skills` for selection |
| `system_prompt_snippet` | Centrally managed prompt text served by `get_skill_info` |
| `outline` | List of `{title, guidance}` steps |
| `output_schema` | JSON Schema object for the expected final answer |
| `required_env_var` | List of env names the Skill expects (discovery hint, not an allowlist) |

Unknown fields are rejected. Static resource names are relative POSIX paths without traversal; files are content-addressed in `storage.local_root`.

## Remote Skill env

Private keys do not belong in `skill.yaml`, prompts, static resources or client code. Declare the name in `required_env_var` and set the value in the server configuration `env` section. Custos injects configured env values into each execution only and redacts them best-effort from stdout, stderr and file reads. Standalone mode does not persist execution audits. Scripts must not print or persist these values.

## Review and publication

1. Read the existing Skill YAML and resources before editing.
2. Show the draft (prompt, outline, output schema, resource list, required env names) to the user and wait for review or edits before overwriting.
3. Review scripts individually for sandbox-relative paths, available runtimes and secret handling; adapt them to resource names rather than host absolute paths.
4. After edits, check `get_space_version` and `get_skill_info` to confirm the new version and `updated_at` took effect.

## Stop conditions

Stop and ask when the business rule behind a prompt is unclear, a secret would be embedded in a Skill file, a script needs host-local paths or private executables, or publication is unconfirmed.
