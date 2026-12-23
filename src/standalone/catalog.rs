//! YAML-backed Skill catalog with dynamic reload and no database.
//!
//! `skills/<skill_id>/skill.yaml` holds the Skill definition; `resources/`
//! holds static files. Any change to either is picked up on the next port
//! call, and `version()` advances so clients refresh their cached catalog.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::blob::{BlobStore, validate_filename, validate_resource_name};
use crate::error::{AppError, Result};
use crate::model::{OutlineItem, ResourceInfo, SkillSpace};
use crate::ports::{ResourceMeta, SkillCatalog, SkillInfo, SkillMeta};
use crate::sandbox::SandboxOverrides;

use super::config::StandaloneConfig;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillDoc {
    skill_id: String,
    name: String,
    description: String,
    #[serde(default)]
    system_prompt_snippet: String,
    #[serde(default)]
    outline: Vec<OutlineItem>,
    #[serde(default)]
    output_schema: Value,
    #[serde(default)]
    required_env_var: Vec<String>,
}

#[derive(Clone)]
struct LoadedSkill {
    info: SkillInfo,
    resources: Vec<ResourceMeta>,
}

#[derive(Clone)]
struct Snapshot {
    signature: String,
    version: DateTime<Utc>,
    skills: HashMap<String, LoadedSkill>,
}

pub struct FileSkillCatalog {
    dir: PathBuf,
    blob: Arc<dyn BlobStore>,
    profile: SandboxOverrides,
    space: SkillSpace,
    snapshot: RwLock<Option<Snapshot>>,
}

impl FileSkillCatalog {
    pub fn new(config: &StandaloneConfig, blob: Arc<dyn BlobStore>) -> Self {
        Self {
            dir: config.skills_dir.clone(),
            blob,
            profile: config.profile.clone(),
            space: SkillSpace {
                id: config.skill_space_id.clone(),
                name: config.skill_space_id.clone(),
                created_at: Utc::now(),
            },
            snapshot: RwLock::new(None),
        }
    }

    /// Computes a signature over all Skill YAML files and resource files.
    async fn signature(&self) -> String {
        let mut entries = Vec::new();
        for skill_dir in read_subdirs(&self.dir).await {
            let manifest = skill_dir.join("skill.yaml");
            if let Ok(meta) = tokio::fs::symlink_metadata(&manifest).await {
                entries.push((manifest, meta.len(), mtime(&meta)));
            }
            collect_files(&skill_dir.join("resources"), &mut entries).await;
        }
        entries.sort();
        let mut hasher = Sha256::new();
        for (path, len, modified) in entries {
            hasher.update(path.to_string_lossy().as_bytes());
            hasher.update(len.to_le_bytes());
            hasher.update(modified.to_le_bytes());
        }
        hex::encode(hasher.finalize())
    }

