use serde_json::Value;

use super::{McpConfig, key_notice};
use crate::bundle::BundleIdentity;
use crate::error::{AppError, Result};

pub(super) fn build(url: &str, identity: &BundleIdentity, timeout_ms: u64) -> Result<McpConfig> {
    let url = serde_json::to_string(url).map_err(AppError::internal)?;
    let file = format!("dsh-{}.patch.yml", identity.server_name);
    let patch = format!(
        "- insert:\n  - id: mcp-{server}\n    name: '@deepseek-ai/dsh-mcp-client'\n    config:\n      serverName: {server}\n      transport: streamable-http\n      url: {url}\n      headers:\n        Authorization: !!js '`Bearer ${{process.env.{key_env}}}`'\n      toolCallTimeoutMs: {timeout}\n",
        server = identity.server_name,
        key_env = identity.key_env,
        timeout = timeout_ms,
    );
    Ok(McpConfig {
        agent: "dsh",
        format: "yaml",
        config_path: Some(file.clone()),
        merge_key: String::new(),
        server_name: identity.server_name.clone(),
        key_source: "env",
        key_env: Some(identity.key_env.clone()),
        config: Value::String(patch.clone()),
        config_text: patch,
        apply_command: Some(format!("dsh web --patch ./{file}")),
        notes: vec![
            "Write this file into the DSH project root and run the apply command; keep other patches intact.".into(),
            key_notice(identity),
        ],
    })
}
