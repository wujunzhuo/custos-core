//! Single-file configuration for the standalone core service.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::CoreConfig;
use crate::error::{AppError, Result};
use crate::sandbox::SandboxOverrides;

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct StandaloneConfig {
    /// Semantic single-space scope injected into `CUSTOS_CONTEXT.space` and
    /// used for cache/session-file directories. Not a UUID or account id.
    pub skill_space_id: String,
    /// Directory of `skills/<id>/skill.yaml` + `resources/`.
    pub skills_dir: PathBuf,
    /// Plain environment values injected into every sandbox execution.
    pub env: HashMap<String, String>,
    /// Optional shared bearer token. When unset, the service is expected to
    /// bind to loopback and is unauthenticated.
    pub auth_token: Option<String>,
    /// Optional sandbox runtime overrides.
    pub profile: SandboxOverrides,
    #[serde(flatten)]
    pub core: CoreConfig,
}

impl Default for StandaloneConfig {
    fn default() -> Self {
        Self {
            skill_space_id: "custos_team".into(),
            skills_dir: PathBuf::from("skills"),
            env: HashMap::new(),
            auth_token: None,
            profile: SandboxOverrides::default(),
            core: CoreConfig::default(),
        }
    }
}

impl StandaloneConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|err| {
            AppError::BadRequest(format!(
                "failed to read config file {}: {err}",
                path.display()
            ))
        })?;
        let config: Self = serde_yaml::from_str(&raw).map_err(|err| {
            AppError::BadRequest(format!(
                "failed to parse config file {}: {err}",
                path.display()
            ))
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        self.core.validate()?;
        if self.skill_space_id.trim().is_empty()
            || self.skill_space_id.len() > 128
            || self.skill_space_id.contains('/')
            || self.skill_space_id.contains('\\')
            || self
                .skill_space_id
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || self.skill_space_id.chars().any(char::is_control)
        {
            return Err(AppError::BadRequest(
                "skill_space_id must be a safe non-empty scope name".into(),
            ));
        }
        Ok(())
    }
}
