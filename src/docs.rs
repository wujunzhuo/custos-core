//! Rendered agent-facing guides.
//!
//! Guide templates and their default sections are Rust string constants in
//! this file. Every route is rendered on request from the active runtime
//! configuration plus optional host overrides, so changing a config value
//! never leaves the served docs stale.
//!
//! Library hosts reuse [`GUIDES`] and override only the named slots that
//! differ locally via [`GuideVars`] / [`router_from_at`], avoiding duplicated
//! guide bodies.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::config::{
    CoreConfig, DEFAULT_FILE_TTL_SECS, DEFAULT_SANDBOX_TTL_SECS, MAX_SANDBOX_FILE_BYTES,
    MAX_SANDBOX_FILE_COUNT, MEMORY_SESSION_TTL_SECS,
};
use crate::standalone::auth::SERVICE_USER_HEADER;
use crate::standalone::config::StandaloneConfig;

// ---------------------------------------------------------------------------
// Guide skeletons: `{{slot}}` placeholders are filled from active config
// values and optional host overrides.
// ---------------------------------------------------------------------------

pub const INDEX: &str = r#"{{index_title}}

{{index_intro}}

## Guides

{{guide_list}}

## Service origin and credentials

{{origin_and_credentials}}

## Verification and stop conditions

{{index_verification}}
"#;

pub const CONVENTIONS: &str = r#"{{conventions_title}}

{{conventions_intro}}

## Terminology

{{terminology}}

## Resolve service URL and credential

{{resolve_credential}}

## Verification

{{conventions_verification}}

## Stop conditions

{{stop_conditions}}

## Skill discovery cache state machine

{{section_cache_state_machine}}

## Session files and temporary storage

{{section_session_files}}

## Security boundaries

{{section_security_boundaries}}
{{extra_conventions}}"#;

pub const SKILL_AUTHORING: &str = r#"{{skill_authoring_title}}

{{skill_authoring_intro}}

## Layout

{{skill_layout}}

## Remote Skill env

{{section_remote_env}}

## Review and publication

{{review_publication}}

## Stop conditions

{{skill_stop_conditions}}
{{extra_skill_authoring}}"#;

pub const CONSUMER: &str = r#"{{consumer_title}}

{{consumer_intro}}

## MCP tool contracts

{{section_mcp_tools}}

`CUSTOS_CONTEXT` is always injected with server-derived identity and optional `data`.

## Session files

{{consumer_session_files}}

## Direct REST execution

{{direct_run_code}}

## Verification and stop conditions

{{consumer_verification}}
{{extra_consumer}}"#;

pub const OPERATIONS: &str = "{{operations_body}}";

/// Built-in guides as `(path_suffix, template)` pairs.
/// Served under `/docs` by default; hosts may pass another prefix to
/// [`router_from_at`].
pub const GUIDES: &[(&str, &str)] = &[
    ("", INDEX),
    ("/", INDEX),
    ("/index.md", INDEX),
    ("/conventions.md", CONVENTIONS),
    ("/skill-authoring.md", SKILL_AUTHORING),
    ("/consumer.md", CONSUMER),
    ("/operations.md", OPERATIONS),
];

// ---------------------------------------------------------------------------
// Default slot content. Hosts override only the slots whose semantics differ.
// ---------------------------------------------------------------------------

pub const SECTION_INDEX_TITLE: &str = "# Custos Core Agent Guides";
pub const SECTION_INDEX_INTRO: &str = "These guides describe the standalone Custos Core service: one space (`{{space}}`), one YAML configuration file, YAML-defined Skills and remote sandbox execution. They are instructions for agents, not human manuals.";
pub const SECTION_INDEX_GUIDES: &str = r#"- [Conventions](conventions.md) — read first: terminology, security boundaries, Skill cache state machine, verification and stop conditions.
- [Skill Authoring Guide](skill-authoring.md) — Skill YAML schema, static resources, `required_env_var` and review rules.
- [Consumer Guide](consumer.md) — MCP tool contracts, session files and backup requirements.
- [Operations Guide](operations.md) — configuration file, dynamic reload, env injection and lifecycle."#;
pub const SECTION_INDEX_ORIGIN: &str = "Infer the service origin from the guide URL or the deployment specified by the user. When `auth_token` or `service_token` is configured, requests to `/mcp` and session-file routes require `Authorization: Bearer <token>`; `/docs` is public. With `service_token`, requests also carry the fixed `{{service_user_header}}` header with the end-user subject. Do not print or commit tokens.";
pub const SECTION_INDEX_VERIFICATION: &str = "Read Conventions before acting. Stop when configuration or Skill intent is unclear, a token cannot be verified, a secret would be placed in a Skill file or prompt, or any verification step fails.";

