use std::collections::{BTreeMap, BTreeSet, HashMap};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use microsandbox::ExecEvent;
use microsandbox::sandbox::fs::FsEntryKind;
use microsandbox::sandbox::{Sandbox, SandboxStatus};
use microsandbox::snapshot::GuestFlush;
use microsandbox::{NetworkAction, NetworkPolicy};

use crate::config::{DEFAULT_MAX_CODE_BYTES, DEFAULT_SANDBOX_TTL_SECS};
use crate::error::{AppError, Result};
use crate::sandbox_files::SandboxFiles;

use super::runner::{
    ExecutionRequest, RawExecution, ReaperOutcome, RunnerConfig, SANDBOX_NAME_PREFIX, SandboxKey,
    SandboxRunner, TrackedSandbox, space_cache_dir,
};
use super::spec::{NetworkDefaultEgress, SandboxSpec};

const SPACE_LABEL: &str = "skill_space";
const KEY_LABEL: &str = "client_key";
const SANDBOX_LABEL: &str = "sandbox";
const EXPIRES_AT_LABEL: &str = "expires-at";
const TTL_SECONDS_LABEL: &str = "ttl-seconds";
const LAST_ACTIVE_LABEL: &str = "last-active";

/// Scripts larger than this are written to a hidden guest path instead of
/// being passed as a `bash -c` argument (Linux caps a single argument at 128KB).
/// Shares the default script limit so the two thresholds cannot drift apart.
const SCRIPT_ARG_LIMIT: usize = DEFAULT_MAX_CODE_BYTES;

/// Best-effort deadline for stopping a stuck sandbox.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Deadline for the silent permission fix that runs before every script.
const RESOURCE_OWNER_TIMEOUT: Duration = Duration::from_secs(15);

/// One long-lived microVM per sandbox. Every tool call runs as a fresh process
/// inside that VM; the VM is paused between calls and stopped once idle beyond
/// `idle_stop`, releasing memory while keeping its disk state.
#[derive(Clone)]
pub struct MicrosandboxRunner {
    config: RunnerConfig,
    files: SandboxFiles,
    /// Owning handles for sandboxes this process booted. Dropping an owning
    /// Sandbox can shut the VM down, so keep them alive for the process life.
    owners: Arc<Mutex<HashMap<String, Sandbox>>>,
}

