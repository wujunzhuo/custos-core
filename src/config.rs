use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

use crate::error::{AppError, Result};

/// Default and fallback threshold for passing a script as a single `bash -c`
/// argument. Larger scripts are written to a hidden guest file instead.
pub const DEFAULT_MAX_CODE_BYTES: usize = 100 * 1024;

/// Maximum bytes of sandbox stdout/stderr retained per execution.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// HTTP server and externally visible URL.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    /// Public URL used when generating client bundles. When null it is
    /// inferred from the request Host header.
    pub public_url: Option<String>,
    /// Hard upper bound for any request body accepted by core routes.
    pub body_limit_bytes: usize,
    /// Route-specific MCP request cap, further constrained by
    /// `body_limit_bytes`.
    pub mcp_body_limit_bytes: usize,
    /// Route-specific multipart upload cap, including multipart framing, and
    /// further constrained by `body_limit_bytes`.
    pub upload_body_limit_bytes: usize,
    /// MCP client call timeout advertised in generated client configs, in ms.
    pub mcp_timeout_ms: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:9070".parse().expect("valid default bind"),
            public_url: None,
            body_limit_bytes: DEFAULT_UPLOAD_BODY_LIMIT_BYTES,
            mcp_body_limit_bytes: 2 * 1024 * 1024,
            upload_body_limit_bytes: DEFAULT_UPLOAD_BODY_LIMIT_BYTES,
            mcp_timeout_ms: 300_000,
        }
    }
}

/// Default sliding lifetime of a persistent sandbox when `run_code` omits
/// `ttl_seconds`.
pub const DEFAULT_SANDBOX_TTL_SECS: u64 = 6 * 60 * 60;

/// Maximum sliding lifetime a consumer can request for a persistent sandbox.
pub const MAX_SANDBOX_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Default inactivity timeout before a running or paused sandbox is stopped,
/// releasing memory while keeping its disk state.
pub const DEFAULT_SANDBOX_IDLE_STOP_MINUTES: u64 = 15;

/// Default cap on sandboxes per principal (running, paused or stopped). The
/// least recently used sandbox is reclaimed when a new sandbox would exceed
/// this limit.
pub const DEFAULT_MAX_SANDBOXES_PER_PRINCIPAL: usize = 5;

/// Default hard cap on sandboxes per skill space (running, paused or stopped).
/// JWT `sub` and the service key's on-behalf-of subject are caller-controlled,
/// so principal counts cannot be bounded server-side; the space is the real
/// disk boundary.
pub const DEFAULT_MAX_SANDBOXES_PER_SPACE: usize = 50;

/// A running or paused sandbox must have been idle this long before admission
/// may reclaim it under a cap. Stopped sandboxes are always reclaimable.
pub const DEFAULT_SANDBOX_EVICTION_IDLE_MINUTES: u64 = 30;

/// Default inactivity window for uploaded/generated session files when a
/// persistent agent does not specify `ttl_seconds`.
pub const DEFAULT_FILE_TTL_SECS: u64 = 72 * 60 * 60;

/// Fixed inactivity window for sandbox and session-file lifetimes in
/// server-generated memory sessions. This lifetime is not caller-configurable.
pub const MEMORY_SESSION_TTL_SECS: u64 = 2 * 60 * 60;
/// Compatibility alias retained for callers that referenced the file-specific
/// name before the TTL was applied to the complete memory-session lifecycle.
pub const MEMORY_SESSION_FILE_TTL_SECS: u64 = MEMORY_SESSION_TTL_SECS;

/// Minimum inactivity window a caller can request for persistent session files.
pub const MIN_FILE_TTL_SECS: u64 = 60 * 60;

/// Maximum inactivity window a caller can request for session files.
pub const MAX_FILE_TTL_SECS: u64 = 14 * 24 * 60 * 60;

/// Maximum size of one uploaded session file.
pub const MAX_SANDBOX_FILE_BYTES: usize = 100 * 1024 * 1024;