pub const SECTION_CONVENTIONS_TITLE: &str = "# Conventions";
pub const SECTION_CONVENTIONS_INTRO: &str =
    "Read this first. These are contracts and state machines, not a script library.";
pub const SECTION_TERMINOLOGY: &str = r#"| Term | Meaning |
|---|---|
| `space` | Single scope from `skill_space_id` in the config file (default `{{space}}`); injected as the server-derived `CUSTOS_CONTEXT.space` |
| `principal` | Server-derived caller identity injected by the host; never taken from request data |
| `sandbox_id` | Selects the persistent microVM; may come from MCP `_meta.session_id`, the tool argument, or be generated |
| `session_id` / `turn_id` | Harness correlation fields from `_meta`, stored separately from `sandbox_id` |
| Skill | YAML-defined prompt, outline, output schema, static resources and `required_env_var` names |
| `CUSTOS_CONTEXT` | Always injected envelope with server-derived `principal_id`, `client_type`, `subject`, `space`, and optional untrusted `data` |"#;
pub const SECTION_RESOLVE_CREDENTIAL: &str = r#"1. Use the deployment origin specified by the user or inferred from the guide URL.
2. If `auth_token` is configured, send `Authorization: Bearer <token>`. If `service_token` is configured, send `Authorization: Bearer <service_token>` plus the fixed `{{service_user_header}}` header carrying the end-user subject; the principal id is derived from `(space, service_key_id, subject)`. Never try another credential type on 401.
3. Space path segments in `/mcp/{space_id}` and `/api/space/{space_id}/...` must equal the configured `skill_space_id`."#;
pub const SECTION_CONVENTIONS_VERIFICATION: &str = r#"- `get_space_version`: non-empty version string; changes after Skill YAML or resource edits.
- `get_skill_info`: check `updated_at`, prompt, outline, output schema, resources and `required_env_var`.
- `run_code`: check `exit_code`, `timed_out` and `session_id`; pass `session_id` back to reuse the sandbox.
- Session files: check `sandbox_path`, `expires_at` and the backup notice."#;
pub const SECTION_CONVENTIONS_STOP: &str = r#"Stop and ask when:

- the deployment origin or token is unclear;
- a 401 persists after checking `auth_token` / `service_token` and the on-behalf-of header;
- a Skill requires a secret that is not configured in server `env`;
- a request would place credentials in a Skill file, prompt or client config;
- verification fails."#;

/// Shared block: discovery cache state machine. Reusable by hosts.
pub const SECTION_CACHE_STATE_MACHINE: &str = r#"Cache per space: version, Skill list, `get_skill_info` by `skill_id` + `updated_at`, timestamp.

1. New turn or cache older than {{cache_ttl_minutes}} minutes: call `get_space_version`.
2. No cached version or version changed: call `list_skills`, replace list and timestamp. Otherwise reuse the cached list.
3. Select a Skill by name/description; call `get_skill_info` only when no cached info exists or `updated_at` changed.
4. Use `read_skill_resource` and `run_code` as needed. Do not call `get_skill_info` every turn when nothing changed."#;

