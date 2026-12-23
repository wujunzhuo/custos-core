//! Optional single-token authentication and fixed single-space principal
//! injection for the standalone service. `/docs` stays public.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use subtle::ConstantTimeEq;

use crate::model::ClientType;
use crate::ports::ConsumerPrincipal;

use super::config::StandaloneConfig;

pub async fn inject_local_principal(
    State(config): State<Arc<StandaloneConfig>>,
    mut request: axum::http::Request<axum::body::Body>,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    if path.starts_with("/docs") {
        return next.run(request).await;
    }
    if let Some(expected) = &config.auth_token {
        let provided = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or("");
        let ok: bool = expected.as_bytes().ct_eq(provided.as_bytes()).into();
        if !ok {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "ok": false, "msg": "permission denied" })),
            )
                .into_response();
        }
    }
    let (mut parts, body) = request.into_parts();
    parts.extensions.insert(ConsumerPrincipal {
        id: "local".into(),
        skill_space_id: config.skill_space_id.clone(),
        subject: "local".into(),
        client_type: ClientType::ConsumerKey,
    });
    request = axum::http::Request::from_parts(parts, body);
    next.run(request).await
}
