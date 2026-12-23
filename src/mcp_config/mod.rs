//! Per-agent MCP client configuration. Skills are portable; only the client
//! configuration is agent-specific, so it is generated on demand instead of
//! being baked into the downloaded bootstrap bundle.

use serde::Serialize;
use serde_json::Value;

use crate::bundle::BundleIdentity;
use crate::error::{AppError, Result};

mod claude_code;
mod codex;
mod cursor;
mod dsh;
mod opencode;
mod vscode;
mod workbuddy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    OpenCode,
    WorkBuddy,
    Dsh,
    ClaudeCode,
    Cursor,
    VsCode,
    Codex,
}

impl Agent {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "opencode" => Ok(Self::OpenCode),
            "workbuddy" => Ok(Self::WorkBuddy),
            "dsh" => Ok(Self::Dsh),
            "claude-code" => Ok(Self::ClaudeCode),
            "cursor" => Ok(Self::Cursor),
            "vscode" => Ok(Self::VsCode),
            "codex" => Ok(Self::Codex),
            _ => Err(AppError::BadRequest(
                "unsupported agent; choose opencode, workbuddy, dsh, claude-code, cursor, vscode, or codex"
                    .into(),
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::WorkBuddy => "workbuddy",
            Self::Dsh => "dsh",
            Self::ClaudeCode => "claude-code",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::Codex => "codex",
        }
    }
}

/// A ready-to-merge client configuration fragment. `config` is an object for
/// `format = "json"` and a string for `format = "yaml" | "toml"`; `config_text`
/// is always the native-format text so an agent can write it directly.
#[derive(Clone, Debug, Serialize)]
pub struct McpConfig {
    pub agent: &'static str,
    pub format: &'static str,
    pub config_path: Option<String>,
    pub merge_key: String,
    pub server_name: String,
    pub key_source: &'static str,
    pub key_env: Option<String>,
    pub config: Value,
    pub config_text: String,
    pub apply_command: Option<String>,
    pub notes: Vec<String>,
}

pub fn build(
    agent: Agent,
    service_url: &str,
    space_id: &str,
    identity: &BundleIdentity,
    mcp_timeout_ms: u64,
) -> Result<McpConfig> {
    let url = crate::bundle::mcp_url(service_url, space_id);
    match agent {
        Agent::OpenCode => opencode::build(&url, identity, mcp_timeout_ms),
        Agent::WorkBuddy => workbuddy::build(&url, identity, mcp_timeout_ms),
        Agent::Dsh => dsh::build(&url, identity, mcp_timeout_ms),
        Agent::ClaudeCode => claude_code::build(&url, identity),
        Agent::Cursor => cursor::build(&url, identity),
        Agent::VsCode => vscode::build(&url, identity),
        Agent::Codex => codex::build(&url, identity, mcp_timeout_ms),
    }
}

pub(super) fn key_notice(identity: &BundleIdentity) -> String {
    format!(
        "Set {} to the consumer key before starting the agent. You may ask the user whether to add it to ~/.zshrc or ~/.bashrc; only do so with explicit permission, never print the value, and protect the file.",
        identity.key_env
    )
}

pub(super) fn json_text(value: &Value) -> Result<String> {
    serde_json::to_string_pretty(value).map_err(AppError::internal)
}

#[cfg(test)]
mod tests {
    use super::{Agent, build};
    use crate::bundle::BundleIdentity;

    fn identity() -> BundleIdentity {
        BundleIdentity::new("ops", "abcdef0123456789", false, "custos")
    }

    #[test]
    fn every_agent_config_is_scoped_and_never_contains_a_key() {
        for name in [
            "opencode",
            "workbuddy",
            "dsh",
            "claude-code",
            "cursor",
            "vscode",
            "codex",
        ] {
            let agent = Agent::parse(name).unwrap();
            let config = build(
                agent,
                "https://custos.example",
                "space-1",
                &identity(),
                300_000,
            )
            .unwrap();
            assert_eq!(config.agent, name);
            assert_eq!(config.server_name, "custos-ops");
            assert!(config.config_text.contains("custos-ops"));
            if config.format != "yaml" {
                assert!(config.merge_key.contains("custos-ops"));
            }
            let rendered = serde_json::to_string(&config).unwrap();
            assert!(!rendered.contains("csk_"));
            assert!(!rendered.contains("REPLACE_WITH_YOUR_CLIENT_KEY") || name == "workbuddy");
        }
    }

    #[test]
    fn unknown_agent_is_rejected() {
        assert!(Agent::parse("").is_err());
        assert!(Agent::parse("cursor-agent").is_err());
    }
}
