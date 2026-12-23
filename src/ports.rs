//! Data and audit ports implemented by the host (closed-source shim or an
//! open-source single-tenant deployment). The core never touches a database,
//! key store or multi-tenant account system directly.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::config::SandboxConfig;
use crate::error::Result;
use crate::model::{ClientType, ExecutionResult, OutlineItem, ResourceInfo, SkillSpace};
use crate::sandbox::SandboxSpec;

/// Values resolved for one execution, split so only `sensitive` values are
/// redacted from sandbox output and audit records.
#[derive(Clone, Debug, Default)]
pub struct ResolvedEnv {
    pub values: HashMap<String, String>,
    pub sensitive: Vec<String>,
}

/// Authenticated caller handed to the core by the host's auth layer.
/// Identity is always derived server-side; `subject` is display/filter metadata.
#[derive(Clone, Debug)]
pub struct ConsumerPrincipal {
    pub id: String,
    pub skill_space_id: String,
    pub subject: String,
    pub client_type: ClientType,
}

#[derive(Clone, Debug)]
pub struct SkillMeta {
    pub skill_id: String,
    pub name: String,
    pub description: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct SkillInfo {
    pub skill_id: String,
    pub name: String,
    pub description: String,
    pub system_prompt_snippet: String,
    pub outline: Vec<OutlineItem>,
    pub output_schema: Value,
    pub required_env_var: Vec<String>,
    pub updated_at: DateTime<Utc>,
    /// Static resource metadata; bytes live in the host's BlobStore by `blob_key`.
    pub resource: Vec<ResourceInfo>,
}

#[derive(Clone, Debug)]
pub struct ResourceMeta {
    pub name: String,
    pub sha256: String,
    pub blob_key: String,
}

/// One redacted audit record emitted after every `run_code` call.
#[derive(Clone, Debug, serde::Serialize)]
pub struct NewSandboxLog {
    pub skill_space_id: String,
    pub principal_id: String,
    pub client_type: ClientType,
    pub subject: String,
    pub skill_id: Option<String>,
    pub execution_id: String,
    pub duration_ms: Option<i64>,
    pub code: String,
    pub sandbox_id: Option<String>,
    pub session_id: Option<String>,
    pub turn_id: Option<i64>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    pub result: Option<ExecutionResult>,
    pub error_text: Option<String>,
}

#[async_trait]
pub trait SkillCatalog: Send + Sync {
    /// Version token for the space's Skill catalog; advances on any Skill or
    /// resource change (including soft deletes).
    async fn version(&self, space_id: &str) -> Result<String>;
    async fn list(&self, space_id: &str) -> Result<Vec<SkillMeta>>;
    async fn get_info(&self, space_id: &str, skill_id: &str) -> Result<Option<SkillInfo>>;
    async fn resources(&self, space_id: &str, skill_id: &str) -> Result<Vec<ResourceMeta>>;
    /// Sandbox runtime overrides for one space (CPU/memory/timeout/image).
    async fn sandbox_overrides(&self, space_id: &str) -> Result<crate::sandbox::SandboxOverrides>;
    /// Space list used when generating bootstrap bundles.
    async fn spaces(&self) -> Result<Vec<SkillSpace>>;
}

#[async_trait]
pub trait EnvProvider: Send + Sync {
    /// Decrypted space env values injected into this execution only, plus the
    /// subset of values that must be redacted from sandbox output.
    async fn resolve_all(&self, space_id: &str) -> Result<ResolvedEnv>;
}

#[async_trait]
pub trait AuditSink: Send + Sync {
    async fn record(&self, entry: NewSandboxLog) -> Result<()>;
}

/// Core configuration subset; the host may embed this alongside its own
/// database, security and deployment settings.
#[derive(Clone, Debug, Default)]
pub struct CoreHostConfig {
    pub sandbox: SandboxConfig,
}

pub fn spec_from_overrides(
    overrides: &crate::sandbox::SandboxOverrides,
    config: &SandboxConfig,
) -> Result<SandboxSpec> {
    SandboxSpec::resolve(overrides, config.network_egress_allow_private)
}
