//! Core runtime state assembled by the host from its port implementations.

use std::sync::Arc;

use crate::blob::BlobStore;
use crate::config::CoreConfig;
use crate::error::Result;
use crate::execution::ExecutionService;
use crate::ports::{AuditSink, EnvProvider, SkillCatalog};
use crate::sandbox::{MicrosandboxRunner, ReaperOutcome, RunnerConfig, SandboxRunner};
use crate::sandbox_files::SandboxFiles;

#[derive(Clone)]
pub struct CoreState {
    pub config: Arc<CoreConfig>,
    pub catalog: Arc<dyn SkillCatalog>,
    pub env: Arc<dyn EnvProvider>,
    pub audit: Arc<dyn AuditSink>,
    pub blob: Arc<dyn BlobStore>,
    pub runner: Arc<dyn SandboxRunner>,
    pub execution: Arc<ExecutionService>,
    pub sandbox_files: Arc<SandboxFiles>,
}

impl CoreState {
    pub fn new(
        config: CoreConfig,
        catalog: Arc<dyn SkillCatalog>,
        env: Arc<dyn EnvProvider>,
        audit: Arc<dyn AuditSink>,
        blob: Arc<dyn BlobStore>,
        runner: Arc<dyn SandboxRunner>,
    ) -> Self {
        let config = Arc::new(config);
        let execution = Arc::new(ExecutionService::new(
            config.clone(),
            catalog.clone(),
            env.clone(),
            audit.clone(),
            blob.clone(),
            runner.clone(),
        ));
        let sandbox_files = Arc::new(SandboxFiles::new(
            config.sandbox.sandbox_files_dir.clone(),
            config.sandbox.max_file_bytes_per_principal,
            config.sandbox.max_file_bytes_per_space,
        ));
        Self {
            config,
            catalog,
            env,
            audit,
            blob,
            runner,
            execution,
            sandbox_files,
        }
    }

    /// Convenience constructor using the built-in microsandbox runner.
    pub fn with_microsandbox(
        config: CoreConfig,
        catalog: Arc<dyn SkillCatalog>,
        env: Arc<dyn EnvProvider>,
        audit: Arc<dyn AuditSink>,
        blob: Arc<dyn BlobStore>,
    ) -> Self {
        let runner = Arc::new(MicrosandboxRunner::new(RunnerConfig {
            uv_cache_dir: config.sandbox.uv_cache_dir.clone(),
            pnpm_cache_dir: config.sandbox.pnpm_cache_dir.clone(),
            resource_prefix: config.storage.resource_prefix.clone(),
            idle_stop: config.sandbox.idle_stop(),
            max_sandboxes_per_principal: config.sandbox.max_sandboxes_per_principal,
            max_sandboxes_per_space: config.sandbox.max_sandboxes_per_space,
            sandbox_files_dir: config.sandbox.sandbox_files_dir.clone(),
            max_file_bytes_per_principal: config.sandbox.max_file_bytes_per_principal,
            max_file_bytes_per_space: config.sandbox.max_file_bytes_per_space,
        }));
        Self::new(config, catalog, env, audit, blob, runner)
    }

    /// One reaper tick: sandbox idle-stop/TTL/caps plus session file TTL/caps.
    pub async fn reap(&self) -> Result<ReaperOutcome> {
        let outcome = self.execution.reap().await?;
        self.sandbox_files.reap().await?;
        Ok(outcome)
    }
}