    /// Reloads only when the directory signature changed.
    async fn refresh(&self) -> Result<Snapshot> {
        let signature = self.signature().await;
        {
            let guard = self.snapshot.read().await;
            if let Some(snapshot) = guard.as_ref()
                && snapshot.signature == signature
            {
                return Ok(snapshot.clone());
            }
        }
        let mut skills = HashMap::new();
        for skill_dir in read_subdirs(&self.dir).await {
            let manifest = skill_dir.join("skill.yaml");
            let raw = match tokio::fs::read_to_string(&manifest).await {
                Ok(raw) => raw,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(AppError::internal(format!(
                        "failed to read {}: {err}",
                        manifest.display()
                    )));
                }
            };
            let doc: SkillDoc = serde_yaml::from_str(&raw).map_err(|err| {
                AppError::BadRequest(format!("invalid {}: {err}", manifest.display()))
            })?;
            if doc.skill_id.trim().is_empty() || validate_filename(&doc.skill_id).is_err() {
                return Err(AppError::BadRequest(format!(
                    "invalid skill_id in {}",
                    manifest.display()
                )));
            }
            let (resources, resource_infos) =
                self.load_resources(&skill_dir.join("resources")).await?;
            let info = SkillInfo {
                skill_id: doc.skill_id.clone(),
                name: doc.name,
                description: doc.description,
                system_prompt_snippet: doc.system_prompt_snippet,
                outline: doc.outline,
                output_schema: doc.output_schema,
                required_env_var: doc.required_env_var,
                updated_at: Utc::now(),
                resource: resource_infos,
            };
            skills.insert(doc.skill_id, LoadedSkill { info, resources });
        }
        let version = skills
            .values()
            .map(|skill| skill.info.updated_at)
            .max()
            .unwrap_or_else(Utc::now);
        let snapshot = Snapshot {
            signature,
            version,
            skills,
        };
        *self.snapshot.write().await = Some(snapshot.clone());
        Ok(snapshot)
    }

    async fn load_resources(&self, dir: &Path) -> Result<(Vec<ResourceMeta>, Vec<ResourceInfo>)> {
        let mut entries = Vec::new();
        collect_files(dir, &mut entries).await;
        let mut metas = Vec::new();
        let mut infos = Vec::new();
        for (path, len, _) in entries {
            if len > crate::config::DEFAULT_MAX_CODE_BYTES as u64 * 64 {
                return Err(AppError::BadRequest(format!(
                    "resource '{}' is too large",
                    path.display()
                )));
            }
            let name = path
                .strip_prefix(dir)
                .map_err(AppError::internal)?
                .to_string_lossy()
                .replace('\\', "/");
            validate_resource_name(&name)?;
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|err| AppError::internal(format!("failed to read resource: {err}")))?;
            let sha256 = hex::encode(Sha256::digest(&bytes));
            self.blob.put(&sha256, &bytes).await?;
            let (content_type, encoding) = crate::resource_util::classify(&name, &bytes);
            metas.push(ResourceMeta {
                name: name.clone(),
                sha256: sha256.clone(),
                blob_key: sha256.clone(),
            });
            infos.push(ResourceInfo {
                name,
                usage: "both".into(),
                size: bytes.len() as i64,
                sha256,
                content_type,
                encoding,
            });
        }
        Ok((metas, infos))
    }
}

#[async_trait]
impl SkillCatalog for FileSkillCatalog {
    async fn version(&self, _space_id: &str) -> Result<String> {
        Ok(self
            .refresh()
            .await?
            .version
            .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
    }

    async fn list(&self, _space_id: &str) -> Result<Vec<SkillMeta>> {
        let snapshot = self.refresh().await?;
        let mut out: Vec<SkillMeta> = snapshot
            .skills
            .values()
            .map(|skill| SkillMeta {
                skill_id: skill.info.skill_id.clone(),
                name: skill.info.name.clone(),
                description: skill.info.description.clone(),
                updated_at: skill.info.updated_at,
            })
            .collect();
        out.sort_by(|a, b| a.skill_id.cmp(&b.skill_id));
        Ok(out)
    }

    async fn get_info(&self, _space_id: &str, skill_id: &str) -> Result<Option<SkillInfo>> {
        let snapshot = self.refresh().await?;
        Ok(snapshot
            .skills
            .get(skill_id)
            .map(|skill| skill.info.clone()))
    }

    async fn resources(&self, _space_id: &str, skill_id: &str) -> Result<Vec<ResourceMeta>> {
        let snapshot = self.refresh().await?;
        Ok(snapshot
            .skills
            .get(skill_id)
            .map(|skill| skill.resources.clone())
            .unwrap_or_default())
    }

    async fn sandbox_overrides(&self, _space_id: &str) -> Result<SandboxOverrides> {
        Ok(self.profile.clone())
    }

    async fn spaces(&self) -> Result<Vec<SkillSpace>> {
        Ok(vec![self.space.clone()])
    }
}

fn mtime(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0)
}

async fn read_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.path().is_dir() {
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

async fn collect_files(dir: &Path, out: &mut Vec<(PathBuf, u64, i64)>) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(meta) = tokio::fs::symlink_metadata(entry.path()).await else {
            continue;
        };
        if meta.is_dir() {
            Box::pin(collect_files(&entry.path(), out)).await;
        } else if meta.is_file() {
            out.push((entry.path(), meta.len(), mtime(&meta)));
        }
    }
}
