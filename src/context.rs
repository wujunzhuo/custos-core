use axum::http::HeaderMap;
use serde::Serialize;
use serde_json::Value;

/// Maximum size of a sandbox id coming from harness metadata or a tool argument.
/// The same bound is enforced by the execution service.
pub const MAX_SANDBOX_ID_BYTES: usize = 4096;

/// Maximum serialized size of the deployment-supplied per-user context.
/// Sized to cover a deployment's MCP `_meta.context` envelope (including
/// signed tokens and forwarded opaque credentials) while leaving room for
/// space env values under the execution service's total env budget.
pub const MAX_CONTEXT_BYTES: usize = 32 * 1024;

/// Request-scoped metadata attached to sandbox logs: sandbox ID plus harness
/// correlation fields from MCP metadata, client IP and User-Agent from the
/// HTTP request.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RequestContext {
    pub sandbox_id: Option<String>,
    /// Harness conversation identifier from MCP `_meta.session_id` (or
    /// `_meta.ai.opencode/sessionID`). Kept separate from `sandbox_id` so audit
    /// logs retain the calling session even when a tool argument selects a
    /// different cached sandbox.
    pub session_id: Option<String>,
    /// Harness turn identifier from MCP `_meta.turn_id`. `None` means the
    /// client did not supply one.
    pub turn_id: Option<u64>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    /// Optional deployment-supplied per-user data from MCP `_meta`. It becomes
    /// the `data` field of the always-injected `CUSTOS_CONTEXT` envelope. Never
    /// used to decide identity or access.
    pub context: Option<Value>,
}

impl RequestContext {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            client_ip: crate::service::client_ip(headers),
            user_agent: crate::service::user_agent(headers),
            ..Self::default()
        }
    }

    /// MCP boundary: translate the client's `session_id` into custos's
    /// internal `sandbox_id` and retain the harness session/turn correlation
    /// fields. OpenCode uses `ai.opencode/sessionID`; generic agents use
    /// `_meta.session_id` and `_meta.turn_id`.
    pub fn with_mcp_meta(&self, meta: Option<&Value>) -> Self {
        let mut context = self.clone();
        let Some(meta) = meta else {
            return context;
        };
        if context.session_id.is_none() {
            context.session_id = meta
                .get("ai.opencode/sessionID")
                .and_then(bounded_string)
                .or_else(|| meta.get("session_id").and_then(bounded_string));
        }
        if context.sandbox_id.is_none() {
            context.sandbox_id = context.session_id.clone();
        }
        if context.turn_id.is_none() {
            context.turn_id = meta.get("turn_id").and_then(turn_id_value);
        }
        if context.context.is_none() {
            context.context = meta
                .get("context")
                .filter(|value| !value.is_null())
                .cloned()
                .filter(|value| value.to_string().len() <= MAX_CONTEXT_BYTES);
        }
        context
    }
}

fn bounded_string(value: &Value) -> Option<String> {
    let value = value.as_str()?.trim();
    if value.is_empty() {
        return None;
    }
    let mut end = value.len().min(MAX_SANDBOX_ID_BYTES);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Some(value[..end].to_string())
}

fn turn_id_value(value: &Value) -> Option<u64> {
    let turn = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }?;
    (turn > 0).then_some(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_mcp_session_id_to_sandbox_id() {
        let context = RequestContext::default().with_mcp_meta(Some(&serde_json::json!({
            "com.custos/context": {"session_id": "ignored"},
            "session_id": "sandbox-1",
            "turn_id": 7
        })));
        assert_eq!(context.sandbox_id.as_deref(), Some("sandbox-1"));
        assert_eq!(context.session_id.as_deref(), Some("sandbox-1"));
        assert_eq!(context.turn_id, Some(7));
    }

    #[test]
    fn reads_opencode_session_id() {
        let context = RequestContext::default().with_mcp_meta(Some(
            &serde_json::json!({"ai.opencode/sessionID": "sandbox-2", "turn_id": "12"}),
        ));
        assert_eq!(context.sandbox_id.as_deref(), Some("sandbox-2"));
        assert_eq!(context.session_id.as_deref(), Some("sandbox-2"));
        assert_eq!(context.turn_id, Some(12));
    }

    #[test]
    fn ignores_unrelated_meta_and_invalid_turn_id() {
        let context = RequestContext::default()
            .with_mcp_meta(Some(&serde_json::json!({"other": "value", "turn_id": 0})));
        assert_eq!(context.sandbox_id, None);
        assert_eq!(context.session_id, None);
        assert_eq!(context.turn_id, None);
    }

    #[test]
    fn reads_user_context() {
        let context = RequestContext::default().with_mcp_meta(Some(&serde_json::json!({
            "context": {"user_id": "u-1"}
        })));
        assert_eq!(context.context, Some(serde_json::json!({"user_id": "u-1"})));

        let context =
            RequestContext::default().with_mcp_meta(Some(&serde_json::json!({"context": "raw"})));
        assert_eq!(context.context, Some(serde_json::json!("raw")));
    }

    #[test]
    fn oversized_context_is_ignored() {
        let oversized = "x".repeat(MAX_CONTEXT_BYTES + 1);
        let context = RequestContext::default()
            .with_mcp_meta(Some(&serde_json::json!({"context": oversized})));
        assert!(context.context.is_none());
    }
}