/// Allows the maximum file size plus multipart headers and framing.
pub const DEFAULT_UPLOAD_BODY_LIMIT_BYTES: usize = MAX_SANDBOX_FILE_BYTES + 1024 * 1024;

/// Maximum number of files in one session's `uploads/` + `outputs/` directories.
pub const MAX_SANDBOX_FILE_COUNT: usize = 64;

/// Default cap on session-file bytes per principal.
pub const DEFAULT_MAX_FILE_BYTES_PER_PRINCIPAL: usize = 2 * 1024 * 1024 * 1024;

/// Default cap on session-file bytes per space.
pub const DEFAULT_MAX_FILE_BYTES_PER_SPACE: usize = 20 * 1024 * 1024 * 1024;

/// Sandbox execution, resource limits and sandbox lifecycle.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxConfig {
    /// Host root for per-skill_space uv caches. Each space gets its own subdirectory.
    pub uv_cache_dir: PathBuf,
    /// Host root for per-skill_space pnpm caches. Each space gets its own subdirectory.
    pub pnpm_cache_dir: PathBuf,
    /// Development only: allow sandboxes to reach host/private addresses.
    pub network_egress_allow_private: bool,
    pub max_concurrent_runs: usize,
    pub queue_timeout_secs: u64,
    /// Stop a running or paused sandbox after this many minutes of inactivity,
    /// releasing memory while keeping its disk state. `None` selects the
    /// 15-minute default.
    pub idle_stop_minutes: Option<u64>,
    /// Cap on unexpired sandboxes (including stopped ones) per principal.
    /// Creating a new sandbox past this limit reclaims the least recently used
    /// eligible one.
    pub max_sandboxes_per_principal: usize,
    /// Hard cap on unexpired sandboxes (including stopped ones) per space.
    /// Bounds disk regardless of how many JWT/service-key principals the
    /// caller synthesizes.
    pub max_sandboxes_per_space: usize,
    /// Minimum idle time before an admission limit may reclaim a running or
    /// paused sandbox. Stopped sandboxes are always eligible.
    pub sandbox_eviction_idle_minutes: u64,
    /// Host root for session files bind-mounted into sandboxes at
    /// `$HOME/uploads` and `$HOME/outputs`. Files outlive sandbox deletion.
    pub sandbox_files_dir: PathBuf,
    /// Cap on session-file bytes retained per principal.
    pub max_file_bytes_per_principal: usize,
    /// Cap on session-file bytes retained per space.
    pub max_file_bytes_per_space: usize,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            uv_cache_dir: PathBuf::from("data/uv-cache"),
            pnpm_cache_dir: PathBuf::from("data/pnpm-cache"),
            network_egress_allow_private: false,
            max_concurrent_runs: 64,
            queue_timeout_secs: 60,
            idle_stop_minutes: None,
            max_sandboxes_per_principal: DEFAULT_MAX_SANDBOXES_PER_PRINCIPAL,
            max_sandboxes_per_space: DEFAULT_MAX_SANDBOXES_PER_SPACE,
            sandbox_eviction_idle_minutes: DEFAULT_SANDBOX_EVICTION_IDLE_MINUTES,
            sandbox_files_dir: PathBuf::from("data/sandbox-files"),
            max_file_bytes_per_principal: DEFAULT_MAX_FILE_BYTES_PER_PRINCIPAL,
            max_file_bytes_per_space: DEFAULT_MAX_FILE_BYTES_PER_SPACE,
        }
    }
}

impl SandboxConfig {
    pub fn queue_timeout(&self) -> Duration {
        Duration::from_secs(self.queue_timeout_secs)
    }

    pub fn idle_stop(&self) -> Duration {
        let minutes = self
            .idle_stop_minutes
            .unwrap_or(DEFAULT_SANDBOX_IDLE_STOP_MINUTES);
        Duration::from_secs(minutes.saturating_mul(60))
    }
}

