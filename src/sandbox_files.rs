//! Per-session files bind-mounted into sandboxes at `$HOME/uploads` and
//! `$HOME/outputs`. They are stored on the host, outlive sandbox deletion, and
//! are reclaimed by an inactivity TTL plus per-principal/space byte caps.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use chrono::{DateTime, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::blob::validate_filename;
use crate::config::{
    DEFAULT_FILE_TTL_SECS, MAX_FILE_TTL_SECS, MAX_SANDBOX_FILE_BYTES, MAX_SANDBOX_FILE_COUNT,
    MEMORY_SESSION_FILE_TTL_SECS, MIN_FILE_TTL_SECS,
};
use crate::error::{AppError, Result};
use crate::sandbox::SandboxKey;

const TTL_FILE: &str = ".ttl";
const ACTIVE_FILE: &str = ".active";
const MEMORY_SESSION_FILE: &str = ".memory-session";
const UPLOADS_DIR: &str = "uploads";
const OUTPUTS_DIR: &str = "outputs";

type SessionUsage = (PathBuf, usize, DateTime<Utc>);
type PrincipalSessionGroups = std::collections::BTreeMap<(PathBuf, PathBuf), Vec<SessionUsage>>;
type SpaceSessionGroups = std::collections::BTreeMap<PathBuf, Vec<SessionUsage>>;

/// Shown to agents and clients: session files are temporary, never durable storage.
pub const FILE_NOTICE: &str = "Session files are temporary and may be automatically deleted after inactivity; download and back up important files.";

#[derive(Clone, Debug)]
pub struct SessionPaths {
    pub session_dir: PathBuf,
    pub uploads_dir: PathBuf,
    pub outputs_dir: PathBuf,
}

#[derive(Clone, Debug, Serialize)]
pub struct SandboxFileInfo {
    /// Path relative to sandbox `$HOME`, e.g. `uploads/deck.pptx`.
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub modified_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct SandboxFiles {
    root: PathBuf,
    max_bytes_per_principal: usize,
    max_bytes_per_space: usize,
    /// Serializes upload quota checks and commits so parallel uploads cannot
    /// all pass against the same stale space usage snapshot.
    write_locks: Arc<StdMutex<std::collections::HashMap<String, Weak<Mutex<()>>>>>,
}

impl SandboxFiles {
    pub fn new(root: PathBuf, max_bytes_per_principal: usize, max_bytes_per_space: usize) -> Self {
        Self {
            root,
            max_bytes_per_principal,
            max_bytes_per_space,
            write_locks: Arc::new(StdMutex::new(std::collections::HashMap::new())),
        }
    }