impl MicrosandboxRunner {
    pub fn new(config: RunnerConfig) -> Self {
        let files = SandboxFiles::new(
            config.sandbox_files_dir.clone(),
            config.max_file_bytes_per_principal,
            config.max_file_bytes_per_space,
        );
        Self {
            config,
            files,
            owners: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn keep(&self, name: &str, sandbox: Sandbox) {
        if let Ok(mut owners) = self.owners.lock() {
            owners.insert(name.to_string(), sandbox);
        }
    }

    fn forget(&self, name: &str) {
        if let Ok(mut owners) = self.owners.lock() {
            owners.remove(name);
        }
    }

    /// Stop a sandbox by name, releasing memory while preserving its disk state.
    /// `status` avoids a second inspect when the reaper already fetched it.
    async fn stop_named(name: &str, status: Option<SandboxStatus>) -> Result<()> {
        let Ok(sandbox) = Sandbox::get(name).await else {
            return Ok(());
        };
        let status = match status {
            Some(status) => status,
            None => {
                sandbox
                    .info()
                    .await
                    .map_err(|err| AppError::internal(format!("failed to inspect sandbox: {err}")))?
                    .status
            }
        };
        match status {
            SandboxStatus::Paused => sandbox.kill_with_timeout(STOP_TIMEOUT).await,
            SandboxStatus::Running | SandboxStatus::Starting | SandboxStatus::Draining => {
                sandbox.stop_with_timeout(STOP_TIMEOUT).await
            }
            _ => Ok(()),
        }
        .map_err(|err| AppError::internal(format!("failed to stop sandbox {name}: {err}")))
    }

    /// Stop and delete a sandbox by name. Handles are fetched fresh by name so
    /// stale local bindings cannot reject removal after shutdown.
    async fn remove_named(&self, name: &str) -> Result<()> {
        Self::stop_named(name, None).await?;
        // DELETE is idempotent: a sandbox that never ran code has no sandbox,
        // and a concurrent cleanup may have removed it already. Both are OK.
        let result = match Sandbox::remove(name).await {
            Ok(()) => Ok(()),
            Err(err) if err.to_string().contains("not found") => Ok(()),
            Err(err) => Err(AppError::internal(format!(
                "failed to remove sandbox {name}: {err}"
            ))),
        };
        self.forget(name);
        result
    }

    async fn create(
        &self,
        key: &SandboxKey,
        spec: &SandboxSpec,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        // Caches are scoped to the skill_space, never globally shared: sandboxes
        // from different spaces must not see or poison each other's packages.
        let uv_root = space_cache_dir(&self.config.uv_cache_dir, &key.skill_space_id)?;
        let pnpm_root = space_cache_dir(&self.config.pnpm_cache_dir, &key.skill_space_id)?;
        let uv_cache_dir = ensure_cache_dir(&uv_root, 0o777)?;
        let pnpm_home = ensure_cache_dir(&pnpm_root.join("home"), 0o777)?;
        let pnpm_cache = ensure_cache_dir(&pnpm_root.join("cache"), 0o777)?;
        // pnpm only honors XDG_RUNTIME_DIR when other users cannot write to it.
        let pnpm_runtime = ensure_cache_dir(&pnpm_root.join("runtime"), 0o700)?;

        let name = key.sandbox_name();
        // The sandbox runs directly in the image's $HOME, which always exists.
        let guest_workdir = spec.guest_home_dir.to_string_lossy().into_owned();
        let guest_pnpm_root = spec.guest_home_dir.join("pnpm-cache");
        let guest_uv_cache = spec.guest_uv_cache_dir().to_string_lossy().into_owned();
        let guest_pnpm_root = guest_pnpm_root.to_string_lossy().into_owned();
        let guest_pnpm_home = guest_pnpm_root.clone() + "/home";
        let guest_pnpm_cache = guest_pnpm_root.clone() + "/cache";
        let guest_pnpm_runtime = guest_pnpm_root.clone() + "/runtime";

        let mut builder = Sandbox::builder(&name)
            .image(spec.image.clone())
            .cpus(spec.cpus)
            .memory(spec.memory_mib)
            .workdir(&guest_workdir)
            .env("UV_CACHE_DIR", &guest_uv_cache)
            .env("PNPM_HOME", &guest_pnpm_home)
            .env(
                "pnpm_config_store_dir",
                &(guest_pnpm_home.clone() + "/store"),
            )
            .env("XDG_CACHE_HOME", &guest_pnpm_cache)
            .env("XDG_RUNTIME_DIR", &guest_pnpm_runtime)
            .env("CUSTOS_SESSION_ID", key.sandbox_id.clone())
            .label(SPACE_LABEL, key.skill_space_id.clone())
            .label(KEY_LABEL, key.client_key_id.clone())
            .label(SANDBOX_LABEL, key.sandbox_id.clone())
            .label(EXPIRES_AT_LABEL, expires_at.to_rfc3339())
            .label(TTL_SECONDS_LABEL, lease_seconds(expires_at).to_string())
            .label(LAST_ACTIVE_LABEL, Utc::now().to_rfc3339())
            .idle_timeout(self.config.idle_stop);
        if let Some(default_egress) = spec.network_default_egress {
            let policy = policy_with_default_egress(default_egress);
            builder = builder.network(|network| network.policy(policy));
        }
        builder = builder.volume(guest_uv_cache, |mount| mount.bind(uv_cache_dir));
        builder = builder.volume(guest_pnpm_home, |mount| mount.bind(pnpm_home));
        builder = builder.volume(guest_pnpm_cache, |mount| mount.bind(pnpm_cache));
        builder = builder.volume(guest_pnpm_runtime, |mount| mount.bind(pnpm_runtime));
        let session_files = self.files.prepare(key, None).await?;
        builder = builder.volume(guest_workdir.clone() + "/uploads", |mount| {
            mount.bind(session_files.uploads_dir.clone())
        });
        builder = builder.volume(guest_workdir + "/outputs", |mount| {
            mount.bind(session_files.outputs_dir.clone())
        });

        match builder.create().await {
            Ok(sandbox) => {
                self.keep(&name, sandbox);
                Ok(())
            }
            Err(err) => {
                cleanup_failed_create(&name).await;
                Err(AppError::internal(format!(
                    "failed to create microsandbox {name}: {err}"
                )))
            }
        }
    }

    async fn ensure_with_lease(
        &self,
        key: &SandboxKey,
        spec: &SandboxSpec,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let name = key.sandbox_name();
        match Sandbox::get(&name).await {
            Ok(sandbox) => {
                let status = sandbox
                    .info()
                    .await
                    .map_err(|err| AppError::internal(format!("failed to inspect sandbox: {err}")))?
                    .status;
                match status {
                    SandboxStatus::Running => Ok(()),
                    SandboxStatus::Paused => sandbox.resume().await.map_err(|err| {
                        AppError::internal(format!("failed to resume sandbox {name}: {err}"))
                    }),
                    SandboxStatus::Stopped | SandboxStatus::Created => {
                        let started = Sandbox::start(&name).await.map_err(|err| {
                            AppError::internal(format!("failed to start sandbox {name}: {err}"))
                        })?;
                        self.keep(&name, started);
                        Ok(())
                    }
                    SandboxStatus::Crashed | SandboxStatus::Draining | SandboxStatus::Starting => {
                        let _ = sandbox.kill_with_timeout(STOP_TIMEOUT).await;
                        let _ = Sandbox::remove(&name).await;
                        self.forget(&name);
                        self.create(key, spec, expires_at).await
                    }
                }
            }
            Err(_) => self.create(key, spec, expires_at).await,
        }
    }

    async fn sandboxes(&self) -> Result<Vec<Sandbox>> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = match cursor.clone() {
                Some(cursor) => Sandbox::list_with(|list| list.cursor(cursor)).await,
                None => Sandbox::list().await,
            }
            .map_err(|err| AppError::internal(format!("failed to list sandboxes: {err}")))?;
            all.extend(page.sandboxes);
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
    }
}

fn policy_with_default_egress(default_egress: NetworkDefaultEgress) -> NetworkPolicy {
    NetworkPolicy {
        default_egress: match default_egress {
            NetworkDefaultEgress::Allow => NetworkAction::Allow,
            NetworkDefaultEgress::Deny => NetworkAction::Deny,
        },
        ..NetworkPolicy::default()
    }
}

/// Local labels persisted on a sandbox, used for quota and reaper decisions.
async fn sandbox_labels(sandbox: &Sandbox) -> Option<BTreeMap<String, String>> {
    sandbox
        .config()
        .await
        .ok()?
        .local_spec()
        .cloned()
        .map(|spec| spec.labels)
}

fn parse_label_datetime(labels: &BTreeMap<String, String>, name: &str) -> Option<DateTime<Utc>> {
    labels
        .get(name)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
}

/// Reads the persisted last-active timestamp, falling back to creation time
/// for sandboxes created before the label.
fn parse_last_active(
    labels: &BTreeMap<String, String>,
    created_at: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    parse_label_datetime(labels, LAST_ACTIVE_LABEL)
        .unwrap_or_else(|| created_at.unwrap_or_else(Utc::now))
}

/// Reads the persisted expiry from the sandbox label, falling back to its
/// creation time plus the default TTL for sandboxes created before the label.
fn parse_expiry(
    labels: &BTreeMap<String, String>,
    created_at: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    parse_label_datetime(labels, EXPIRES_AT_LABEL).unwrap_or_else(|| {
        created_at.unwrap_or_else(Utc::now)
            + chrono::Duration::seconds(DEFAULT_SANDBOX_TTL_SECS as i64)
    })
}

/// Preserve the original sliding lease interval when read-only activity
/// refreshes a sandbox. Round up because labels are stored at whole seconds.
fn lease_seconds(expires_at: DateTime<Utc>) -> u64 {
    let millis = (expires_at - Utc::now()).num_milliseconds().max(1);
    ((millis + 999) / 1000) as u64
}

/// One stopped sandbox considered by the retained-stopped cap enforcement.
#[derive(Clone, Debug)]
struct StoppedSandbox {
    name: String,
    space: String,
    principal: String,
    last_active: DateTime<Utc>,
}

/// Names of stopped sandboxes to delete so per-principal and per-space caps
/// hold. Victims are the oldest `last_active` in each group; principal caps are
/// applied before space caps, and a sandbox is deleted at most once.
fn prune_stopped_names(
    stopped: &[StoppedSandbox],
    max_per_principal: usize,
    max_per_space: usize,
) -> Vec<String> {
    let mut by_principal: BTreeMap<(&str, &str), Vec<&StoppedSandbox>> = BTreeMap::new();
    let mut by_space: BTreeMap<&str, Vec<&StoppedSandbox>> = BTreeMap::new();
    for item in stopped {
        by_principal
            .entry((item.space.as_str(), item.principal.as_str()))
            .or_default()
            .push(item);
        by_space.entry(item.space.as_str()).or_default().push(item);
    }
    let mut victims: BTreeSet<&str> = BTreeSet::new();
    for group in by_principal.values() {
        collect_excess(group, max_per_principal, &mut victims);
    }
    for group in by_space.values() {
        collect_excess(group, max_per_space, &mut victims);
    }
    victims.into_iter().map(str::to_string).collect()
}

fn collect_excess<'a>(group: &[&'a StoppedSandbox], limit: usize, victims: &mut BTreeSet<&'a str>) {
    if group.len() <= limit {
        return;
    }
    let mut sorted = group.to_vec();
    sorted.sort_by_key(|sandbox| (sandbox.last_active, sandbox.name.as_str()));
    for sandbox in &sorted[..group.len() - limit] {
        victims.insert(sandbox.name.as_str());
    }
}