/// Static resource blob storage. Only the local backend is implemented today;
/// S3-compatible storage is reserved for multi-node deployments.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// `local` uses a host directory; `s3` is reserved for a future backend.
    pub backend: String,
    /// Root directory for the local backend.
    pub local_root: PathBuf,
    /// Maximum size of a single resource served through MCP.
    pub max_resource_bytes: usize,
    /// Relative prefix used when mirroring resources into a sandbox.
    pub resource_prefix: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            backend: "local".into(),
            local_root: PathBuf::from("data/blobs"),
            max_resource_bytes: 10 * 1024 * 1024,
            resource_prefix: "resources".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    pub level: String,
    pub format: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info,tower_http=warn,sqlx=warn".into(),
            format: "pretty".into(),
        }
    }
}

/// Core configuration subset; the host config may embed this with `#[serde(flatten)]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct CoreConfig {
    pub server: ServerConfig,
    pub sandbox: SandboxConfig,
    pub storage: StorageConfig,
    pub logging: LoggingConfig,
}

impl CoreConfig {
    pub fn validate(&self) -> Result<()> {
        if self.server.body_limit_bytes == 0
            || self.server.mcp_body_limit_bytes == 0
            || self.server.upload_body_limit_bytes == 0
        {
            return Err(AppError::BadRequest(
                "server request body limits must be greater than zero".into(),
            ));
        }
        if self.sandbox.idle_stop().is_zero() {
            return Err(AppError::BadRequest(
                "sandbox idle stop must be greater than zero".into(),
            ));
        }
        if self.sandbox.max_sandboxes_per_principal == 0 {
            return Err(AppError::BadRequest(
                "sandbox.max_sandboxes_per_principal must be greater than zero".into(),
            ));
        }
        if self.sandbox.max_sandboxes_per_space < self.sandbox.max_sandboxes_per_principal {
            return Err(AppError::BadRequest(
                "sandbox.max_sandboxes_per_space must be >= max_sandboxes_per_principal".into(),
            ));
        }
        if self.sandbox.sandbox_eviction_idle_minutes == 0 {
            return Err(AppError::BadRequest(
                "sandbox.sandbox_eviction_idle_minutes must be greater than zero".into(),
            ));
        }
        if self.sandbox.max_file_bytes_per_principal == 0
            || self.sandbox.max_file_bytes_per_space == 0
        {
            return Err(AppError::BadRequest(
                "sandbox file byte caps must be greater than zero".into(),
            ));
        }
        if self.storage.backend != "local" {
            return Err(AppError::BadRequest(
                "storage.backend must be 'local' (S3 is not implemented yet)".into(),
            ));
        }
        let prefix = self.storage.resource_prefix.trim();
        if prefix.is_empty()
            || prefix.starts_with('/')
            || prefix
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(AppError::BadRequest(
                "storage.resource_prefix must be a safe relative path".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        CoreConfig, DEFAULT_FILE_TTL_SECS, DEFAULT_MAX_FILE_BYTES_PER_PRINCIPAL,
        DEFAULT_MAX_FILE_BYTES_PER_SPACE, DEFAULT_MAX_SANDBOXES_PER_PRINCIPAL,
        DEFAULT_MAX_SANDBOXES_PER_SPACE, DEFAULT_SANDBOX_EVICTION_IDLE_MINUTES,
        DEFAULT_SANDBOX_IDLE_STOP_MINUTES, DEFAULT_SANDBOX_TTL_SECS, MAX_FILE_TTL_SECS,
        MAX_SANDBOX_TTL_SECS, MEMORY_SESSION_FILE_TTL_SECS, MIN_FILE_TTL_SECS,
    };

    #[test]
    fn config_defaults_are_loaded_with_serde_default() {
        let config: CoreConfig = serde_yaml::from_str("{}").unwrap();
        assert_eq!(
            config.sandbox.uv_cache_dir.to_string_lossy(),
            "data/uv-cache"
        );
        assert_eq!(
            config.sandbox.pnpm_cache_dir.to_string_lossy(),
            "data/pnpm-cache"
        );
        assert_eq!(config.sandbox.idle_stop_minutes, None);
        assert_eq!(
            config.sandbox.idle_stop(),
            Duration::from_secs(DEFAULT_SANDBOX_IDLE_STOP_MINUTES * 60)
        );
        assert_eq!(DEFAULT_SANDBOX_TTL_SECS, 6 * 60 * 60);
        assert_eq!(MAX_SANDBOX_TTL_SECS, 7 * 24 * 60 * 60);
        assert_eq!(
            config.sandbox.max_sandboxes_per_principal,
            DEFAULT_MAX_SANDBOXES_PER_PRINCIPAL
        );
        assert_eq!(DEFAULT_MAX_SANDBOXES_PER_PRINCIPAL, 5);
        assert_eq!(
            config.sandbox.max_sandboxes_per_space,
            DEFAULT_MAX_SANDBOXES_PER_SPACE
        );
        assert_eq!(DEFAULT_MAX_SANDBOXES_PER_SPACE, 50);
        assert_eq!(
            config.sandbox.sandbox_eviction_idle_minutes,
            DEFAULT_SANDBOX_EVICTION_IDLE_MINUTES
        );
        assert_eq!(
            config.sandbox.sandbox_files_dir.to_string_lossy(),
            "data/sandbox-files"
        );
        assert_eq!(DEFAULT_FILE_TTL_SECS, 72 * 60 * 60);
        assert_eq!(MEMORY_SESSION_FILE_TTL_SECS, 2 * 60 * 60);
        assert_eq!(MIN_FILE_TTL_SECS, 60 * 60);
        assert_eq!(MAX_FILE_TTL_SECS, 14 * 24 * 60 * 60);
        assert_eq!(
            config.sandbox.max_file_bytes_per_principal,
            DEFAULT_MAX_FILE_BYTES_PER_PRINCIPAL
        );
        assert_eq!(
            config.sandbox.max_file_bytes_per_space,
            DEFAULT_MAX_FILE_BYTES_PER_SPACE
        );
        assert!(!config.sandbox.network_egress_allow_private);
        assert_eq!(config.server.mcp_body_limit_bytes, 2 * 1024 * 1024);
        assert_eq!(
            config.server.upload_body_limit_bytes,
            super::DEFAULT_UPLOAD_BODY_LIMIT_BYTES
        );
        assert!(config.validate().is_ok());
    }

    #[test]
    fn zero_idle_stop_is_rejected() {
        let config: CoreConfig = serde_yaml::from_str("sandbox:\n  idle_stop_minutes: 0").unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn zero_request_body_limits_are_rejected() {
        let config: CoreConfig =
            serde_yaml::from_str("server:\n  mcp_body_limit_bytes: 0").unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn sandbox_limit_below_principal_limit_is_rejected() {
        let config: CoreConfig =
            serde_yaml::from_str("sandbox:\n  max_sandboxes_per_space: 2").unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn partial_sections_keep_their_defaults() {
        let config: CoreConfig =
            serde_yaml::from_str("sandbox:\n  idle_stop_minutes: 3\nlogging:\n  format: json")
                .unwrap();
        assert_eq!(config.sandbox.idle_stop_minutes, Some(3));
        assert_eq!(config.sandbox.idle_stop(), Duration::from_secs(3 * 60));
        assert_eq!(config.logging.format, "json");
        assert_eq!(config.logging.level, "info,tower_http=warn,sqlx=warn");
    }

    #[test]
    fn legacy_idle_stop_hours_is_rejected() {
        assert!(serde_yaml::from_str::<CoreConfig>("sandbox:\n  idle_stop_hours: 2").is_err());
    }
}
