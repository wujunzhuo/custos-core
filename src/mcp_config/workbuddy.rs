use serde_json::json;

use super::{McpConfig, json_text};
use crate::bundle::BundleIdentity;
use crate::error::Result;

pub(super) fn build(url: &str, identity: &BundleIdentity, timeout_ms: u64) -> Result<McpConfig> {
    let config = json!({
        "mcpServers": {
            (identity.server_name.clone()): {
                "type": "streamableHttp",
                "url": url,
                "timeout": timeout_ms,
                "headers": {
                    "Authorization": "Bearer REPLACE_WITH_YOUR_CLIENT_KEY"
                }
            }
        }
    });
    let text = json_text(&config)?;
    Ok(McpConfig {
        agent: "workbuddy",
        format: "json",
        config_path: None,
        merge_key: format!("mcpServers.{}", identity.server_name),
        server_name: identity.server_name.clone(),
        key_source: "placeholder",
        key_env: None,
        config,
        config_text: text,
        apply_command: None,
        notes: vec![
            "Locate your WorkBuddy user-level MCP configuration yourself and merge only this mcpServers entry; keep other servers.".into(),
            "Replace REPLACE_WITH_YOUR_CLIENT_KEY with the consumer key. WorkBuddy stores it in the config file, so protect that file and never commit it.".into(),
            "Install the bootstrap Skill into WorkBuddy's own skills directory and verify it appears in the skill list; MCP configuration alone does not make the Skill auto-load.".into(),
        ],
    })
}
