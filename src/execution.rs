use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, Semaphore};

use crate::blob::BlobStore;
use crate::config::{
    CoreConfig, DEFAULT_MAX_CODE_BYTES, DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_SANDBOX_TTL_SECS,
    MAX_SANDBOX_TTL_SECS, MEMORY_SESSION_TTL_SECS,
};
use crate::context::{MAX_SANDBOX_ID_BYTES, RequestContext};
use crate::crypto::redact;
use crate::error::{AppError, Result};
use crate::model::{ExecutionResult, new_id};
use crate::ports::{
    AuditSink, ConsumerPrincipal, EnvProvider, NewSandboxLog, SkillCatalog, spec_from_overrides,
};
use crate::sandbox::{
    ExecutionRequest, ReaperOutcome, SandboxKey, SandboxRunner, SandboxSpec, TrackedSandbox,
};

/// Total size of the environment variables injected into one execution.
const MAX_ENV_TOTAL_BYTES: usize = 64 * 1024;

/// Guest-side resource sync state. Older sandboxes store a flat
/// `name -> sha256` map without `version`; those are upgraded on first sync.
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct ResourceManifest {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    files: HashMap<String, String>,
}

fn parse_resource_manifest(bytes: &[u8]) -> ResourceManifest {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) if map.contains_key("version") || map.contains_key("files") => {
            serde_json::from_value(Value::Object(map)).unwrap_or_default()
        }
        Ok(Value::Object(map)) => ResourceManifest {
            version: None,
            files: map
                .into_iter()
                .filter_map(|(name, value)| value.as_str().map(|sha256| (name, sha256.to_string())))
                .collect(),
        },
        _ => ResourceManifest::default(),
    }
}

#[derive(Clone)]
pub struct ExecutionService {
    config: Arc<CoreConfig>,
    catalog: Arc<dyn SkillCatalog>,
    env: Arc<dyn EnvProvider>,
    audit: Arc<dyn AuditSink>,
    blob: Arc<dyn BlobStore>,
    runner: Arc<dyn SandboxRunner>,
    semaphore: Arc<Semaphore>,
    sandbox_locks: Arc<Mutex<HashMap<SandboxKey, Weak<AsyncMutex<()>>>>>,
    /// Serializes quota checks and evictions within one space. Keyed by space
    /// rather than principal so per-space and per-principal caps are checked
    /// against one consistent snapshot.
    space_locks: Arc<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
}

/// Ensures an ensured sandbox is paused when an operation finishes or its
/// request future is cancelled. Drop schedules a best-effort async pause.
pub(crate) struct SandboxPauseGuard {
    runner: Arc<dyn SandboxRunner>,
    key: SandboxKey,
    _sandbox_guard: Option<OwnedMutexGuard<()>>,
    armed: bool,
}

impl SandboxPauseGuard {
    fn new(
        runner: Arc<dyn SandboxRunner>,
        key: SandboxKey,
        sandbox_guard: OwnedMutexGuard<()>,
    ) -> Self {
        Self {
            runner,
            key,
            _sandbox_guard: Some(sandbox_guard),
            armed: true,
        }
    }

    pub(crate) async fn pause(mut self) {
        match self.runner.pause(&self.key).await {
            Ok(()) => self.armed = false,
            Err(err) => tracing::warn!(error = %err, "failed to pause sandbox"),
        }
    }
}

impl Drop for SandboxPauseGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let runner = self.runner.clone();
        let key = self.key.clone();
        let sandbox_guard = self._sandbox_guard.take();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    let _sandbox_guard = sandbox_guard;
                    if let Err(err) = runner.pause(&key).await {
                        tracing::warn!(error = %err, "failed to pause cancelled sandbox");
                    }
                });
            }
            Err(err) => tracing::error!(
                error = %err,
                "cannot schedule pause for sandbox outside a Tokio runtime"
            ),
        }
    }
}

