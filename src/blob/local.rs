use std::path::PathBuf;

use async_trait::async_trait;

use crate::error::{AppError, Result};

use super::interface::BlobStore;

/// Host-directory implementation. Suitable for single-node deployments.
pub struct LocalBlobStore {
    root: PathBuf,
}

impl LocalBlobStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn path_for(&self, key: &str) -> Result<PathBuf> {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AppError::BadRequest(
                "blob key must be a 64-character sha256 hex string".into(),
            ));
        }
        let key = key.to_ascii_lowercase();
        Ok(self.root.join(&key[..2]).join(&key[2..4]).join(&key))
    }
}

#[async_trait]
impl BlobStore for LocalBlobStore {
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        let path = self.path_for(key)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|err| {
                AppError::internal(format!("failed to create blob directory: {err}"))
            })?;
        }
        if tokio::fs::metadata(&path).await.is_ok() {
            return Ok(());
        }
        let temp = path.with_extension("tmp");
        tokio::fs::write(&temp, bytes)
            .await
            .map_err(|err| AppError::internal(format!("failed to write blob: {err}")))?;
        tokio::fs::rename(&temp, &path)
            .await
            .map_err(|err| AppError::internal(format!("failed to commit blob: {err}")))?;
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let path = self.path_for(key)?;
        match tokio::fs::read(&path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(AppError::internal(format!("failed to read blob: {err}"))),
        }
    }

    async fn get_limited(&self, key: &str, max_bytes: usize) -> Result<Option<Vec<u8>>> {
        let path = self.path_for(key)?;
        let metadata = match tokio::fs::metadata(&path).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(AppError::internal(format!("failed to inspect blob: {err}")));
            }
        };
        if metadata.len() > max_bytes as u64 {
            return Err(AppError::BadRequest(format!(
                "resource exceeds the {max_bytes} byte limit"
            )));
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|err| AppError::internal(format!("failed to read blob: {err}")))?;
        if bytes.len() > max_bytes {
            return Err(AppError::BadRequest(format!(
                "resource exceeds the {max_bytes} byte limit"
            )));
        }
        Ok(Some(bytes))
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let path = self.path_for(key)?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(AppError::internal(format!("failed to delete blob: {err}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LocalBlobStore;
    use crate::blob::BlobStore;

    #[tokio::test]
    async fn local_blob_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::new(dir.path().to_path_buf());
        let key = "ab".repeat(32);
        assert!(store.get(&key).await.unwrap().is_none());
        store.put(&key, b"hello").await.unwrap();
        assert_eq!(store.get(&key).await.unwrap().unwrap(), b"hello");
        assert!(store.get_limited(&key, 4).await.is_err());
        assert_eq!(store.get_limited(&key, 5).await.unwrap().unwrap(), b"hello");
        store.delete(&key).await.unwrap();
        assert!(store.get(&key).await.unwrap().is_none());
    }
}
