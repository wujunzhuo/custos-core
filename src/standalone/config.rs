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
    /// Required static bearer token. Requests must present this token and may
    /// carry `x-custos-on-behalf-of` to derive a per-subject principal.
    pub auth_token: String,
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
            auth_token: String::new(),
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
        if let Ok(serde_yaml::Value::Mapping(mapping)) =
            serde_yaml::from_str::<serde_yaml::Value>(&raw)
        {
            for removed in ["service_token", "service_key_id"] {
                if mapping.contains_key(removed) {
                    return Err(AppError::BadRequest(format!(
                        "deprecated config field `{removed}` was removed; configure `auth_token` only"
                    )));
                }
            }
        }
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
        if self.auth_token.trim().is_empty() {
            return Err(AppError::BadRequest(
                "auth_token is required and must not be empty".into(),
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
                auth_token: "secret".into(),
                ..StandaloneConfig::default()
            };
            assert!(config.validate().is_ok(), "id={id}");
        }
        for id in ["", "two words", "space.name", "团队", "slash/name"] {
            let config = StandaloneConfig {
                skill_space_id: id.into(),
                auth_token: "secret".into(),
                ..StandaloneConfig::default()
            };
            assert!(config.validate().is_err(), "id={id}");
        }
    }

    #[test]
    fn auth_token_is_required() {
        assert!(StandaloneConfig::default().validate().is_err());
        let config = StandaloneConfig {
            auth_token: "   ".into(),
            ..StandaloneConfig::default()
        };
        assert!(config.validate().is_err());
    }
}