/// Shared block: session files and temporary storage. Reusable by hosts.
pub const SECTION_SESSION_FILES: &str = r#"- `$HOME/uploads` holds uploaded user files; `$HOME/outputs` holds generated outputs. They are host directories bind-mounted into the sandbox and survive sandbox recreation{{session_file_scope}}.
- Memory sessions are created when `run_code` omits `session_id`; their sandbox and files use a fixed, non-configurable {{memory_session_ttl_hours}}-hour sliding TTL. Reusing the returned id keeps the session in memory mode. Caller-supplied persistent session IDs use a {{default_sandbox_ttl_hours}}-hour default sandbox TTL (up to {{max_sandbox_ttl_days}} days) and a {{file_ttl_hours}}-hour file TTL (uploads may set {{min_file_ttl_hours}} hour to {{max_file_ttl_days}} days). Execution and successful read operations refresh persistent sandbox leases; file activity is refreshed by execution, upload and reads. `delete_session_sandbox` does not delete files.
- Always tell the user to download and back up important files; prompts are soft constraints, not a guarantee against automatic deletion."#;

/// Shared block: security boundaries. Reusable by hosts.
pub const SECTION_SECURITY_BOUNDARIES: &str = r#"- `CUSTOS_CONTEXT` identity fields are server-derived; `data` is caller-controlled and untrusted. Never use `data` for identity or authorization.
- Secrets live in the server config `env` section and are injected only for one execution; they are redacted best-effort from stdout, stderr and file reads. Standalone mode does not persist execution audits; a library host may add its own audit sink. Never put credentials in Skill YAML, prompts, static resources or generated files.
- `required_env_var` is a discovery hint, not an allowlist: every configured env value is injected into every run.
- Redaction is best-effort: do not print or persist `CUSTOS_CONTEXT`, env values or tokens."#;

pub const SECTION_SKILL_AUTHORING_TITLE: &str = "# Skill Authoring Guide";
pub const SECTION_SKILL_AUTHORING_INTRO: &str = "Read [Conventions](conventions.md) first. Skills are YAML files under `{{skill_dir_hint}}`, loaded dynamically by the service.";
pub const SECTION_SKILL_LAYOUT: &str = r#"```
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

Unknown fields are rejected. Static resource names are relative POSIX paths without traversal; files are content-addressed in `storage.local_root`, with a {{max_resource_mib}} MiB per-resource cap."#;

/// Shared block: remote Skill env. Reusable by hosts.
pub const SECTION_REMOTE_ENV: &str = r#"Private keys do not belong in `skill.yaml`, prompts, static resources or client code. Declare the name in `required_env_var` and set the value in the server configuration `env` section. Custos injects configured env values into each execution only and redacts them best-effort from stdout, stderr and file reads. Standalone mode does not persist execution audits. Scripts must not print or persist these values."#;

pub const SECTION_REVIEW_PUBLICATION: &str = r#"1. Read the existing Skill YAML and resources before editing.
2. Show the draft (prompt, outline, output schema, resource list, required env names) to the user and wait for review or edits before overwriting.
3. Review scripts individually for sandbox-relative paths, available runtimes and secret handling; adapt them to resource names rather than host absolute paths.
4. After edits, check `get_space_version` and `get_skill_info` to confirm the new version and `updated_at` took effect."#;

pub const SECTION_SKILL_STOP: &str = "Stop and ask when the business rule behind a prompt is unclear, a secret would be embedded in a Skill file, a script needs host-local paths or private executables, or publication is unconfirmed.";

pub const SECTION_CONSUMER_TITLE: &str = "# Consumer Guide";
pub const SECTION_CONSUMER_INTRO: &str =
    "Read [Conventions](conventions.md) first. This guide covers MCP tools and session files.";