#[async_trait]
impl SandboxRunner for MicrosandboxRunner {
    async fn prepare_session_files(&self, key: &SandboxKey, memory_session: bool) -> Result<()> {
        self.files
            .prepare_for_execution(key, memory_session)
            .await?;
        Ok(())
    }

    async fn is_memory_session(&self, key: &SandboxKey) -> bool {
        self.files.is_memory_session(key).await
    }

    async fn ensure(&self, key: &SandboxKey, spec: &SandboxSpec) -> Result<()> {
        let expires_at = Utc::now() + chrono::Duration::seconds(DEFAULT_SANDBOX_TTL_SECS as i64);
        self.ensure_with_lease(key, spec, expires_at).await
    }

    async fn ensure_with_expiry(
        &self,
        key: &SandboxKey,
        spec: &SandboxSpec,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        self.ensure_with_lease(key, spec, expires_at).await
    }

    async fn resume_existing(&self, key: &SandboxKey) -> Result<bool> {
        let name = key.sandbox_name();
        let Ok(sandbox) = Sandbox::get(&name).await else {
            return Ok(false);
        };
        let status = sandbox
            .info()
            .await
            .map_err(|err| AppError::internal(format!("failed to inspect sandbox: {err}")))?
            .status;
        match status {
            SandboxStatus::Running => Ok(true),
            SandboxStatus::Paused => {
                sandbox.resume().await.map_err(|err| {
                    AppError::internal(format!("failed to resume sandbox {name}: {err}"))
                })?;
                Ok(true)
            }
            SandboxStatus::Stopped | SandboxStatus::Created => {
                let started = Sandbox::start(&name).await.map_err(|err| {
                    AppError::internal(format!("failed to start sandbox {name}: {err}"))
                })?;
                self.keep(&name, started);
                Ok(true)
            }
            // Never recreate or race a crashed/draining sandbox from a read.
            SandboxStatus::Crashed | SandboxStatus::Draining | SandboxStatus::Starting => Ok(false),
        }
    }