    fn write_lock(&self, space_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .write_locks
            .lock()
            .expect("session file lock map poisoned");
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(space_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(space_id.to_string(), Arc::downgrade(&lock));
        lock
    }

    fn hash(value: &str) -> String {
        hex::encode(Sha256::digest(value.as_bytes()))
    }

    /// `root/<space_hash>/<principal_hash>/<sandbox_hash>`: hierarchical so
    /// space/principal subtrees can be removed without a database.
    pub fn session_dir(&self, key: &SandboxKey) -> PathBuf {
        self.root
            .join(Self::hash(&key.skill_space_id))
            .join(Self::hash(&key.client_key_id))
            .join(Self::hash(&key.sandbox_id))
    }

    /// Creates the bind-mount directories and initializes the TTL/activity
    /// markers. `ttl_secs`, when provided, overrides the TTL for persistent
    /// sessions; memory-session TTLs are fixed and cannot be overridden.
    pub async fn prepare(&self, key: &SandboxKey, ttl_secs: Option<u64>) -> Result<SessionPaths> {
        let paths = self.ensure_dirs(key).await?;
        let is_memory_session = tokio::fs::metadata(paths.session_dir.join(MEMORY_SESSION_FILE))
            .await
            .is_ok();
        if is_memory_session && ttl_secs.is_some() {
            return Err(AppError::BadRequest(
                "file TTL is fixed at 2 hours for memory sessions".into(),
            ));
        }
        let ttl = if is_memory_session {
            MEMORY_SESSION_FILE_TTL_SECS
        } else {
            ttl_secs.unwrap_or(DEFAULT_FILE_TTL_SECS)
        };
        if !(MIN_FILE_TTL_SECS..=MAX_FILE_TTL_SECS).contains(&ttl) {
            return Err(AppError::BadRequest(format!(
                "file ttl_seconds must be between {MIN_FILE_TTL_SECS} and {MAX_FILE_TTL_SECS}"
            )));
        }
        let ttl_path = paths.session_dir.join(TTL_FILE);
        if ttl_secs.is_some() || tokio::fs::metadata(&ttl_path).await.is_err() {
            tokio::fs::write(&ttl_path, ttl.to_string())
                .await
                .map_err(|err| AppError::internal(format!("failed to write file TTL: {err}")))?;
        }
        self.touch_marker(&paths.session_dir).await?;
        Ok(paths)
    }

    /// Initializes file retention for a newly executed sandbox session. A
    /// server-generated memory session gets its fixed 2-hour TTL; a caller-
    /// supplied session gets the normal 72-hour default. Existing session file
    /// metadata is preserved across sandbox recreation.
    pub async fn prepare_for_execution(
        &self,
        key: &SandboxKey,
        memory_session: bool,
    ) -> Result<SessionPaths> {
        let paths = self.ensure_dirs(key).await?;
        let ttl_path = paths.session_dir.join(TTL_FILE);
        if tokio::fs::metadata(&ttl_path).await.is_err() {
            let has_memory_marker =
                tokio::fs::metadata(paths.session_dir.join(MEMORY_SESSION_FILE))
                    .await
                    .is_ok();
            let is_memory_session = memory_session || has_memory_marker;
            let ttl = if is_memory_session {
                MEMORY_SESSION_FILE_TTL_SECS
            } else {
                DEFAULT_FILE_TTL_SECS
            };
            if is_memory_session {
                tokio::fs::write(paths.session_dir.join(MEMORY_SESSION_FILE), b"memory")
                    .await
                    .map_err(|err| {
                        AppError::internal(format!("failed to mark memory session: {err}"))
                    })?;
            }
            tokio::fs::write(&ttl_path, ttl.to_string())
                .await
                .map_err(|err| AppError::internal(format!("failed to write file TTL: {err}")))?;
        }
        self.touch_marker(&paths.session_dir).await?;
        Ok(paths)
    }

    /// Returns whether this session's lease was initialized as a memory
    /// session. The marker survives sandbox recreation and keeps repeated calls
    /// using the returned id on the same fixed two-hour policy.
    pub async fn is_memory_session(&self, key: &SandboxKey) -> bool {
        tokio::fs::metadata(self.session_dir(key).join(MEMORY_SESSION_FILE))
            .await
            .is_ok()
    }

    async fn ensure_dirs(&self, key: &SandboxKey) -> Result<SessionPaths> {
        let paths = self.paths(key);
        for dir in [&paths.session_dir, &paths.uploads_dir, &paths.outputs_dir] {
            create_world_writable_dir(dir).await?;
        }
        Ok(paths)
    }

    pub fn paths(&self, key: &SandboxKey) -> SessionPaths {
        let session_dir = self.session_dir(key);
        SessionPaths {
            uploads_dir: session_dir.join(UPLOADS_DIR),
            outputs_dir: session_dir.join(OUTPUTS_DIR),
            session_dir,
        }
    }

    /// Refreshes the `.active` marker's mtime without rewriting the TTL file.
    pub async fn touch(&self, key: &SandboxKey) {
        if let Err(err) = self.touch_checked(key).await {
            tracing::warn!(error = %err, "failed to refresh session file activity");
        }
    }

    /// Refreshes the file activity marker and returns filesystem errors to
    /// callers that must guarantee a sliding lease was actually renewed.
    pub async fn touch_checked(&self, key: &SandboxKey) -> Result<()> {
        let session_dir = self.session_dir(key);
        self.touch_marker(&session_dir).await
    }

    /// Refreshes an existing session directory without creating one for a
    /// listing request that has never uploaded or generated files.
    pub async fn touch_if_exists(&self, key: &SandboxKey) -> Result<bool> {
        let session_dir = self.session_dir(key);
        match tokio::fs::metadata(&session_dir).await {
            Ok(_) => {
                self.touch_marker(&session_dir).await?;
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(AppError::internal(format!(
                "failed to inspect session directory: {err}"
            ))),
        }
    }

    async fn touch_marker(&self, session_dir: &Path) -> Result<()> {
        let marker = session_dir.join(ACTIVE_FILE);
        let now = std::time::SystemTime::now();
        let times = tokio::fs::FileTimes::new().set_modified(now);
        match tokio::fs::metadata(&marker).await {
            Ok(_) => {
                tokio::fs::File::open(&marker)
                    .await
                    .map_err(|err| {
                        AppError::internal(format!("failed to open activity marker: {err}"))
                    })?
                    .set_times(times)
                    .await
                    .map_err(|err| {
                        AppError::internal(format!("failed to touch activity marker: {err}"))
                    })?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let file = tokio::fs::File::create(&marker).await.map_err(|err| {
                    AppError::internal(format!("failed to create activity marker: {err}"))
                })?;
                file.set_times(times).await.map_err(|err| {
                    AppError::internal(format!("failed to touch activity marker: {err}"))
                })?;
            }
            Err(err) => {
                return Err(AppError::internal(format!(
                    "failed to inspect activity marker: {err}"
                )));
            }
        }
        Ok(())
    }

    fn expiry(session_dir: &Path) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let ttl: u64 = std::fs::read_to_string(session_dir.join(TTL_FILE))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let active = std::fs::symlink_metadata(session_dir.join(ACTIVE_FILE)).ok()?;
        let last_active: DateTime<Utc> = active.modified().ok()?.into();
        Some((
            last_active,
            last_active + chrono::Duration::seconds(ttl as i64),
        ))
    }

    /// Stores one uploaded file atomically under `uploads/<name>`.
    pub async fn write_upload(
        &self,
        key: &SandboxKey,
        name: &str,
        bytes: &[u8],
        ttl_secs: Option<u64>,
    ) -> Result<SandboxFileInfo> {
        let _write_guard = self.write_lock(&key.skill_space_id).lock_owned().await;
        validate_filename(name)?;
        if bytes.len() > MAX_SANDBOX_FILE_BYTES {
            return Err(AppError::BadRequest(format!(
                "file exceeds the {MAX_SANDBOX_FILE_BYTES} byte limit"
            )));
        }
        let paths = self.prepare(key, ttl_secs).await?;
        let existing = self.list(key).await?;
        let replaces_existing = existing
            .iter()
            .any(|file| file.path == format!("{UPLOADS_DIR}/{name}"));
        if !replaces_existing && existing.len() >= MAX_SANDBOX_FILE_COUNT {
            return Err(AppError::BadRequest(format!(
                "session file count limit ({MAX_SANDBOX_FILE_COUNT}) reached"
            )));
        }
        let replaced_bytes = existing
            .iter()
            .find(|file| file.path == format!("{UPLOADS_DIR}/{name}"))
            .map_or(0, |file| file.size as usize);
        let principal_bytes = self
            .principal_bytes(&paths.uploads_dir)
            .await
            .saturating_sub(replaced_bytes)
            .saturating_add(bytes.len());
        let space_bytes = self
            .space_bytes(&paths.uploads_dir)
            .await
            .saturating_sub(replaced_bytes)
            .saturating_add(bytes.len());
        if principal_bytes > self.max_bytes_per_principal || space_bytes > self.max_bytes_per_space
        {
            return Err(AppError::BadRequest(
                "session file storage limit reached".into(),
            ));
        }
        let target = paths.uploads_dir.join(name);
        let temp = paths
            .uploads_dir
            .join(format!(".upload-{}.tmp", uuid::Uuid::now_v7()));
        tokio::fs::write(&temp, bytes)
            .await
            .map_err(|err| AppError::internal(format!("failed to stage upload: {err}")))?;
        if let Err(err) = tokio::fs::rename(&temp, &target).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(AppError::internal(format!(
                "failed to commit upload: {err}"
            )));
        }
        let (_, expires_at) = Self::expiry(&paths.session_dir).unzip();
        Ok(SandboxFileInfo {
            path: format!("{UPLOADS_DIR}/{name}"),
            name: name.to_string(),
            size: bytes.len() as u64,
            mime: mime_for(name),
            modified_at: tokio::fs::symlink_metadata(&target)
                .await
                .ok()
                .and_then(|meta| meta.modified().ok())
                .map(Into::into)
                .unwrap_or_else(Utc::now),
            expires_at,
        })
    }

