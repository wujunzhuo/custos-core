//! # custos-core
//!
//! Open-source Custos core: MCP protocol and tool dispatch, microVM sandbox
//! lifecycle, session files and execution admission/redaction.
//!
//! It has no database, account system or key management: hosts implement
//! [`ports::SkillCatalog`], [`ports::EnvProvider`] and [`ports::AuditSink`],
//! authenticate callers, and mount [`router::router`].

pub mod blob;
pub mod bundle;
pub mod config;
pub mod context;
pub mod crypto;
pub mod docs;
pub mod error;
pub mod execution;
pub mod mcp;
pub mod mcp_config;
pub mod model;
pub mod ports;
pub mod resource_util;
pub mod router;
pub mod sandbox;
pub mod sandbox_files;
pub mod service;
pub mod standalone;
pub mod state;

pub use router::router;
pub use state::CoreState;