    async fn touch(&self, key: &SandboxKey, expires_at: DateTime<Utc>) -> Result<()> {
        self.files.touch_checked(key).await?;
        let name = key.sandbox_name();
        let sandbox = Sandbox::get(&name)
            .await
            .map_err(|err| AppError::internal(format!("failed to find sandbox {name}: {err}")))?;
        sandbox
            .modify()
            .label(EXPIRES_AT_LABEL, expires_at.to_rfc3339())
            .label(TTL_SECONDS_LABEL, lease_seconds(expires_at).to_string())
            .label(LAST_ACTIVE_LABEL, Utc::now().to_rfc3339())
            .apply()
            .await
            .map_err(|err| {
                AppError::internal(format!("failed to refresh sandbox expiry {name}: {err}"))
            })?;
        Ok(())
    }

    async fn touch_activity(&self, key: &SandboxKey) -> Result<()> {
        let name = key.sandbox_name();
        let sandbox = match Sandbox::get(&name).await {
            Ok(sandbox) => sandbox,
            Err(err) if err.to_string().contains("not found") => return Ok(()),
            Err(err) => {
                return Err(AppError::internal(format!(
                    "failed to find sandbox {name}: {err}"
                )));
            }
        };
        let labels = sandbox_labels(&sandbox).await.unwrap_or_default();
        let ttl_seconds = labels
            .get(TTL_SECONDS_LABEL)
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| (1..=crate::config::MAX_SANDBOX_TTL_SECS).contains(value))
            .unwrap_or(DEFAULT_SANDBOX_TTL_SECS);
        let expires_at = Utc::now() + chrono::Duration::seconds(ttl_seconds as i64);
        self.files.touch_checked(key).await?;
        sandbox
            .modify()
            .label(EXPIRES_AT_LABEL, expires_at.to_rfc3339())
            .label(LAST_ACTIVE_LABEL, Utc::now().to_rfc3339())
            .apply()
            .await
            .map_err(|err| {
                AppError::internal(format!("failed to refresh sandbox activity {name}: {err}"))
            })?;
        Ok(())
    }

    async fn execute(&self, request: ExecutionRequest) -> Result<RawExecution> {
        let name = request.key.sandbox_name();
        let sandbox = Sandbox::get(&name)
            .await
            .map_err(|err| AppError::internal(format!("failed to find sandbox {name}: {err}")))?;
        let started = Instant::now();
        let timeout = Duration::from_secs(request.spec.timeout_secs);
        let envs = request
            .env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()));

        let use_file = request.script.len() > SCRIPT_ARG_LIMIT;
        let script_path = request
            .spec
            .guest_home_dir
            .join(".custos-script.sh")
            .to_string_lossy()
            .into_owned();
        if use_file {
            sandbox
                .fs()
                .write(&script_path, request.script.as_bytes())
                .await
                .map_err(|err| AppError::internal(format!("failed to write script: {err}")))?;
        }

        // Resource files are mirrored via the msb fs API, which writes as root,
        // while scripts run as the image user (e.g. circleci). Fix ownership of
        // the resource tree so scripts can create node_modules/venvs in place.
        {
            let home = request.spec.guest_home_dir.to_string_lossy();
            let root = format!("{}/{}", home, self.config.resource_prefix.trim_matches('/'));
            let fix = format!("sudo -n chown -R --reference={home} {root} 2>/dev/null || true");
            if let Err(err) = sandbox
                .exec_with("bash", |exec| {
                    exec.args(["-c", fix.as_str()])
                        .timeout(RESOURCE_OWNER_TIMEOUT)
                        .stdin_null()
                })
                .await
            {
                tracing::warn!(error = %err, "failed to fix resource ownership");
            }
        }

        let output = sandbox
            .exec_stream_with("bash", |exec| {
                let exec = exec.envs(envs).timeout(timeout).stdin_null();
                if use_file {
                    exec.args([&script_path])
                } else {
                    exec.args(["-c", request.script.as_str()])
                }
            })
            .await;

        if use_file && let Err(err) = sandbox.fs().remove(&script_path).await {
            tracing::warn!(error = %err, "failed to remove temporary script");
        }

        let (exit_code, timed_out, stdout, stderr, output_truncated) = match output {
            Ok(mut handle) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut output_truncated = false;
                while let Some(event) = handle.recv().await {
                    match event {
                        ExecEvent::Stdout(bytes) => {
                            output_truncated |= append_capped(
                                &mut stdout,
                                &bytes,
                                request.max_output_capture_bytes,
                            );
                        }
                        ExecEvent::Stderr(bytes) => {
                            output_truncated |= append_capped(
                                &mut stderr,
                                &bytes,
                                request.max_output_capture_bytes,
                            );
                        }
                        ExecEvent::Exited { .. } | ExecEvent::Failed(_) => break,
                        ExecEvent::Started { .. } | ExecEvent::StdinError(_) => {}
                    }
                }
                match handle.wait().await {
                    Ok(status) => (status.code, false, stdout, stderr, output_truncated),
                    Err(microsandbox::MicrosandboxError::ExecTimeout(_)) => {
                        (-1, true, Vec::new(), Vec::new(), false)
                    }
                    Err(err) => {
                        return Err(AppError::internal(format!(
                            "sandbox execution failed: {err}"
                        )));
                    }
                }
            }
            Err(microsandbox::MicrosandboxError::ExecTimeout(_)) => {
                (-1, true, Vec::new(), Vec::new(), false)
            }
            Err(err) => {
                return Err(AppError::internal(format!(
                    "sandbox execution failed: {err}"
                )));
            }
        };
        Ok(RawExecution {
            exit_code,
            timed_out,
            stdout,
            stderr,
            output_truncated,
            duration_ms: started.elapsed().as_millis() as i64,
        })
    }

    async fn pause(&self, key: &SandboxKey) -> Result<()> {
        let name = key.sandbox_name();
        let Ok(sandbox) = Sandbox::get(&name).await else {
            return Ok(());
        };
        sandbox
            .pause_with_guest_flush(GuestFlush::Required)
            .await
            .map_err(|err| AppError::internal(format!("failed to pause sandbox {name}: {err}")))
    }

    async fn stop(&self, key: &SandboxKey) -> Result<()> {
        Self::stop_named(&key.sandbox_name(), None).await
    }

    async fn remove(&self, key: &SandboxKey) -> Result<()> {
        self.remove_named(&key.sandbox_name()).await
    }

    async fn remove_by_label(&self, label: &str, value: &str) -> Result<()> {
        let mut cursor: Option<String> = None;
        loop {
            let page = match cursor.clone() {
                Some(cursor) => {
                    Sandbox::list_with(|list| list.label(label, value).cursor(cursor)).await
                }
                None => Sandbox::list_with(|list| list.label(label, value)).await,
            }
            .map_err(|err| AppError::internal(format!("failed to list sandboxes: {err}")))?;
            for sandbox in page.sandboxes {
                let name = sandbox.name().to_string();
                let _ = sandbox.kill_with_timeout(STOP_TIMEOUT).await;
                let _ = Sandbox::remove(&name).await;
                self.forget(&name);
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(()),
            }
        }
    }

    async fn reap(&self) -> Result<ReaperOutcome> {
        let mut outcome = ReaperOutcome::default();
        let now = Utc::now();
        let mut stopped = Vec::new();
        for sandbox in self.sandboxes().await? {
            if !sandbox.name().starts_with(SANDBOX_NAME_PREFIX) {
                continue;
            }
            let info = match sandbox.info().await {
                Ok(info) => info,
                Err(err) => {
                    tracing::warn!(error = %err, "failed to inspect sandbox during reaping");
                    outcome.failed += 1;
                    continue;
                }
            };
            let labels = sandbox_labels(&sandbox).await.unwrap_or_default();
            // The lease is persisted on the sandbox, so it survives restarts.
            // Once it expires, delete regardless of status: ttl_seconds is the
            // hard bound on disk retention.
            let expires_at = parse_expiry(&labels, info.created_at);
            if now >= expires_at {
                match self.remove_named(sandbox.name()).await {
                    Ok(()) => outcome.removed += 1,
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to remove expired sandbox");
                        outcome.failed += 1;
                    }
                }
                continue;
            }
            let last_active = parse_last_active(&labels, info.created_at);
            let holds_memory = matches!(
                info.status,
                SandboxStatus::Running
                    | SandboxStatus::Paused
                    | SandboxStatus::Starting
                    | SandboxStatus::Draining
            );
            let mut retains_disk_only = !holds_memory;
            // Both running and paused sandboxes must stop after idle_stop,
            // releasing guest memory while keeping their disk state.
            if holds_memory
                && now - last_active
                    >= chrono::Duration::seconds(self.config.idle_stop.as_secs() as i64)
            {
                match Self::stop_named(sandbox.name(), Some(info.status)).await {
                    Ok(()) => {
                        outcome.stopped += 1;
                        retains_disk_only = true;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to stop idle sandbox");
                        outcome.failed += 1;
                        continue;
                    }
                }
            }
            if retains_disk_only
                && let (Some(space), Some(principal)) =
                    (labels.get(SPACE_LABEL), labels.get(KEY_LABEL))
            {
                stopped.push(StoppedSandbox {
                    name: sandbox.name().to_string(),
                    space: space.clone(),
                    principal: principal.clone(),
                    last_active,
                });
            }
        }
        // Disk protection: per-principal and per-space caps on stopped sandboxes.
        for name in prune_stopped_names(
            &stopped,
            self.config.max_sandboxes_per_principal,
            self.config.max_sandboxes_per_space,
        ) {
            match self.remove_named(&name).await {
                Ok(()) => outcome.removed += 1,
                Err(err) => {
                    tracing::warn!(error = %err, "failed to reclaim stopped sandbox over cap");
                    outcome.failed += 1;
                }
            }
        }
        Ok(outcome)
    }

    async fn list_for_space(&self, skill_space_id: &str) -> Result<Vec<TrackedSandbox>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = match cursor.clone() {
                Some(cursor) => {
                    Sandbox::list_with(|list| {
                        list.label(SPACE_LABEL, skill_space_id).cursor(cursor)
                    })
                    .await
                }
                None => Sandbox::list_with(|list| list.label(SPACE_LABEL, skill_space_id)).await,
            }
            .map_err(|err| AppError::internal(format!("failed to list sandboxes: {err}")))?;
            for sandbox in page.sandboxes {
                if !sandbox.name().starts_with(SANDBOX_NAME_PREFIX) {
                    continue;
                }
                let Some(labels) = sandbox_labels(&sandbox).await else {
                    continue;
                };
                let (Some(sandbox_id), Some(client_key_id)) =
                    (labels.get(SANDBOX_LABEL), labels.get(KEY_LABEL))
                else {
                    continue;
                };
                let info = sandbox.info().await.ok();
                let created_at = info
                    .as_ref()
                    .and_then(|info| info.created_at)
                    .unwrap_or_else(Utc::now);
                let stopped = info.as_ref().is_some_and(|info| {
                    !matches!(
                        info.status,
                        SandboxStatus::Running
                            | SandboxStatus::Paused
                            | SandboxStatus::Starting
                            | SandboxStatus::Draining
                    )
                });
                out.push(TrackedSandbox {
                    key: SandboxKey {
                        skill_space_id: skill_space_id.to_string(),
                        client_key_id: client_key_id.clone(),
                        sandbox_id: sandbox_id.clone(),
                    },
                    last_active: parse_last_active(&labels, Some(created_at)),
                    expires_at: parse_expiry(&labels, Some(created_at)),
                    stopped,
                });
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(out),
            }
        }
    }

    async fn write_guest_file(&self, key: &SandboxKey, path: &str, bytes: &[u8]) -> Result<()> {
        let sandbox = Sandbox::get(&key.sandbox_name()).await.map_err(|err| {
            AppError::internal(format!("failed to find sandbox for resource write: {err}"))
        })?;
        if let Some(parent) = path.rsplit_once('/').map(|(parent, _)| parent) {
            sandbox.fs().mkdir(parent).await.map_err(|err| {
                AppError::internal(format!("failed to create resource directory: {err}"))
            })?;
        }
        sandbox
            .fs()
            .write(path, bytes)
            .await
            .map_err(|err| AppError::internal(format!("failed to write resource file: {err}")))
    }

    async fn read_guest_file(&self, key: &SandboxKey, path: &str) -> Result<Option<Vec<u8>>> {
        let Ok(sandbox) = Sandbox::get(&key.sandbox_name()).await else {
            return Ok(None);
        };
        if !sandbox.fs().exists(path).await.unwrap_or(false) {
            return Ok(None);
        }
        match sandbox.fs().read(path).await {
            Ok(bytes) => Ok(Some(bytes.to_vec())),
            Err(err) => Err(AppError::internal(format!(
                "failed to read resource file: {err}"
            ))),
        }
    }

    async fn read_guest_file_limited(
        &self,
        key: &SandboxKey,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>> {
        let Ok(sandbox) = Sandbox::get(&key.sandbox_name()).await else {
            return Ok(None);
        };
        if !sandbox.fs().exists(path).await.unwrap_or(false) {
            return Ok(None);
        }
        let metadata =
            sandbox.fs().stat(path).await.map_err(|err| {
                AppError::internal(format!("failed to inspect guest file: {err}"))
            })?;
        if metadata.kind != FsEntryKind::File {
            return Err(AppError::BadRequest("not a regular file".into()));
        }
        if metadata.size > max_bytes as u64 {
            return Err(AppError::BadRequest(format!(
                "file exceeds the {max_bytes} byte limit"
            )));
        }
        let mut stream = sandbox
            .fs()
            .read_stream(path)
            .await
            .map_err(|err| AppError::internal(format!("failed to read guest file: {err}")))?;
        let mut bytes = Vec::with_capacity(metadata.size as usize);
        while let Some(chunk) = stream
            .recv()
            .await
            .map_err(|err| AppError::internal(format!("failed to read guest file: {err}")))?
        {
            if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
                return Err(AppError::BadRequest(format!(
                    "file exceeds the {max_bytes} byte limit"
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Some(bytes))
    }

    async fn remove_guest_file(&self, key: &SandboxKey, path: &str) -> Result<()> {
        let Ok(sandbox) = Sandbox::get(&key.sandbox_name()).await else {
            return Ok(());
        };
        if !sandbox.fs().exists(path).await.unwrap_or(false) {
            return Ok(());
        }
        sandbox
            .fs()
            .remove(path)
            .await
            .map_err(|err| AppError::internal(format!("failed to remove resource file: {err}")))
    }
}

/// Retains at most `limit` bytes while allowing the caller to continue draining
/// the stream so the guest process cannot block on an unconsumed output window.
fn append_capped(output: &mut Vec<u8>, chunk: &[u8], limit: usize) -> bool {
    let remaining = limit.saturating_sub(output.len());
    let retained = chunk.len().min(remaining);
    output.extend_from_slice(&chunk[..retained]);
    retained < chunk.len()
}

/// Creates a host cache directory and canonicalizes it. The guest runs as a
/// different uid (e.g. `circleci` in cimg), so the bind mount must be writable.
fn ensure_cache_dir(path: &Path, mode: u32) -> Result<PathBuf> {
    #[cfg(not(unix))]
    let _ = mode;
    std::fs::create_dir_all(path)
        .map_err(|err| AppError::internal(format!("failed to create cache directory: {err}")))?;
    #[cfg(unix)]
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|err| AppError::internal(format!("failed to set cache permissions: {err}")))?;
    std::fs::canonicalize(path)
        .map_err(|err| AppError::internal(format!("failed to resolve cache directory: {err}")))
}

async fn cleanup_failed_create(name: &str) {
    if let Ok(sandbox) = Sandbox::get(name).await {
        let _ = sandbox.kill_with_timeout(STOP_TIMEOUT).await;
        let _ = Sandbox::remove(name).await;
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, Utc};
    use microsandbox::{NetworkAction, NetworkPolicy};

    use super::{StoppedSandbox, append_capped, policy_with_default_egress, prune_stopped_names};
    use crate::sandbox::spec::NetworkDefaultEgress;

    fn stopped(name: &str, space: &str, principal: &str, minutes_ago: i64) -> StoppedSandbox {
        StoppedSandbox {
            name: name.into(),
            space: space.into(),
            principal: principal.into(),
            last_active: Utc::now() - Duration::minutes(minutes_ago),
        }
    }

    #[test]
    fn egress_override_preserves_other_microsandbox_policy_defaults() {
        let default_policy = NetworkPolicy::default();
        let allow_policy = policy_with_default_egress(NetworkDefaultEgress::Allow);
        let deny_policy = policy_with_default_egress(NetworkDefaultEgress::Deny);

        assert_eq!(allow_policy.default_egress, NetworkAction::Allow);
        assert_eq!(deny_policy.default_egress, NetworkAction::Deny);
        assert_eq!(allow_policy.default_ingress, default_policy.default_ingress);
        assert_eq!(allow_policy.rules.len(), default_policy.rules.len());
    }

    #[test]
    fn output_capture_stays_within_limit_while_reporting_truncation() {
        let mut output = Vec::new();
        assert!(!append_capped(&mut output, b"abc", 4));
        assert!(append_capped(&mut output, b"def", 4));
        assert!(append_capped(&mut output, b"g", 4));
        assert_eq!(output, b"abcd");
    }

    #[test]
    fn stopped_cap_prunes_oldest_per_principal_then_per_space() {
        let stopped = vec![
            stopped("p1-old", "space-a", "alice", 90),
            stopped("p1-new", "space-a", "alice", 20),
            stopped("p2-old", "space-a", "bob", 80),
            stopped("p2-new", "space-a", "bob", 10),
            stopped("p3-only", "space-a", "carol", 30),
        ];
        // Principal cap 1 evicts p1-old and p2-old; the 3 remaining sandboxes
        // fit the space cap of 3.
        assert_eq!(
            prune_stopped_names(&stopped, 1, 3),
            vec!["p1-old", "p2-old"]
        );
    }

    #[test]
    fn stopped_cap_allows_cross_principal_eviction_for_space_bound() {
        let stopped = vec![
            stopped("alice-old", "space-a", "alice", 90),
            stopped("bob-new", "space-a", "bob", 10),
        ];
        assert_eq!(prune_stopped_names(&stopped, 5, 1), vec!["alice-old"]);
    }
}