    /// Lists `uploads/` and `outputs/` without exposing marker files.
    pub async fn list(&self, key: &SandboxKey) -> Result<Vec<SandboxFileInfo>> {
        let paths = self.paths(key);
        let expires_at = Self::expiry(&paths.session_dir).map(|(_, expires)| expires);
        let mut out = Vec::new();
        for (prefix, dir) in [
            (UPLOADS_DIR, &paths.uploads_dir),
            (OUTPUTS_DIR, &paths.outputs_dir),
        ] {
            let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                let Ok(meta) = entry.metadata().await else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || validate_filename(&name).is_err() {
                    continue;
                }
                out.push(SandboxFileInfo {
                    path: format!("{prefix}/{name}"),
                    name,
                    size: meta.len(),
                    mime: mime_for(&entry.file_name().to_string_lossy()),
                    modified_at: meta
                        .modified()
                        .ok()
                        .map(Into::into)
                        .unwrap_or_else(Utc::now),
                    expires_at,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Reads one file from `uploads/` or `outputs/`. Other paths are rejected.
    pub async fn read(&self, key: &SandboxKey, path: &str) -> Result<Option<(Vec<u8>, String)>> {
        let Some((prefix, name)) = path.split_once('/') else {
            return Err(AppError::BadRequest(
                "path must be under uploads/ or outputs/".into(),
            ));
        };
        if prefix != UPLOADS_DIR && prefix != OUTPUTS_DIR {
            return Err(AppError::BadRequest(
                "path must be under uploads/ or outputs/".into(),
            ));
        }
        validate_filename(name)?;
        let target = self.paths(key).session_dir.join(prefix).join(name);
        let _meta = match tokio::fs::symlink_metadata(&target).await {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => return Err(AppError::BadRequest("not a regular file".into())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(AppError::internal(format!("failed to inspect file: {err}")));
            }
        };
        let bytes = tokio::fs::read(&target)
            .await
            .map_err(|err| AppError::internal(format!("failed to read file: {err}")))?;
        Ok(Some((bytes, mime_for(name))))
    }

    /// Expiry of the session's files, if the directory exists.
    pub fn expiry_for(&self, key: &SandboxKey) -> Option<DateTime<Utc>> {
        Self::expiry(&self.session_dir(key)).map(|(_, expires)| expires)
    }

    /// Deletes one session's file directory (used by space/key cleanup).
    pub async fn cleanup(&self, key: &SandboxKey) -> Result<()> {
        remove_dir_if_exists(&self.session_dir(key)).await
    }

    /// Reclaims expired session-file directories and enforces per-principal
    /// and per-space byte caps. Returns the number of removed session dirs.
    pub async fn reap(&self) -> Result<usize> {
        let now = Utc::now();
        let mut removed = 0;
        for space in read_dirs(&self.root).await {
            for principal in read_dirs(&space).await {
                for session in read_dirs(&principal).await {
                    match Self::expiry(&session) {
                        Some((_, expires_at)) if now >= expires_at => {
                            remove_dir_if_exists(&session).await?;
                            removed += 1;
                        }
                        None => {
                            // Missing/invalid markers: treat as abandoned.
                            remove_dir_if_exists(&session).await?;
                            removed += 1;
                        }
                        _ => {}
                    }
                }
                prune_if_empty(Some(principal)).await;
            }
            prune_if_empty(Some(space)).await;
        }
        // Byte caps: drop least-recently-active session dirs until within limits.
        removed += self.enforce_byte_caps().await?;
        Ok(removed)
    }

    async fn enforce_byte_caps(&self) -> Result<usize> {
        let mut groups = PrincipalSessionGroups::new();
        for space in read_dirs(&self.root).await {
            for principal in read_dirs(&space).await {
                for session in read_dirs(&principal).await {
                    let Some((last_active, _)) = Self::expiry(&session) else {
                        continue;
                    };
                    let bytes = dir_bytes(&session).await;
                    groups
                        .entry((space.clone(), principal.clone()))
                        .or_default()
                        .push((session, bytes, last_active));
                }
            }
        }
        let mut victims = std::collections::BTreeSet::new();
        for items in groups.values() {
            collect_over_cap(items, self.max_bytes_per_principal, &mut victims);
        }
        let mut by_space = SpaceSessionGroups::new();
        for items in groups.into_values() {
            for item in items {
                let space = item
                    .0
                    .parent()
                    .and_then(Path::parent)
                    .expect("session dir has a space grandparent")
                    .to_path_buf();
                by_space.entry(space).or_default().push(item);
            }
        }
        for items in by_space.values() {
            collect_over_cap(items, self.max_bytes_per_space, &mut victims);
        }
        let mut removed = 0;
        for dir in victims {
            remove_dir_if_exists(&dir).await?;
            removed += 1;
            prune_if_empty(dir.parent().and_then(Path::parent).map(Path::to_path_buf)).await;
        }
        Ok(removed)
    }

    async fn principal_bytes(&self, uploads_dir: &Path) -> usize {
        let dir = uploads_dir
            .parent()
            .and_then(Path::parent)
            .expect("uploads dir has a principal grandparent");
        let mut total = 0usize;
        for session in read_dirs(dir).await {
            total = total.saturating_add(dir_bytes(&session).await);
        }
        total
    }

    async fn space_bytes(&self, uploads_dir: &Path) -> usize {
        let dir = uploads_dir
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .expect("uploads dir has a space great-grandparent");
        let mut total = 0usize;
        for principal in read_dirs(dir).await {
            for session in read_dirs(&principal).await {
                total = total.saturating_add(dir_bytes(&session).await);
            }
        }
        total
    }
}

async fn read_dirs(dir: &Path) -> Vec<PathBuf> {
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

fn collect_over_cap(
    items: &[(PathBuf, usize, DateTime<Utc>)],
    cap: usize,
    victims: &mut std::collections::BTreeSet<PathBuf>,
) {
    let total: usize = items.iter().map(|(_, bytes, _)| *bytes).sum();
    if total <= cap {
        return;
    }
    let mut sorted = items.to_vec();
    sorted.sort_by_key(|(dir, _, last_active)| (*last_active, dir.clone()));
    let mut excess = total - cap;
    for (dir, bytes, _) in sorted {
        if excess == 0 {
            break;
        }
        victims.insert(dir);
        excess = excess.saturating_sub(bytes);
    }
}

async fn dir_bytes(dir: &Path) -> usize {
    let mut total = 0usize;
    for sub in [UPLOADS_DIR, OUTPUTS_DIR] {
        total = total.saturating_add(tree_bytes(&dir.join(sub)).await);
    }
    total
}

/// Counts files recursively while refusing to follow symlinks out of a
/// session's uploads/outputs tree.
async fn tree_bytes(dir: &Path) -> usize {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return 0;
    };
    let mut total = 0usize;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
            continue;
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len() as usize);
        } else if meta.is_dir() {
            total = total.saturating_add(Box::pin(tree_bytes(&path)).await);
        }
    }
    total
}

async fn create_world_writable_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::create_dir_all(path)
            .await
            .map_err(|err| AppError::internal(format!("failed to create session dir: {err}")))?;
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o777))
            .await
            .map_err(|err| AppError::internal(format!("failed to set session dir mode: {err}")))?;
    }
    #[cfg(not(unix))]
    {
        tokio::fs::create_dir_all(path)
            .await
            .map_err(|err| AppError::internal(format!("failed to create session dir: {err}")))?;
    }
    Ok(())
}

