use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::error::{AppError, Result};

use super::spec::SandboxSpec;

/// Prefix of every sandbox name managed by Custos, also used when reaping.
pub const SANDBOX_NAME_PREFIX: &str = "custos-";

/// Identifies the one long-lived sandbox belonging to a sandbox.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct SandboxKey {
    pub skill_space_id: String,
    pub client_key_id: String,
    pub sandbox_id: String,
}

impl SandboxKey {
    /// Stable digest shared with sandbox names and labels. Neither the client
    /// key id nor the sandbox id becomes a path or name component directly.
    /// The complete composite key is included so equal principal/session ids
    /// in different spaces cannot resolve to the same microVM.
    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        for component in [
            self.skill_space_id.as_bytes(),
            self.client_key_id.as_bytes(),
            self.sandbox_id.as_bytes(),
        ] {
            hasher.update((component.len() as u64).to_be_bytes());
            hasher.update(component);
        }
        let digest = hex::encode(hasher.finalize());
        digest[..24].to_string()
    }

    pub fn sandbox_name(&self) -> String {
        format!("{}{}", SANDBOX_NAME_PREFIX, self.digest())
    }
}

#[derive(Clone, Debug)]
pub struct ExecutionRequest {
    pub key: SandboxKey,
    /// Skill-declared environment variables for this execution only.
    pub env: HashMap<String, String>,
    pub script: String,
    /// Capture limit for each stream, including redaction lookahead bytes.
    pub max_output_capture_bytes: usize,
    /// Fully resolved runtime settings, used only when a sandbox is created.
    pub spec: SandboxSpec,
}

#[derive(Clone, Debug)]
pub struct RawExecution {
    pub exit_code: i32,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Whether output was discarded after reaching the configured capture limit.
    pub output_truncated: bool,
    pub duration_ms: i64,
}

/// One unexpired sandbox occupying disk in a space, used by the sandbox quota
/// and the reaper to pick a least-recently-used victim.
#[derive(Clone, Debug)]
pub struct TrackedSandbox {
    pub key: SandboxKey,
    pub last_active: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// Memory has been released, disk state is retained. Stopped sandboxes are
    /// always eligible for reclamation under the per-principal/space caps.
    pub stopped: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ReaperOutcome {
    pub stopped: usize,
    pub removed: usize,
    pub failed: usize,
}

#[async_trait]
pub trait SandboxRunner: Send + Sync {
    /// Initializes host-side session-file retention before ensuring a sandbox.
    /// Runners that mount session files should preserve existing lease metadata.
    async fn prepare_session_files(&self, _key: &SandboxKey, _memory_session: bool) -> Result<()> {
        Ok(())
    }

    /// Reports whether a previously generated session id still belongs to a
    /// memory session. This lets callers keep its fixed lease after the id is
    /// returned and explicitly passed back on later tool calls.
    async fn is_memory_session(&self, _key: &SandboxKey) -> bool {
        false
    }

    /// Create, start, or resume this sandbox.
    async fn ensure(&self, key: &SandboxKey, spec: &SandboxSpec) -> Result<()>;
    /// Ensure a sandbox with the requested initial lease. Implementations that
    /// persist expiry metadata should apply it during creation, not only after
    /// startup, so a newly created sandbox cannot briefly inherit a longer TTL.
    async fn ensure_with_expiry(
        &self,
        key: &SandboxKey,
        spec: &SandboxSpec,
        _expires_at: DateTime<Utc>,
    ) -> Result<()> {
        self.ensure(key, spec).await?;
        Ok(())
    }
    /// Start or resume an existing sandbox without creating a new one or
    /// changing its expiry. Returns `false` when no usable sandbox exists.
    async fn resume_existing(&self, key: &SandboxKey) -> Result<bool>;
    /// Refresh the persisted `expires-at` and `last-active` labels after a
    /// `run_code` call.
    async fn touch(&self, key: &SandboxKey, expires_at: DateTime<Utc>) -> Result<()>;
    /// Refresh `last-active` on a read/resume without extending `expires-at`.
    async fn touch_activity(&self, _key: &SandboxKey) -> Result<()> {
        Ok(())
    }
    /// Run one script in a fresh process inside the sandbox.
    async fn execute(&self, request: ExecutionRequest) -> Result<RawExecution>;
    /// Suspend the sandbox, preserving its memory and processes.
    async fn pause(&self, key: &SandboxKey) -> Result<()>;
    /// Stop the sandbox, releasing memory while keeping its disk state.
    async fn stop(&self, key: &SandboxKey) -> Result<()>;
    /// Delete the sandbox and its persisted state.
    async fn remove(&self, key: &SandboxKey) -> Result<()>;
    /// Delete every sandbox carrying the given label, e.g. when a skill_space or client_key is removed.
    async fn remove_by_label(&self, label: &str, value: &str) -> Result<()>;
    /// Stop running/paused sandboxes idle beyond `idle_stop`, delete sandboxes
    /// past `expires-at`, and prune stopped sandboxes over the caps.
    async fn reap(&self) -> Result<ReaperOutcome>;
    /// List unexpired sandboxes carrying this space's label, with their last
    /// activity, expiry and stopped state. Host-side implementations default
    /// to no sandboxes.
    async fn list_for_space(&self, _skill_space_id: &str) -> Result<Vec<TrackedSandbox>> {
        Ok(Vec::new())
    }

