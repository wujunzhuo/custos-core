use serde_json::Value;

use super::{McpConfig, key_notice};
use crate::bundle::BundleIdentity;
use crate::error::{AppError, Result};

pub(super) fn build(url: &str, identity: &BundleIdentity, timeout_ms: u64) -> Result<McpConfig> {
    let url = serde_json::to_string(url).map_err(AppError::internal)?;
    let timeout_secs = timeout_ms as f64 / 1000.0;
    let table = format!(
        "[mcp_servers.\"{server}\"]\nurl = {url}\nbearer_token_env_var = \"{key_env}\"\ntool_timeout_sec = {timeout}\n",
        server = identity.server_name,
        key_env = identity.key_env,
        timeout = timeout_secs,
    );
    Ok(McpConfig {
        agent: "codex",
        format: "toml",
        config_path: Some("~/.codex/config.toml".into()),
        merge_key: format!("mcp_servers.{}", identity.server_name),
        server_name: identity.server_name.clone(),
        key_source: "env",
        key_env: Some(identity.key_env.clone()),
        config: Value::String(table.clone()),
        config_text: table,
        apply_command: None,
        notes: vec![
            "Merge this table into config.toml; keep other mcp_servers tables. Codex reads the bearer token from the named environment variable.".into(),
            key_notice(identity),
        ],
    })
}