/// Shared block: MCP tool contracts. Reusable by hosts.
pub const SECTION_MCP_TOOLS: &str = r#"| Tool | Contract |
|---|---|
| `get_space_version` | Returns the current catalog version string; call at new turn or when cache is older than {{cache_ttl_minutes}} minutes |
| `list_skills` | Returns `skill_id`, `name`, `description`, `updated_at` for published Skills |
| `get_skill_info` | Returns prompt, outline, output schema, `required_env_var`, static resource metadata and `updated_at` |
| `read_skill_resource` | Reads one static resource by `name` and returns its content and metadata |
| `run_code` | Runs a self-contained Bash script; optional `skill_id` auto-syncs that Skill's static resources into `$HOME/resources/<skill_id>/...` on each run. Omitting `session_id` creates a temporary memory session with a fixed {{memory_session_ttl_hours}}h sliding lifetime. Supplying a caller-chosen id on the first call creates a persistent sandbox (default {{default_sandbox_ttl_hours}}h sliding, optional `ttl_seconds` 1s–{{max_sandbox_ttl_days}}d); reusing a generated memory-session id does not promote it |
| `read_sandbox_file` | Reads a generated file by path relative to sandbox `$HOME` (UTF-8 text or base64) |
| `delete_session_sandbox` | Deletes the sandbox on explicit user request to reset the environment; session files are kept |"#;

