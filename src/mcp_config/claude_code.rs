use serde_json::json;

use super::{McpConfig, json_text, key_notice};
use crate::bundle::BundleIdentity;
use crate::error::Result;

pub(super) fn build(url: &str, identity: &BundleIdentity) -> Result<McpConfig> {
    let config = json!({
        "mcpServers": {
            (identity.server_name.clone()): {
                "type": "http",
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer ${{{}}}", identity.key_env)
                }
            }
        }
    });
    let text = json_text(&config)?;
    Ok(McpConfig {
        agent: "claude-code",
        format: "json",
        config_path: Some(".mcp.json".into()),
        merge_key: format!("mcpServers.{}", identity.server_name),
        server_name: identity.server_name.clone(),
        key_source: "env",
        key_env: Some(identity.key_env.clone()),
        config,
        config_text: text,
        apply_command: None,
        notes: vec![
            "Merge the mcpServers entry into the project .mcp.json; keep other servers. Remote entries need \"type\": \"http\".".into(),
            key_notice(identity),
            "A GUI-launched Claude Code may not inherit variables from your shell rc; set the variable where the app can see it.".into(),
        ],
    })
}
