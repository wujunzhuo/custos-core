use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

use super::image::{SANDBOX_IMAGE, SandboxCapabilities};

const DEFAULT_CPUS: u64 = 1;
const DEFAULT_MEMORY_MIB: u64 = 512;
const DEFAULT_TIMEOUT_SECS: u64 = 300;
pub const MAX_SANDBOX_CPUS: i64 = 1_i64;
pub const MAX_SANDBOX_MEMORY_MIB: i64 = 512_i64;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetworkDefaultEgress {
    Allow,
    Deny,
}

/// Per-profile overrides. Every field is optional; unspecified fields come
/// from the platform defaults. The image is fixed platform-wide.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct SandboxOverrides {
    pub cpus: Option<i64>,
    pub memory_mib: Option<i64>,
    pub timeout_secs: Option<i64>,
}

/// The fully resolved runtime settings for one execution. Also returned in
/// `SkillConfig` so the model sees exactly what will run.
#[derive(Clone, Debug, Serialize)]
pub struct SandboxSpec {
    pub image: String,
    pub guest_home_dir: PathBuf,
    pub cpus: u8,
    pub memory_mib: u32,
    pub timeout_secs: u64,
    pub network_default_egress: Option<NetworkDefaultEgress>,
    pub capabilities: SandboxCapabilities,
}

impl SandboxSpec {
    pub fn resolve(overrides: &SandboxOverrides, allow_private_egress: bool) -> Result<Self> {
        let image = SANDBOX_IMAGE;

        let cpus_value = positive(overrides.cpus.unwrap_or(DEFAULT_CPUS as i64), "cpus")?;
        if cpus_value > MAX_SANDBOX_CPUS {
            return Err(AppError::BadRequest(format!(
                "cpus must not exceed {MAX_SANDBOX_CPUS}"
            )));
        }
        let cpus = u8::try_from(cpus_value)
            .map_err(|_| AppError::BadRequest("cpus is out of range".into()))?;
        let memory_value = positive(
            overrides.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB as i64),
            "memory_mib",
        )?;
        if memory_value > MAX_SANDBOX_MEMORY_MIB {
            return Err(AppError::BadRequest(format!(
                "memory_mib must not exceed {MAX_SANDBOX_MEMORY_MIB}"
            )));
        }
        let memory_mib = u32::try_from(memory_value)
            .map_err(|_| AppError::BadRequest("memory_mib is out of range".into()))?;
        let timeout_secs = u64::try_from(positive(
            overrides
                .timeout_secs
                .unwrap_or(DEFAULT_TIMEOUT_SECS as i64),
            "timeout_secs",
        )?)
        .map_err(|_| AppError::BadRequest("timeout_secs is out of range".into()))?;

        Ok(Self {
            image: image.name.to_string(),
            guest_home_dir: PathBuf::from(image.guest_home_dir),
            cpus,
            memory_mib,
            timeout_secs,
            network_default_egress: allow_private_egress.then_some(NetworkDefaultEgress::Allow),
            capabilities: image.capabilities,
        })
    }

    pub fn guest_uv_cache_dir(&self) -> PathBuf {
        self.guest_home_dir.join("uv-cache")
    }
}

fn positive(value: i64, field: &str) -> Result<i64> {
    if value <= 0 {
        return Err(AppError::BadRequest(format!(
            "{field} must be greater than zero"
        )));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_resolve_to_the_default_preset() {
        let spec = SandboxSpec::resolve(&SandboxOverrides::default(), false).unwrap();
        assert_eq!(spec.image, SANDBOX_IMAGE.name);
        assert_eq!(spec.guest_home_dir, PathBuf::from("/home/circleci"));
        assert_eq!(spec.cpus, 1);
    }

    #[test]
    fn private_egress_flag_controls_network_policy() {
        let allowed = SandboxSpec::resolve(&SandboxOverrides::default(), true).unwrap();
        assert_eq!(
            allowed.network_default_egress,
            Some(NetworkDefaultEgress::Allow)
        );
        let blocked = SandboxSpec::resolve(&SandboxOverrides::default(), false).unwrap();
        assert_eq!(blocked.network_default_egress, None);
    }

    #[test]
    fn resource_overrides_are_applied() {
        let overrides = SandboxOverrides {
            cpus: Some(1),
            memory_mib: Some(512),
            timeout_secs: Some(60),
        };
        let spec = SandboxSpec::resolve(&overrides, false).unwrap();
        assert_eq!(spec.cpus, 1);
        assert_eq!(spec.memory_mib, 512);
        assert_eq!(spec.timeout_secs, 60);
    }

    #[test]
    fn overrides_outside_runtime_integer_ranges_are_rejected() {
        let overrides = SandboxOverrides {
            cpus: Some(MAX_SANDBOX_CPUS + 1),
            ..SandboxOverrides::default()
        };
        assert!(SandboxSpec::resolve(&overrides, false).is_err());

        let overrides = SandboxOverrides {
            memory_mib: Some(MAX_SANDBOX_MEMORY_MIB + 1),
            ..SandboxOverrides::default()
        };
        assert!(SandboxSpec::resolve(&overrides, false).is_err());
    }
}
