use serde_json::json;

use super::{McpConfig, json_text, key_notice};
use crate::bundle::BundleIdentity;
use crate::error::Result;

pub(super) fn build(url: &str, identity: &BundleIdentity) -> Result<McpConfig> {
    let config = json!({
        "servers": {
            (identity.server_name.clone()): {
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer ${{env:{}}}", identity.key_env)
                }
            }
        }
    });
    let text = json_text(&config)?;
    Ok(McpConfig {
        agent: "vscode",
        format: "json",
        config_path: Some(".vscode/mcp.json".into()),
        merge_key: format!("servers.{}", identity.server_name),
        server_name: identity.server_name.clone(),
        key_source: "env",
        key_env: Some(identity.key_env.clone()),
        config,
        config_text: text,
        apply_command: None,
        notes: vec![
            "The native VS Code format uses a top-level \"servers\" object, not \"mcpServers\". Merge this entry and keep other servers.".into(),
            key_notice(identity),
        ],
    })
}
