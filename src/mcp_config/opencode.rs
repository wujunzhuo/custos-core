use serde_json::json;

use super::{McpConfig, json_text, key_notice};
use crate::bundle::BundleIdentity;
use crate::error::Result;

pub(super) fn build(url: &str, identity: &BundleIdentity, timeout_ms: u64) -> Result<McpConfig> {
    let config = json!({
        "mcp": {
            "servers": {
                (identity.server_name.clone()): {
                    "type": "remote",
                    "url": url,
                    "oauth": false,
                    "timeout": {"execution": timeout_ms},
                    "headers": {
                        "Authorization": format!("Bearer {{env:{}}}", identity.key_env)
                    }
                }
            }
        }
    });
    let text = json_text(&config)?;
    Ok(McpConfig {
        agent: "opencode",
        format: "json",
        config_path: Some("opencode.jsonc".into()),
        merge_key: format!("mcp.servers.{}", identity.server_name),
        server_name: identity.server_name.clone(),
        key_source: "env",
        key_env: Some(identity.key_env.clone()),
        config,
        config_text: text,
        apply_command: None,
        notes: vec![
            "Merge the mcp.servers entry into the existing opencode.jsonc; keep other servers."
                .into(),
            key_notice(identity),
        ],
    })
}
