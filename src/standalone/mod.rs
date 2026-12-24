//! Single-space, database-free host for the core library.
//!
//! Everything comes from one YAML config file and the `skills/` directory.

use async_trait::async_trait;

use crate::error::Result;
use crate::ports::{AuditSink, NewSandboxLog};

pub mod auth;
pub mod catalog;
pub mod config;
pub mod env;

pub use config::StandaloneConfig;

/// Standalone mode does not persist execution audits. Hosts that need audit
/// records can provide their own [`AuditSink`] implementation.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopAudit;

#[async_trait]
impl AuditSink for NoopAudit {
    async fn record(&self, _entry: NewSandboxLog) -> Result<()> {
        Ok(())
    }
}