impl ExecutionService {
    pub fn new(
        config: Arc<CoreConfig>,
        catalog: Arc<dyn SkillCatalog>,
        env: Arc<dyn EnvProvider>,
        audit: Arc<dyn AuditSink>,
        blob: Arc<dyn BlobStore>,
        runner: Arc<dyn SandboxRunner>,
    ) -> Self {
        let semaphore = Arc::new(Semaphore::new(config.sandbox.max_concurrent_runs.max(1)));
        Self {
            config,
            catalog,
            env,
            audit,
            blob,
            runner,
            semaphore,
            sandbox_locks: Arc::new(Mutex::new(HashMap::new())),
            space_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Resume an existing sandbox for read/resource operations without creating
    /// one. Successful reads refresh its sliding lease; returns `None` when the
    /// sandbox does not exist.
    pub(crate) async fn resume_existing_sandbox(
        &self,
        key: &SandboxKey,
    ) -> Result<Option<SandboxPauseGuard>> {
        let lock = self.sandbox_lock(key);
        let sandbox_guard =
            tokio::time::timeout(self.config.sandbox.queue_timeout(), lock.lock_owned())
                .await
                .map_err(|_| {
                    AppError::BadRequest("sandbox execution queue is busy; try again later".into())
                })?;
        if !self.runner.resume_existing(key).await? {
            drop(sandbox_guard);
            return Ok(None);
        }
        let pause_guard = SandboxPauseGuard::new(self.runner.clone(), key.clone(), sandbox_guard);
        // A successful read is activity and renews the persisted sliding lease.
        if let Err(err) = self.runner.touch_activity(key).await {
            pause_guard.pause().await;
            return Err(err);
        }
        Ok(Some(pause_guard))
    }

    /// Writes one resource file into a sandbox.
    pub async fn write_resource_file(
        &self,
        key: &SandboxKey,
        path: &str,
        bytes: &[u8],
    ) -> Result<()> {
        self.runner.write_guest_file(key, path, bytes).await
    }

    /// Reads one file from a sandbox, e.g. a generated report.
    pub async fn read_guest_file(&self, key: &SandboxKey, path: &str) -> Result<Option<Vec<u8>>> {
        self.runner.read_guest_file(key, path).await
    }

    pub async fn read_guest_file_limited(
        &self,
        key: &SandboxKey,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>> {
        self.runner
            .read_guest_file_limited(key, path, max_bytes)
            .await
    }

    /// Refreshes an already-existing sandbox's sliding lease for external
    /// session-file activity without creating or resuming the sandbox.
    pub async fn refresh_sandbox_activity(&self, key: &SandboxKey) -> Result<()> {
        self.runner.touch_activity(key).await
    }

    /// Resolves the sandbox runtime from the skill_space's default profile, falling
    /// back to platform defaults. Per-Skill profiles are intentionally ignored:
    /// one sandbox can call many Skills and must keep one sandbox.
    pub async fn resolve_spec(&self, skill_space_id: &str) -> Result<SandboxSpec> {
        let overrides = self.catalog.sandbox_overrides(skill_space_id).await?;
        spec_from_overrides(&overrides, &self.config.sandbox)
    }

    /// Mirrors Skill static resources into the sandbox, deleting stale files.
    /// Skips the whole sync when the persisted manifest already matches the
    /// Skill's `updated_at`; legacy manifests without a version are diffed by
    /// sha256 and upgraded in place.
    async fn sync_into_sandbox(
        &self,
        space_id: &str,
        skill_id: &str,
        key: &SandboxKey,
        spec: &SandboxSpec,
        version: Option<String>,
    ) -> Result<()> {
        let prefix = self.config.storage.resource_prefix.trim_matches('/');
        let guest_root = format!("{}/{}", spec.guest_home_dir.to_string_lossy(), prefix);
        let manifest_path = format!("{guest_root}/{skill_id}/.custos-resource-manifest.json");
        let previous = match self.runner.read_guest_file(key, &manifest_path).await? {
            Some(bytes) => parse_resource_manifest(&bytes),
            None => ResourceManifest::default(),
        };
        if version.is_some() && previous.version == version {
            return Ok(());
        }
        let current = self.catalog.resources(space_id, skill_id).await?;
        let wanted: HashMap<String, String> = current
            .iter()
            .map(|item| (item.name.clone(), item.sha256.clone()))
            .collect();
        for (name, hash) in &previous.files {
            if wanted.get(name) != Some(hash) {
                let path = format!("{guest_root}/{skill_id}/{name}");
                self.runner.remove_guest_file(key, &path).await?;
            }
        }
        for info in &current {
            if previous.files.get(&info.name).map(String::as_str) == Some(info.sha256.as_str()) {
                continue;
            }
            let Some(bytes) = self.blob.get(&info.blob_key).await? else {
                return Err(AppError::internal(format!(
                    "Skill resource '{}' is missing from blob storage",
                    info.name
                )));
            };
            let path = format!("{guest_root}/{skill_id}/{}", info.name);
            self.runner.write_guest_file(key, &path, &bytes).await?;
        }
        let manifest = serde_json::to_vec(&ResourceManifest {
            version,
            files: wanted,
        })
        .map_err(AppError::internal)?;
        self.runner
            .write_guest_file(key, &manifest_path, &manifest)
            .await?;
        Ok(())
    }

    /// Writes one redacted audit record via the host-provided sink.
    async fn record_sandbox_log(&self, call: NewSandboxLog) -> Result<()> {
        self.audit.record(call).await
    }

    /// Runs one tool call in the sandbox's persistent sandbox.
    pub async fn run_code(
        &self,
        client: &ConsumerPrincipal,
        skill_id: Option<&str>,
        code: &str,
        context: &RequestContext,
        sandbox_override: Option<&str>,
        ttl_seconds: Option<u64>,
    ) -> Result<ExecutionResult> {
        let started = Instant::now();
        let execution_id = new_id();
        let requested_memory_session = sandbox_override.or(context.sandbox_id.as_deref()).is_none();
        let sandbox_id = sandbox_override
            .or(context.sandbox_id.as_deref())
            .map(validate_sandbox_id)
            .transpose()?
            .unwrap_or_else(new_id);
        let key = SandboxKey {
            skill_space_id: client.skill_space_id.clone(),
            client_key_id: client.id.clone(),
            sandbox_id: sandbox_id.clone(),
        };
        let memory_session = requested_memory_session || self.runner.is_memory_session(&key).await;
        let ttl = if memory_session {
            MEMORY_SESSION_TTL_SECS
        } else {
            ttl_seconds.unwrap_or(DEFAULT_SANDBOX_TTL_SECS)
        };
        // Clamp only for constructing a harmless unused deadline on invalid
        // inputs. The request still fails below and is offered to the host's
        // audit sink (standalone mode intentionally uses a no-op sink).
        let expires_at = Utc::now() + ChronoDuration::seconds(ttl.min(MAX_SANDBOX_TTL_SECS) as i64);
        let mut sensitive_values = Vec::new();
        let result = if memory_session && ttl_seconds.is_some() {
            Err(AppError::BadRequest(format!(
                "ttl_seconds cannot be set for a memory session; its lifetime is fixed at {MEMORY_SESSION_TTL_SECS} seconds"
            )))
        } else if !(1..=MAX_SANDBOX_TTL_SECS).contains(&ttl) {
            Err(AppError::BadRequest(format!(
                "ttl_seconds must be between 1 and {MAX_SANDBOX_TTL_SECS}"
            )))
        } else {
            self.run_code_inner(
                client,
                skill_id,
                code,
                &sandbox_id,
                &execution_id,
                expires_at,
                context,
                &mut sensitive_values,
                memory_session,
            )
            .await
        };
        let duration_ms = result.as_ref().map_or_else(
            |_| started.elapsed().as_millis() as i64,
            |output| output.duration_ms,
        );
        let error_text = match &result {
            Ok(output) if output.timed_out => Some("sandbox command timed out".to_string()),
            Ok(output) if output.exit_code != 0 => Some(format!(
                "sandbox command exited with code {}",
                output.exit_code
            )),
            Ok(_) => None,
            Err(err) => Some(err.to_string()),
        };
        let audit_result = self
            .record_sandbox_log(NewSandboxLog {
                skill_space_id: client.skill_space_id.clone(),
                principal_id: client.id.clone(),
                client_type: client.client_type,
                subject: client.subject.clone(),
                skill_id: skill_id.map(str::to_string),
                execution_id: execution_id.clone(),
                duration_ms: Some(duration_ms),
                code: redact(code, &sensitive_values),
                sandbox_id: Some(sandbox_id.clone()),
                session_id: context.session_id.clone(),
                turn_id: context.turn_id.and_then(|id| i64::try_from(id).ok()),
                client_ip: context.client_ip.clone(),
                user_agent: context.user_agent.clone(),
                result: result.as_ref().ok().cloned(),
                error_text,
            })
            .await;
        if let Err(err) = audit_result {
            tracing::error!(
                execution_id = %execution_id,
                error = %err,
                "failed to persist sandbox execution audit"
            );
        }
        match &result {
            Ok(output) if output.timed_out || output.exit_code != 0 => tracing::warn!(
                client_key_id = ?client.id,
                skill_space_id = ?client.skill_space_id,
                skill_id = ?skill_id,
                execution_id = %execution_id,
                session_id = ?context.session_id,
                turn_id = ?context.turn_id,
                exit_code = output.exit_code,
                timed_out = output.timed_out,
                duration_ms = output.duration_ms,
                "sandbox execution completed with failure"
            ),
            Ok(output) => tracing::info!(
                client_key_id = ?client.id,
                skill_space_id = ?client.skill_space_id,
                skill_id = ?skill_id,
                execution_id = %execution_id,
                session_id = ?context.session_id,
                turn_id = ?context.turn_id,
                duration_ms = output.duration_ms,
                "sandbox execution completed"
            ),
            Err(_) => tracing::warn!(
                client_key_id = ?client.id,
                skill_space_id = ?client.skill_space_id,
                skill_id = ?skill_id,
                execution_id = %execution_id,
                session_id = ?context.session_id,
                turn_id = ?context.turn_id,
                duration_ms,
                "sandbox execution failed before producing a result"
            ),
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_code_inner(
        &self,
        client: &ConsumerPrincipal,
        skill_id: Option<&str>,
        code: &str,
        sandbox_id: &str,
        execution_id: &str,
        expires_at: DateTime<Utc>,
        context: &RequestContext,
        sensitive_out: &mut Vec<String>,
        memory_session: bool,
    ) -> Result<ExecutionResult> {
        if code.trim().is_empty() {
            return Err(AppError::BadRequest("Bash script must not be empty".into()));
        }
        if code.len() > DEFAULT_MAX_CODE_BYTES {
            return Err(AppError::BadRequest(format!(
                "Bash script must not exceed {} KB",
                DEFAULT_MAX_CODE_BYTES / 1024
            )));
        }
        // An omitted skill id means general-purpose computation. A supplied one
        // must name a real Skill so resource sync has a target.
        let mut resource_version = None;
        if let Some(skill_id) = skill_id {
            let Some(info) = self
                .catalog
                .get_info(&client.skill_space_id, skill_id)
                .await?
            else {
                return Err(AppError::NotFound(crate::error::NOT_FOUND.to_string()));
            };
            resource_version = Some(info.updated_at.to_rfc3339());
        }
        let spec = self.resolve_spec(&client.skill_space_id).await?;
        // Env is space-wide: all active values are injected for every run,
        // whether or not a Skill id was supplied. `skill.required_env_var` is
        // only a discovery hint returned by `get_skill_info`.
        let mut resolved = self.env.resolve_all(&client.skill_space_id).await?;
        // CUSTOS_CONTEXT is present in every execution, including skill-less
        // runs. Identity fields come from the authenticated principal and
        // cannot be overridden by the caller; only `data` is caller-supplied.
        let envelope = json!({
            "principal_id": client.id,
            "client_type": client.client_type,
            "subject": client.subject,
            "space": client.skill_space_id,
            "data": context.context.clone().unwrap_or(Value::Null),
        })
        .to_string();
        resolved
            .values
            .insert("CUSTOS_CONTEXT".to_string(), envelope);
        if let Some(value) = &context.context {
            sensitive_strings(value, &mut resolved.sensitive);
        }
        // Identity values are user data too: redact them if a script echoes
        // the whole context so they never reach sandbox_log stdout/stderr.
        resolved.sensitive.push(client.id.clone());
        if !client.subject.is_empty() {
            resolved.sensitive.push(client.subject.clone());
        }
        *sensitive_out = resolved.sensitive.clone();
        let sensitive = sensitive_out.clone();
        let total_env_bytes: usize = resolved
            .values
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum();
        if total_env_bytes > MAX_ENV_TOTAL_BYTES {
            return Err(AppError::BadRequest(format!(
                "environment variables exceed the {} KB total limit",
                MAX_ENV_TOTAL_BYTES / 1024
            )));
        }

        // Complete request/config validation before admission can evict an
        // existing sandbox to make room for a new one.
        self.admit_sandbox(client, sandbox_id).await?;

        let key = SandboxKey {
            skill_space_id: client.skill_space_id.clone(),
            client_key_id: client.id.clone(),
            sandbox_id: sandbox_id.to_string(),
        };
        let sandbox_lock = self.sandbox_lock(&key);
        let sandbox_guard = tokio::time::timeout(
            self.config.sandbox.queue_timeout(),
            sandbox_lock.lock_owned(),
        )
        .await
        .map_err(|_| {
            AppError::BadRequest("sandbox execution queue is busy; try again later".into())
        })?;
        let _permit = tokio::time::timeout(
            self.config.sandbox.queue_timeout(),
            self.semaphore.acquire(),
        )
        .await
        .map_err(|_| AppError::BadRequest("execution queue is busy; try again later".into()))?
        .map_err(|_| AppError::internal("execution semaphore is closed"))?;

        let request = ExecutionRequest {
            key: key.clone(),
            script: code.to_string(),
            env: resolved.values,
            max_output_capture_bytes: DEFAULT_MAX_OUTPUT_BYTES.saturating_add(
                sensitive
                    .iter()
                    .map(String::len)
                    .max()
                    .unwrap_or_default()
                    .saturating_sub(1),
            ),
            spec: spec.clone(),
        };
        // Arm before ensure so cancellation during sandbox startup also queues
        // a pause attempt.
        let pause_guard = SandboxPauseGuard::new(self.runner.clone(), key.clone(), sandbox_guard);
        let result = async {
            self.runner
                .prepare_session_files(&key, memory_session)
                .await?;
            self.runner
                .ensure_with_expiry(&key, &spec, expires_at)
                .await?;
            self.runner.touch(&key, expires_at).await?;
            if let Some(skill_id) = skill_id {
                self.sync_into_sandbox(
                    &client.skill_space_id,
                    skill_id,
                    &key,
                    &spec,
                    resource_version,
                )
                .await?;
            }
            self.runner.execute(request).await
        }
        .await;

        // Always suspend the sandbox, including timeout and error paths. The
        // guard also schedules a pause if this request is cancelled mid-await.
        pause_guard.pause().await;

        match result {
            Ok(raw) => {
                let (stdout, stdout_truncated) =
                    clamp_and_redact(&raw.stdout, DEFAULT_MAX_OUTPUT_BYTES, &sensitive);
                let (stderr, stderr_truncated) =
                    clamp_and_redact(&raw.stderr, DEFAULT_MAX_OUTPUT_BYTES, &sensitive);
                Ok(ExecutionResult {
                    execution_id: execution_id.to_string(),
                    skill_id: skill_id.map(str::to_string),
                    sandbox_id: Some(sandbox_id.to_string()),
                    exit_code: raw.exit_code,
                    timed_out: raw.timed_out,
                    duration_ms: raw.duration_ms,
                    stdout,
                    stderr,
                    output_truncated: raw.output_truncated || stdout_truncated || stderr_truncated,
                })
            }
            Err(err) => {
                let message = redact(&err.to_string(), &sensitive);
                Err(AppError::internal(message))
            }
        }
    }

    fn sandbox_lock(&self, key: &SandboxKey) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .sandbox_locks
            .lock()
            .expect("sandbox lock map poisoned");
        // Weak entries remain after the last request releases its lock. Prune
        // them on lookup so unique sandbox IDs cannot grow this map forever.
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }

    fn space_lock(&self, skill_space_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.space_locks.lock().expect("space lock map poisoned");
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(skill_space_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(skill_space_id.to_string(), Arc::downgrade(&lock));
        lock
    }

    /// Admits creation of one sandbox under the per-principal and per-space
    /// caps, which cover running, paused and stopped sandboxes occupying disk.
    /// Reusing an existing sandbox needs no admission. When a cap would be
    /// exceeded, the least recently used reclaimable sandbox is deleted;
    /// otherwise the call is rejected.
    async fn admit_sandbox(&self, client: &ConsumerPrincipal, sandbox_id: &str) -> Result<()> {
        let space = client.skill_space_id.as_str();
        let _space_guard = tokio::time::timeout(
            self.config.sandbox.queue_timeout(),
            self.space_lock(space).lock_owned(),
        )
        .await
        .map_err(|_| {
            AppError::BadRequest("sandbox admission queue is busy; try again later".into())
        })?;
        let now = Utc::now();
        let mut sandboxes: Vec<TrackedSandbox> = self
            .runner
            .list_for_space(space)
            .await?
            .into_iter()
            .filter(|sandbox| sandbox.expires_at > now)
            .collect();
        if sandboxes.iter().any(|sandbox| {
            sandbox.key.client_key_id == client.id && sandbox.key.sandbox_id == sandbox_id
        }) {
            return Ok(());
        }

        let idle =
            ChronoDuration::minutes(self.config.sandbox.sandbox_eviction_idle_minutes as i64);
        let principal_limit = self.config.sandbox.max_sandboxes_per_principal;
        let space_limit = self.config.sandbox.max_sandboxes_per_space;
        loop {
            let mine = sandboxes
                .iter()
                .filter(|sandbox| sandbox.key.client_key_id == client.id)
                .count();
            if mine >= principal_limit {
                // A principal at its own cap can only free its own slot;
                // evicting somebody else's sandbox would not help it.
                let own: Vec<TrackedSandbox> = sandboxes
                    .iter()
                    .filter(|sandbox| sandbox.key.client_key_id == client.id)
                    .cloned()
                    .collect();
                let Some(victim) = pick_lru(&own, now, idle).cloned() else {
                    return Err(AppError::BadRequest(format!(
                        "sandbox limit reached for this principal ({mine}/{principal_limit}); pass an existing session_id or wait for idle sandboxes to be reclaimed"
                    )));
                };
                self.evict(&victim, space).await?;
                sandboxes.retain(|sandbox| sandbox.key != victim.key);
                continue;
            }
            if sandboxes.len() < space_limit {
                return Ok(());
            }
            let Some(victim) = pick_lru(&sandboxes, now, idle).cloned() else {
                return Err(AppError::BadRequest(format!(
                    "sandbox limit reached for this space ({}/{space_limit}); wait for idle sandboxes to be reclaimed",
                    sandboxes.len()
                )));
            };
            self.evict(&victim, space).await?;
            sandboxes.retain(|sandbox| sandbox.key != victim.key);
        }
    }

    async fn evict(&self, victim: &TrackedSandbox, space: &str) -> Result<()> {
        // Wait for any in-flight call on the victim so an active session is
        // never removed from under a running script.
        let _victim_guard = tokio::time::timeout(
            self.config.sandbox.queue_timeout(),
            self.sandbox_lock(&victim.key).lock_owned(),
        )
        .await
        .map_err(|_| {
            AppError::BadRequest("sandbox execution queue is busy; try again later".into())
        })?;
        self.runner.remove(&victim.key).await?;
        tracing::info!(
            skill_space_id = %space,
            principal_id = %victim.key.client_key_id,
            sandbox_id = %victim.key.sandbox_id,
            last_active = %victim.last_active.to_rfc3339(),
            "reclaimed sandbox under cap"
        );
        Ok(())
    }

    /// Deletes one sandbox so the next call starts from a clean
    /// environment. The sandbox lock prevents racing an in-flight execution.
    pub async fn delete_sandbox(
        &self,
        client: &ConsumerPrincipal,
        sandbox_override: Option<&str>,
        context: &RequestContext,
    ) -> Result<String> {
        let sandbox_id = sandbox_override
            .or(context.sandbox_id.as_deref())
            .map(validate_sandbox_id)
            .transpose()?
            .ok_or_else(|| {
                AppError::BadRequest("sandbox_id is required to delete a sandbox".into())
            })?;
        let key = SandboxKey {
            skill_space_id: client.skill_space_id.clone(),
            client_key_id: client.id.clone(),
            sandbox_id: sandbox_id.clone(),
        };
        let sandbox_lock = self.sandbox_lock(&key);
        let sandbox_guard = tokio::time::timeout(
            self.config.sandbox.queue_timeout(),
            sandbox_lock.lock_owned(),
        )
        .await
        .map_err(|_| {
            AppError::BadRequest("sandbox execution queue is busy; try again later".into())
        })?;
        let pause_guard = SandboxPauseGuard::new(self.runner.clone(), key.clone(), sandbox_guard);
        let remove_result = self.runner.remove(&key).await;
        pause_guard.pause().await;
        remove_result?;
        Ok(sandbox_id)
    }

    /// Stop idle sandboxes, delete expired ones, and prune stopped sandboxes
    /// over the per-principal and per-space caps.
    pub async fn reap(&self) -> Result<ReaperOutcome> {
        self.runner.reap().await
    }

    /// Remove all sandboxes belonging to a skill_space or client.
    pub async fn remove_sandboxes(&self, label: &str, value: &str) -> Result<()> {
        self.runner.remove_by_label(label, value).await
    }
}

/// Oldest reclaimable sandbox: stopped sandboxes are always eligible (they
/// only consume disk), running/paused ones must have been idle at least `idle`.
fn pick_lru(
    sandboxes: &[TrackedSandbox],
    now: DateTime<Utc>,
    idle: ChronoDuration,
) -> Option<&TrackedSandbox> {
    sandboxes
        .iter()
        .filter(|sandbox| sandbox.stopped || now - sandbox.last_active >= idle)
        .min_by_key(|sandbox| sandbox.last_active)
}

/// `sandbox_id` belongs to the client harness. The server only bounds its size
/// to prevent abuse; it never assumes anything about the format.
fn validate_sandbox_id(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_SANDBOX_ID_BYTES {
        return Err(AppError::BadRequest(format!(
            "sandbox_id must not be empty or exceed {MAX_SANDBOX_ID_BYTES} bytes"
        )));
    }
    Ok(raw.to_string())
}

fn clamp_and_redact(bytes: &[u8], max: usize, sensitive: &[String]) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    let redacted = redact(&text, sensitive);
    let truncated = redacted.len() > max;
    let mut end = redacted.len().min(max);
    while !redacted.is_char_boundary(end) {
        end -= 1;
    }
    (redacted[..end].to_string(), truncated)
}

/// Collect strings carried by a context blob so secrets inside it are redacted
/// even when a script prints a single field instead of the whole envelope.
fn sensitive_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if text.len() >= 8 && !text.contains('\0') {
                out.push(text.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                sensitive_strings(item, out);
            }
        }
        Value::Object(entries) => {
            for item in entries.values() {
                sensitive_strings(item, out);
            }
        }
        Value::Number(_) | Value::Bool(_) | Value::Null => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_and_redacts() {
        let (text, truncated) = clamp_and_redact(b"hello secret world", 12, &["secret".into()]);
        assert!(truncated);
        assert!(!text.contains("secret"));
    }

    #[test]
    fn redacts_secrets_before_truncating_and_keeps_utf8_boundaries() {
        let (text, truncated) = clamp_and_redact(
            b"prefix-verylongsecret-suffix",
            12,
            &["verylongsecret".into()],
        );
        assert!(truncated);
        assert!(!text.contains("verylongsecret"));
        assert!(!text.contains("very"));

        let (text, truncated) = clamp_and_redact("a雪b".as_bytes(), 2, &[]);
        assert!(truncated);
        assert_eq!(text, "a");
    }

    #[test]
    fn parses_versioned_and_legacy_resource_manifests() {
        let versioned = parse_resource_manifest(
            br#"{"version":"2026-12-24T00:00:00Z","files":{"a.py":"sha-a"}}"#,
        );
        assert_eq!(versioned.version.as_deref(), Some("2026-12-24T00:00:00Z"));
        assert_eq!(
            versioned.files.get("a.py").map(String::as_str),
            Some("sha-a")
        );

        let legacy = parse_resource_manifest(br#"{"a.py":"sha-a","b.csv":"sha-b"}"#);
        assert_eq!(legacy.version, None);
        assert_eq!(legacy.files.len(), 2);
        assert_eq!(legacy.files.get("b.csv").map(String::as_str), Some("sha-b"));

        let broken = parse_resource_manifest(b"not json");
        assert_eq!(broken.version, None);
        assert!(broken.files.is_empty());
    }

    #[test]
    fn validates_sandbox_id() {
        assert_eq!(validate_sandbox_id("sandbox-42").unwrap(), "sandbox-42");
        assert_eq!(
            validate_sandbox_id("any string/with#chars").unwrap(),
            "any string/with#chars"
        );
        assert!(validate_sandbox_id("").is_err());
        assert!(validate_sandbox_id(&"x".repeat(4097)).is_err());
    }

    #[test]
    fn sandbox_locks_are_shared_and_released() {
        let key = SandboxKey {
            skill_space_id: "space-1".into(),
            client_key_id: "key-1".into(),
            sandbox_id: "sandbox-1".into(),
        };
        let locks: Arc<Mutex<HashMap<SandboxKey, Weak<AsyncMutex<()>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let make = || {
            let mut map = locks.lock().unwrap();
            if let Some(lock) = map.get(&key).and_then(Weak::upgrade) {
                return lock;
            }
            let lock = Arc::new(AsyncMutex::new(()));
            map.insert(key.clone(), Arc::downgrade(&lock));
            lock
        };
        let first = make();
        let second = make();
        assert!(Arc::ptr_eq(&first, &second));
        drop(first);
        drop(second);
        assert!(locks.lock().unwrap().get(&key).unwrap().upgrade().is_none());
    }
}