    /// Host-side implementations default to no-op; the microVM runner mirrors
    /// Skill resources into the sandbox guest filesystem.
    async fn write_guest_file(&self, _key: &SandboxKey, _path: &str, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }

    async fn read_guest_file(&self, _key: &SandboxKey, _path: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Reads a guest file subject to a size limit. Implementations should
    /// enforce the limit before allocating the complete file (e.g. stat then a
    /// bounded stream). The compatibility fallback checks after the existing
    /// read method; remote runners should override it for pre-read protection.
    async fn read_guest_file_limited(
        &self,
        key: &SandboxKey,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>> {
        let Some(bytes) = self.read_guest_file(key, path).await? else {
            return Ok(None);
        };
        if bytes.len() > max_bytes {
            return Err(AppError::BadRequest(format!(
                "file exceeds the {max_bytes} byte limit"
            )));
        }
        Ok(Some(bytes))
    }

    async fn remove_guest_file(&self, _key: &SandboxKey, _path: &str) -> Result<()> {
        Ok(())
    }
}

/// Where the runner keeps host-side download cache data. Cache directories are
/// configured as roots; each skill_space gets its own subdirectory so sandboxes
/// from different spaces cannot read or poison each other's package cache.
#[derive(Clone, Debug)]
pub struct RunnerConfig {
    pub uv_cache_dir: PathBuf,
    pub pnpm_cache_dir: PathBuf,
    /// Logical prefix under $HOME where Skill resources are mirrored.
    pub resource_prefix: String,
    /// Inactivity before a running or paused sandbox is stopped (memory release).
    pub idle_stop: Duration,
    /// Cap on unexpired sandboxes per principal, including stopped ones.
    pub max_sandboxes_per_principal: usize,
    /// Cap on unexpired sandboxes per space, including stopped ones.
    pub max_sandboxes_per_space: usize,
    /// Host root for session files bind-mounted into sandboxes.
    pub sandbox_files_dir: PathBuf,
    pub max_file_bytes_per_principal: usize,
    pub max_file_bytes_per_space: usize,
}

/// Resolves `<root>/<skill_space_id>`. Space ids are server-generated hex, but
/// validate anyway so a bad id cannot escape the configured root.
pub fn space_cache_dir(root: &Path, skill_space_id: &str) -> Result<PathBuf> {
    if !valid_skill_space_id(skill_space_id) {
        return Err(AppError::BadRequest(
            "skill_space_id is not safe for a cache path".into(),
        ));
    }
    Ok(root.join(skill_space_id))
}

/// Validates the character set used for per-space cache path components.
pub fn valid_skill_space_id(skill_space_id: &str) -> bool {
    !skill_space_id.is_empty()
        && skill_space_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::{SandboxKey, space_cache_dir};

    #[test]
    fn cache_dirs_are_scoped_and_reject_unsafe_space_ids() {
        let root = std::path::Path::new("data/uv-cache");
        assert_eq!(
            space_cache_dir(root, "abc123").unwrap(),
            root.join("abc123")
        );
        assert!(space_cache_dir(root, "../escape").is_err());
        assert!(space_cache_dir(root, "").is_err());
    }

    #[test]
    fn sandbox_names_are_stable_and_do_not_leak_input() {
        let key = SandboxKey {
            skill_space_id: "space-1".into(),
            client_key_id: "key-1".into(),
            sandbox_id: "sandbox-1".into(),
        };
        assert_eq!(key.sandbox_name(), key.sandbox_name());
        assert_eq!(key.digest().len(), 24);
        assert!(!key.sandbox_name().contains("sandbox-1"));
        assert_ne!(
            key.sandbox_name(),
            SandboxKey {
                skill_space_id: "space-1".into(),
                client_key_id: "key-1".into(),
                sandbox_id: "sandbox-2".into(),
            }
            .sandbox_name()
        );
    }

    #[test]
    fn sandbox_names_are_scoped_to_the_skill_space() {
        let first = SandboxKey {
            skill_space_id: "service-a".into(),
            client_key_id: "same-principal".into(),
            sandbox_id: "same-session".into(),
        };
        let second = SandboxKey {
            skill_space_id: "service-b".into(),
            ..first.clone()
        };

        assert_ne!(first.digest(), second.digest());
        assert_ne!(first.sandbox_name(), second.sandbox_name());
    }
}
