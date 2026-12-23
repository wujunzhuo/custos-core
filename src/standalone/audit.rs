//! JSONL audit sink: one redacted line per execution, no database.

use std::path::PathBuf;

use async_trait::async_trait;
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, Result};
use crate::ports::{AuditSink, NewSandboxLog};

#[derive(Clone)]
pub struct JsonlAudit {
    pub path: PathBuf,
}

#[async_trait]
impl AuditSink for JsonlAudit {
    async fn record(&self, entry: NewSandboxLog) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|err| AppError::internal(format!("failed to create audit dir: {err}")))?;
        }
        let mut line = serde_json::to_vec(&entry).map_err(AppError::internal)?;
        line.push(b'\n');
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .map_err(|err| AppError::internal(format!("failed to open audit log: {err}")))?;
        file.write_all(&line)
            .await
            .map_err(|err| AppError::internal(format!("failed to write audit log: {err}")))
    }
}