async fn remove_dir_if_exists(path: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::internal(format!(
            "failed to remove session files: {err}"
        ))),
    }
}

async fn prune_if_empty(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _ = tokio::fs::remove_dir(path).await;
    }
}

fn mime_for(name: &str) -> String {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("doc") => "application/msword",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("xls") => "application/vnd.ms-excel",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt") | Some("md") | Some("csv") => "text/plain; charset=utf-8",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SandboxKey {
        SandboxKey {
            skill_space_id: "space-1".into(),
            client_key_id: "principal-1".into(),
            sandbox_id: "session-1".into(),
        }
    }

    fn store(root: &Path) -> SandboxFiles {
        SandboxFiles::new(root.to_path_buf(), 1024 * 1024, 10 * 1024 * 1024)
    }

    #[tokio::test]
    async fn upload_list_read_and_renew() {
        let dir = tempfile::tempdir().unwrap();
        let files = store(dir.path());
        let key = key();
        let info = files
            .write_upload(&key, "演示文稿.pptx", b"ppt-bytes", Some(3600))
            .await
            .unwrap();
        assert_eq!(info.path, "uploads/演示文稿.pptx");
        assert_eq!(
            info.mime,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        );
        let listed = files.list(&key).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "演示文稿.pptx");
        let (bytes, mime) = files.read(&key, &info.path).await.unwrap().unwrap();
        assert_eq!(bytes, b"ppt-bytes");
        assert!(mime.starts_with("application/vnd.openxmlformats"));
        assert!(files.expiry_for(&key).is_some());

        // Re-preparing on sandbox recreation keeps the explicit TTL and files.
        files.prepare(&key, None).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(files.session_dir(&key).join(TTL_FILE))
                .unwrap()
                .trim(),
            "3600"
        );
        assert_eq!(files.list(&key).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn memory_session_file_ttl_is_fixed_at_two_hours() {
        let dir = tempfile::tempdir().unwrap();
        let files = store(dir.path());
        let key = key();
        files.prepare_for_execution(&key, true).await.unwrap();

        assert_eq!(
            std::fs::read_to_string(files.session_dir(&key).join(TTL_FILE))
                .unwrap()
                .trim(),
            MEMORY_SESSION_FILE_TTL_SECS.to_string()
        );
        assert!(
            files
                .write_upload(&key, "fixed.bin", b"data", Some(MIN_FILE_TTL_SECS))
                .await
                .is_err()
        );
        files
            .write_upload(&key, "fixed.bin", b"data", None)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(files.session_dir(&key).join(TTL_FILE))
                .unwrap()
                .trim(),
            MEMORY_SESSION_FILE_TTL_SECS.to_string()
        );
    }

    #[tokio::test]
    async fn persistent_upload_ttl_minimum_is_one_hour() {
        let dir = tempfile::tempdir().unwrap();
        let files = store(dir.path());
        let key = key();
        assert!(
            files
                .write_upload(&key, "too-short.bin", b"data", Some(MIN_FILE_TTL_SECS - 1))
                .await
                .is_err()
        );
        files
            .write_upload(&key, "minimum.bin", b"data", Some(MIN_FILE_TTL_SECS))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn read_rejects_paths_outside_uploads_and_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let files = store(dir.path());
        let key = key();
        for path in [
            "../.ttl",
            "resources/x.txt",
            "uploads/../.ttl",
            "uploads/a/b",
        ] {
            assert!(files.read(&key, path).await.is_err(), "path={path}");
        }
    }

    #[tokio::test]
    async fn inactive_session_files_are_reaped() {
        let dir = tempfile::tempdir().unwrap();
        let files = store(dir.path());
        let key = key();
        files
            .write_upload(&key, "deck.pptx", b"bytes", Some(3600))
            .await
            .unwrap();
        assert_eq!(files.reap().await.unwrap(), 0);

        let marker = files.session_dir(&key).join(ACTIVE_FILE);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(6000);
        tokio::fs::File::open(&marker)
            .await
            .unwrap()
            .set_times(tokio::fs::FileTimes::new().set_modified(old))
            .await
            .unwrap();
        assert_eq!(files.reap().await.unwrap(), 1);
        assert!(files.list(&key).await.unwrap().is_empty());
        assert!(!files.session_dir(&key).exists());
    }

    #[tokio::test]
    async fn byte_cap_evicts_oldest_session_dir() {
        let dir = tempfile::tempdir().unwrap();
        let files = SandboxFiles::new(dir.path().to_path_buf(), 12, 100);
        let mut old = key();
        old.sandbox_id = "old".into();
        let mut recent = key();
        recent.sandbox_id = "recent".into();
        let old_paths = files.prepare(&old, None).await.unwrap();
        tokio::fs::write(old_paths.outputs_dir.join("a.bin"), b"12345678")
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let recent_paths = files.prepare(&recent, None).await.unwrap();
        tokio::fs::write(recent_paths.outputs_dir.join("b.bin"), b"12345678")
            .await
            .unwrap();
        assert_eq!(files.reap().await.unwrap(), 1);
        assert!(files.list(&old).await.unwrap().is_empty());
        assert_eq!(files.list(&recent).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn upload_caps_count_bytes_across_sessions_and_space() {
        let dir = tempfile::tempdir().unwrap();
        let files = SandboxFiles::new(dir.path().to_path_buf(), 10, 10);
        let mut first = key();
        first.sandbox_id = "first".into();
        files
            .write_upload(&first, "first.bin", b"12345678", None)
            .await
            .unwrap();

        let mut same_principal = first.clone();
        same_principal.sandbox_id = "second".into();
        assert!(
            files
                .write_upload(&same_principal, "second.bin", b"123", None)
                .await
                .is_err()
        );

        let mut other_principal = same_principal;
        other_principal.client_key_id = "principal-2".into();
        assert!(
            files
                .write_upload(&other_principal, "second.bin", b"123", None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn replacing_upload_uses_net_size_for_quota() {
        let dir = tempfile::tempdir().unwrap();
        let files = SandboxFiles::new(dir.path().to_path_buf(), 10, 10);
        let key = key();
        files
            .write_upload(&key, "data.bin", b"12345678", None)
            .await
            .unwrap();

        let replacement = files
            .write_upload(&key, "data.bin", b"1234567890", None)
            .await
            .unwrap();
        assert_eq!(replacement.size, 10);
        assert_eq!(files.list(&key).await.unwrap()[0].size, 10);
    }

    #[tokio::test]
    async fn concurrent_uploads_cannot_race_past_space_cap() {
        let dir = tempfile::tempdir().unwrap();
        let files = SandboxFiles::new(dir.path().to_path_buf(), 1024, 10);
        let mut first = key();
        first.sandbox_id = "parallel-1".into();
        let mut second = key();
        second.sandbox_id = "parallel-2".into();

        let (a, b) = tokio::join!(
            files.write_upload(&first, "a.bin", b"12345678", None),
            files.write_upload(&second, "b.bin", b"12345678", None),
        );
        assert_ne!(a.is_ok(), b.is_ok());
    }

    #[tokio::test]
    async fn upload_caps_include_nested_generated_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let files = SandboxFiles::new(dir.path().to_path_buf(), 10, 10);
        let key = key();
        let paths = files.prepare(&key, None).await.unwrap();
        let nested = paths.outputs_dir.join("reports/nested");
        tokio::fs::create_dir_all(&nested).await.unwrap();
        tokio::fs::write(nested.join("report.bin"), b"12345678")
            .await
            .unwrap();

        assert!(
            files
                .write_upload(&key, "input.bin", b"123", None)
                .await
                .is_err()
        );
    }
}
