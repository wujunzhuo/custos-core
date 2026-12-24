//! Single-file configuration for the standalone core service.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::CoreConfig;
use crate::error::{AppError, Result};
use crate::sandbox::{SandboxOverrides, valid_skill_space_id};

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct StandaloneConfig {
    /// Space scope injected into `CUSTOS_CONTEXT.space` and used for
    /// cache/session-file directories.
    pub skill_space_id: String,
    /// Directory of `skills/<id>/skill.yaml` + `resources/`.
    pub skills_dir: PathBuf,
    /// Plain environment values injected into every sandbox execution.
    pub env: HashMap<String, String>,
    /// Optional shared bearer token for local single-principal mode. When
    /// unset, the service is expected to bind to loopback and is
    /// unauthenticated.
    pub auth_token: Option<String>,
    /// Optional static service token. When set, requests must present this
    /// bearer token together with the fixed `x-custos-on-behalf-of` header to
    /// derive a per-subject principal.
    pub service_token: Option<String>,
    /// Stable key id included in per-subject principal derivation.
    pub service_key_id: String,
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
            service_token: None,
            service_key_id: "local".into(),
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
        if self
            .service_token
            .as_deref()
            .is_some_and(|token| token.trim().is_empty())
        {
            return Err(AppError::BadRequest(
                "service_token must not be empty when set".into(),
            ));
        }
        if self.service_key_id.trim().is_empty()
            || self.service_key_id.len() > 128
            || self.service_key_id.chars().any(char::is_control)
        {
            return Err(AppError::BadRequest(
                "service_key_id must be a safe non-empty identifier".into(),
            ));
        }
        if self.skill_space_id.len() > 128 || !valid_skill_space_id(&self.skill_space_id) {
            return Err(AppError::BadRequest(
                "skill_space_id must be a safe non-empty scope name".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::StandaloneConfig;

    #[test]
    fn skill_space_id_uses_cache_path_character_rules() {
        for id in ["space-name_1", "custosTeam9"] {
            let config = StandaloneConfig {
                skill_space_id: id.into(),
                ..StandaloneConfig::default()
            };
            assert!(config.validate().is_ok(), "id={id}");
        }
        for id in ["", "two words", "space.name", "团队", "slash/name"] {
            let config = StandaloneConfig {
                skill_space_id: id.into(),
                ..StandaloneConfig::default()
            };
            assert!(config.validate().is_err(), "id={id}");
        }
    }
}