pub const SECTION_CONSUMER_SESSION_FILES: &str = r#"- `POST /api/space/{space_id}/sandbox/{sandbox_id}/file`: multipart `file` plus optional `ttl_seconds` ({{min_file_ttl_hours}}h–{{max_file_ttl_days}}d for persistent sessions; default {{file_ttl_hours}}h inactivity); writes to `$HOME/uploads/<name>`. Memory-session files use a fixed {{memory_session_ttl_hours}}h sliding TTL. One file is limited to {{max_file_mib}} MiB; the effective request limit is `min(server.body_limit_bytes, server.upload_body_limit_bytes)` (currently {{upload_limit_mib}} MiB for this deployment).
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file`: lists `uploads/` and `outputs/` with `expires_at` and a backup notice.
- `GET /api/space/{space_id}/sandbox/{sandbox_id}/file?path=outputs/<name>`: streams the file and refreshes its inactivity TTL. Only `uploads/` and `outputs/` paths are allowed."#;

pub const SECTION_CONSUMER_VERIFICATION: &str = "Verify `exit_code`, `timed_out`, `session_id`, `updated_at`, and delivered file paths. Stop when Skill selection is ambiguous, a path falls outside `uploads/`/`outputs/`, or a secret would be echoed or placed in a Skill file. Always remind the user that uploaded and generated files are temporary and must be backed up.";

pub const SECTION_DIRECT_RUN_CODE: &str = r#"`POST /api/space/{space_id}/run_code` executes code directly without MCP JSON-RPC, using the same `ExecutionService`, identity injection, resource sync, redaction and audit path as the MCP `run_code` tool. The path space must match the credential's space.

Request JSON: `code` (required self-contained Bash script), optional `skill_id`, `session_id` (selects/reuses a cached sandbox), `ttl_seconds` and `_meta` (harness `session_id`, `turn_id` and context envelope, with the same semantics as MCP `_meta`).

Response is HTTP 200 with `{"ok":true,"data":{...}}` containing `execution_id`, `session_id`, `exit_code`, `timed_out`, `duration_ms`, `stdout`, `stderr` and `output_truncated`. A non-zero `exit_code` or `timed_out` still returns HTTP 200; check those fields rather than the status code. Authentication, space mismatch, malformed bodies and admission errors use the standard `{"ok":false,"msg":...}` error response."#;

pub const SECTION_OPERATIONS: &str = r#"# Operations Guide

Read [Conventions](conventions.md) first. This guide describes configuration, dynamic loading, env injection, operational tracing and lifecycle of the standalone service.

## Configuration

One YAML config file (`config.yaml`, or the path from `CUSTOS_CONFIG`) holds:

| Section | Purpose | Effective value |
|---|---|---|
| `skill_space_id` | Single space scope injected into `CUSTOS_CONTEXT.space` and used for cache/session-file directories | `{{space}}` |
| `skills_dir` | Directory of `skills/<skill_id>/skill.yaml` + `resources/` | `{{skills_dir}}` |
| `auth_token` | Optional shared bearer token for local mode with a fixed principal; `/docs` is public | configured or unset |
| `service_token`, `service_key_id` | Static service token with the fixed `{{service_user_header}}` header for per-subject principals; takes precedence over `auth_token` | configured or unset |
| `env` | Server-side Skill env values injected into each execution only | count: {{env_count}} |
| `profile` | Optional `cpus`, `memory_mib`, `timeout_secs` overrides | `{{profile_summary}}` |
| `server`, `sandbox`, `storage`, `logging` | Listener, sandbox limits/lifecycle, local blobs and tracing | see below |

Current request-body limits (effective route minimums): MCP {{mcp_limit_mib}} MiB ({{mcp_body_limit_bytes}} bytes), uploads {{upload_limit_mib}} MiB ({{upload_body_limit_bytes}} bytes), hard ceiling {{body_limit_mib}} MiB ({{body_limit_bytes}} bytes). MCP client call timeout: {{mcp_timeout_secs}}s. Max resource size: {{max_resource_mib}} MiB under `{{resource_prefix}}`.

The hard ceiling is `server.body_limit_bytes`; `server.mcp_body_limit_bytes` applies to MCP JSON requests and `server.upload_body_limit_bytes` applies to multipart uploads. The effective limit for each route is the smaller of its route limit and the hard ceiling. Raise the hard ceiling and upload limit together if a deployment needs larger uploads.

## Dynamic Skill loading

A directory signature over all `skill.yaml` and resource files is checked on each catalog call. Any add, edit or delete is picked up without restart, and `get_space_version` advances. Resource bytes are stored content-addressed under `storage.local_root` (`{{local_root}}`).

## Lifecycle and logging

- The standalone binary does not persist execution logs. It emits operational tracing only; library hosts may provide their own `AuditSink` implementation.
- Reaper runs every {{reaper_interval_minutes}} minutes: running/paused sandboxes idle beyond `idle_stop_minutes` (effective {{idle_stop_minutes}} minutes) stop to release memory; memory sessions expire after a fixed {{memory_session_ttl_hours}}-hour sliding TTL, while persistent sandboxes use `ttl_seconds` (default {{default_sandbox_ttl_hours}} hours, maximum {{max_sandbox_ttl_days}} days). Persistent execution/read activity renews the sandbox lease; stopped sandboxes over per-principal ({{max_sandboxes_per_principal}}) / per-space ({{max_sandboxes_per_space}}) caps are deleted, and admission may reclaim idle sandboxes beyond {{sandbox_eviction_idle_minutes}} minutes.
- Session files under `$HOME/uploads` and `$HOME/outputs` survive sandbox recreation. Memory-session files share the fixed {{memory_session_ttl_hours}}-hour sliding TTL; persistent sessions default to {{file_ttl_hours}} hours, with upload overrides from {{min_file_ttl_hours}} hour to {{max_file_ttl_days}} days. Execution, upload and read activity renew file TTLs. Per-principal ({{max_file_bytes_per_principal_gib}} GiB) and per-space ({{max_file_bytes_per_space_gib}} GiB) byte caps apply.

## Verification and stop conditions

Verify config parses, `get_space_version` and `list_skills` reflect YAML edits, `run_code` sees configured env without echoing it, and output/file reads apply best-effort redaction. Stop when credentials appear in config paths shared with clients, env values are printed by a script, or file lifecycle expectations conflict with backup requirements."#;

/// Named slots exposed to hosts composing custom guides.
pub const SECTIONS: &[(&str, &str)] = &[
    ("index_title", SECTION_INDEX_TITLE),
    ("index_intro", SECTION_INDEX_INTRO),
    ("guide_list", SECTION_INDEX_GUIDES),
    ("origin_and_credentials", SECTION_INDEX_ORIGIN),
    ("index_verification", SECTION_INDEX_VERIFICATION),
    ("conventions_title", SECTION_CONVENTIONS_TITLE),
    ("conventions_intro", SECTION_CONVENTIONS_INTRO),
    ("terminology", SECTION_TERMINOLOGY),
    ("resolve_credential", SECTION_RESOLVE_CREDENTIAL),
    ("conventions_verification", SECTION_CONVENTIONS_VERIFICATION),
    ("stop_conditions", SECTION_CONVENTIONS_STOP),
    ("section_cache_state_machine", SECTION_CACHE_STATE_MACHINE),
    ("section_session_files", SECTION_SESSION_FILES),
    ("section_security_boundaries", SECTION_SECURITY_BOUNDARIES),
    ("skill_authoring_title", SECTION_SKILL_AUTHORING_TITLE),
    ("skill_authoring_intro", SECTION_SKILL_AUTHORING_INTRO),
    ("skill_layout", SECTION_SKILL_LAYOUT),
    ("section_remote_env", SECTION_REMOTE_ENV),
    ("review_publication", SECTION_REVIEW_PUBLICATION),
    ("skill_stop_conditions", SECTION_SKILL_STOP),
    ("consumer_title", SECTION_CONSUMER_TITLE),
    ("consumer_intro", SECTION_CONSUMER_INTRO),
    ("section_mcp_tools", SECTION_MCP_TOOLS),
    ("consumer_session_files", SECTION_CONSUMER_SESSION_FILES),
    ("consumer_verification", SECTION_CONSUMER_VERIFICATION),
    ("direct_run_code", SECTION_DIRECT_RUN_CODE),
    ("operations_body", SECTION_OPERATIONS),
];

// ---------------------------------------------------------------------------
// Rendering and routes
// ---------------------------------------------------------------------------

/// Template values keyed by placeholder name. The same type serves as an
/// override map; override values take precedence over config-derived values.
#[derive(Clone, Debug, Default)]
pub struct GuideVars {
    values: BTreeMap<String, String>,
}

impl GuideVars {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl ToString) -> &mut Self {
        self.values.insert(key.into(), value.to_string());
        self
    }

    /// Render a template against the current values and store it under `key`.
    pub fn set_rendered(&mut self, key: impl Into<String>, template: &str) -> &mut Self {
        let rendered = render(template, self, &GuideVars::new());
        self.set(key, rendered)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// Copy all values from `other`, overwriting matching keys.
    pub fn merge(&mut self, other: &GuideVars) {
        for (key, value) in other.iter() {
            self.values.insert(key.to_string(), value.to_string());
        }
    }

    /// Build all non-secret guide values from the active core configuration.
    pub fn from_core(config: &CoreConfig) -> Self {
        let mut vars = Self::new();
        vars.set("space", "<skill_space_id>");
        vars.set("service_user_header", SERVICE_USER_HEADER);
        vars.set("skill_dir_hint", "skills/<skill_id>/");
        vars.set("session_file_scope", "");
        vars.set("cache_ttl_minutes", "15");
        vars.set("reaper_interval_minutes", "30");
        vars.set(
            "default_sandbox_ttl_hours",
            (DEFAULT_SANDBOX_TTL_SECS / 3600).to_string(),
        );
        vars.set("max_sandbox_ttl_days", "7");
        vars.set(
            "memory_session_ttl_hours",
            (MEMORY_SESSION_TTL_SECS / 3600).to_string(),
        );
        vars.set("file_ttl_hours", (DEFAULT_FILE_TTL_SECS / 3600).to_string());
        vars.set("min_file_ttl_hours", "1");
        vars.set("max_file_ttl_days", "14");
        vars.set("max_file_mib", mib(MAX_SANDBOX_FILE_BYTES));
        vars.set("max_sandbox_file_count", MAX_SANDBOX_FILE_COUNT.to_string());
        vars.set(
            "max_file_bytes_per_principal_gib",
            gib(config.sandbox.max_file_bytes_per_principal),
        );
        vars.set(
            "max_file_bytes_per_space_gib",
            gib(config.sandbox.max_file_bytes_per_space),
        );
        vars.set(
            "idle_stop_minutes",
            (config.sandbox.idle_stop().as_secs() / 60).to_string(),
        );
        vars.set(
            "max_sandboxes_per_principal",
            config.sandbox.max_sandboxes_per_principal.to_string(),
        );
        vars.set(
            "max_sandboxes_per_space",
            config.sandbox.max_sandboxes_per_space.to_string(),
        );
        vars.set(
            "sandbox_eviction_idle_minutes",
            config.sandbox.sandbox_eviction_idle_minutes.to_string(),
        );
        vars.set(
            "body_limit_bytes",
            config.server.body_limit_bytes.to_string(),
        );
        vars.set("body_limit_mib", mib(config.server.body_limit_bytes));
        vars.set(
            "mcp_body_limit_bytes",
            config.server.mcp_body_limit_bytes.to_string(),
        );
        vars.set(
            "mcp_limit_mib",
            mib(config
                .server
                .body_limit_bytes
                .min(config.server.mcp_body_limit_bytes)),
        );
        vars.set(
            "upload_body_limit_bytes",
            config.server.upload_body_limit_bytes.to_string(),
        );
        vars.set(
            "upload_limit_mib",
            mib(config
                .server
                .body_limit_bytes
                .min(config.server.upload_body_limit_bytes)),
        );
        vars.set(
            "mcp_timeout_secs",
            (config.server.mcp_timeout_ms / 1000).to_string(),
        );
        vars.set("max_resource_mib", mib(config.storage.max_resource_bytes));
        vars.set("resource_prefix", config.storage.resource_prefix.clone());
        vars.set("local_root", config.storage.local_root.to_string_lossy());
        vars.set("skills_dir", "skills");
        vars.set("env_count", "0");
        vars.set("profile_summary", "none");
        vars.set("extra_conventions", "");
        vars.set("extra_skill_authoring", "");
        vars.set("extra_consumer", "");

        for &(key, section) in SECTIONS {
            vars.set_rendered(key, section);
        }
        vars
    }

    /// Build values from the active standalone service configuration.
    pub fn from_standalone(config: &StandaloneConfig) -> Self {
        let mut vars = Self::from_core(&config.core);
        vars.set("space", config.skill_space_id.clone());
        vars.set("skills_dir", config.skills_dir.to_string_lossy());
        vars.set("env_count", config.env.len().to_string());
        let profile = [
            config.profile.cpus.map(|cpus| format!("cpus={cpus}")),
            config
                .profile
                .memory_mib
                .map(|mem| format!("memory_mib={mem}")),
            config
                .profile
                .timeout_secs
                .map(|secs| format!("timeout_secs={secs}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        vars.set(
            "profile_summary",
            if profile.is_empty() {
                "none"
            } else {
                profile.as_str()
            },
        );
        // Standalone rendering is done after space/env/profile overrides so
        // slot defaults reflect the active configuration.
        for &(key, section) in SECTIONS {
            vars.set_rendered(key, section);
        }
        vars
    }
}

fn mib(bytes: usize) -> String {
    let m = 1024 * 1024;
    if bytes.is_multiple_of(m) {
        (bytes / m).to_string()
    } else {
        format!("{:.2}", bytes as f64 / m as f64)
    }
}

fn gib(bytes: usize) -> String {
    let g = 1024 * 1024 * 1024;
    if bytes.is_multiple_of(g) {
        (bytes / g).to_string()
    } else {
        format!("{:.2}", bytes as f64 / g as f64)
    }
}

/// Substitute `{{key}}` placeholders in a single pass. Overrides win over
/// config-derived values; unknown keys stay visible so tests catch typos.
pub fn render(template: &str, vars: &GuideVars, overrides: &GuideVars) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str("{{");
            out.push_str(after);
            return out;
        };
        let key = after[..end].trim();
        match overrides.get(key).or_else(|| vars.get(key)) {
            Some(value) => out.push_str(value),
            None => {
                out.push_str("{{");
                out.push_str(key);
                out.push_str("}}");
            }
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Render templates into `(route_path, markdown)` pairs.
pub fn render_guides(
    prefix: &str,
    templates: &[(&'static str, &'static str)],
    vars: &GuideVars,
    overrides: &GuideVars,
) -> Vec<(String, String)> {
    templates
        .iter()
        .map(|(suffix, template)| {
            (
                format!("{prefix}{suffix}"),
                render(template, vars, overrides),
            )
        })
        .collect()
}

#[derive(Clone)]
struct DocsState {
    vars: Arc<GuideVars>,
    overrides: Arc<GuideVars>,
}

/// Routes serving rendered guides as `text/markdown` under `prefix`.
/// Hosts can pass [`GUIDES`] plus their own templates and override only the
/// slots whose semantics differ locally.
pub fn router_from_at(
    prefix: &str,
    templates: &[(&'static str, &'static str)],
    vars: GuideVars,
    overrides: GuideVars,
) -> Router<()> {
    let state = DocsState {
        vars: Arc::new(vars),
        overrides: Arc::new(overrides),
    };
    let mut router = Router::new();
    for &(suffix, template) in templates {
        let path = format!("{prefix}{suffix}");
        router = router.route(
            &path,
            get(move |State(state): State<DocsState>| async move {
                markdown_document(render(template, &state.vars, &state.overrides))
            }),
        );
    }
    router.with_state(state)
}

/// Built-in guide routes under `/docs` rendered from default config values.
pub fn router() -> Router<()> {
    router_with(
        GuideVars::from_core(&CoreConfig::default()),
        GuideVars::new(),
    )
}

/// Built-in guide routes under `/docs` rendered from the active configuration.
pub fn router_with(vars: GuideVars, overrides: GuideVars) -> Router<()> {
    router_from_at("/docs", GUIDES, vars, overrides)
}

fn markdown_document(content: String) -> Response {
    (
        [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
        content,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    use super::*;

    #[test]
    fn all_builtin_guides_render_without_placeholders() {
        let vars = GuideVars::from_standalone(&StandaloneConfig::default());
        for (path, markdown) in render_guides("/docs", GUIDES, &vars, &GuideVars::new()) {
            assert!(!markdown.contains("{{"), "unresolved placeholder in {path}");
            assert!(markdown.starts_with("# "), "missing title in {path}");
        }
    }

    #[test]
    fn config_changes_reflect_in_rendered_guides() {
        let mut core = crate::config::CoreConfig::default();
        core.server.mcp_body_limit_bytes = 4 * 1024 * 1024;
        core.sandbox.idle_stop_minutes = Some(45);
        let config = StandaloneConfig {
            skill_space_id: "custom_space".into(),
            core,
            ..StandaloneConfig::default()
        };
        let docs = render_guides(
            "/docs",
            GUIDES,
            &GuideVars::from_standalone(&config),
            &GuideVars::new(),
        );
        let ops = &docs
            .iter()
            .find(|(path, _)| path == "/docs/operations.md")
            .unwrap()
            .1;
        assert!(ops.contains("`custom_space`"));
        assert!(ops.contains("MCP 4 MiB"));
        assert!(ops.contains("effective 45 minutes"));
    }

    #[test]
    fn overrides_allow_local_section_deltas() {
        let mut vars = GuideVars::from_core(&CoreConfig::default());
        vars.set("index_title", "# Local Agent Guides");
        vars.set_rendered("section_session_files", "- Local file rules.");
        let docs = render_guides("/docs", GUIDES, &vars, &GuideVars::new());
        let index = &docs
            .iter()
            .find(|(path, _)| path == "/docs/index.md")
            .unwrap()
            .1;
        assert!(index.starts_with("# Local Agent Guides"));
        let conventions = &docs
            .iter()
            .find(|(path, _)| path == "/docs/conventions.md")
            .unwrap()
            .1;
        assert!(conventions.contains("- Local file rules."));
    }

    #[tokio::test]
    async fn docs_routes_serve_rendered_markdown() {
        let vars = GuideVars::from_standalone(&StandaloneConfig::default());
        let router = router_with(vars, GuideVars::new());
        for (path, marker) in [
            ("/docs", "# Custos Core Agent Guides"),
            ("/docs/", "# Custos Core Agent Guides"),
            ("/docs/index.md", "# Custos Core Agent Guides"),
            ("/docs/conventions.md", "# Conventions"),
            ("/docs/skill-authoring.md", "# Skill Authoring Guide"),
            ("/docs/consumer.md", "# Consumer Guide"),
            ("/docs/operations.md", "# Operations Guide"),
        ] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/markdown; charset=utf-8",
                "{path}"
            );
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(body.contains(marker), "{path}");
            assert!(!body.contains("{{"), "{path}");
        }
    }
}
