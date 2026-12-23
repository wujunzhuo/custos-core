//! Single-space, database-free host for the core library.
//!
//! Everything comes from one YAML config file and the `skills/` directory.

pub mod audit;
pub mod auth;
pub mod catalog;
pub mod config;
pub mod env;

pub use config::StandaloneConfig;
