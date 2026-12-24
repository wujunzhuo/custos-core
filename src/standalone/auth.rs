//! Static-token authentication and principal injection for the standalone service.
//!
//! Two modes: a single static token with a fixed local principal, or a static
//! service token plus the fixed `x-custos-on-behalf-of` header for per-subject
//! principals. `/docs` stays public.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use subtle::ConstantTimeEq;

use crate::model::ClientType;
use crate::ports::ConsumerPrincipal;

use super::config::StandaloneConfig;

/// Fixed trusted header naming the end user behind a service token.
pub const SERVICE_USER_HEADER: &str = "x-custos-on-behalf-of";

/// Maximum length of an accepted subject id.
pub const MAX_SUBJECT_CHARS: usize = 256;

pub async fn inject_local_principal(
    State(config): State<Arc<StandaloneConfig>>,
    mut request: axum::http::Request<axum::body::Body>,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    if path.starts_with("/docs") {
        return next.run(request).await;
    }
    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let principal = if let Some(service_token) = &config.service_token {
        let ok: bool = service_token
            .as_bytes()
            .ct_eq(bearer.unwrap_or("").as_bytes())
            .into();
        if !ok {
            return unauthorized();
        }
        let subject = request
            .headers()
            .get(SERVICE_USER_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .and_then(valid_subject);
        let Some(subject) = subject else {
            return unauthorized();
        };
        ConsumerPrincipal {
            id: principal_id(&config.skill_space_id, &config.service_key_id, subject),
            skill_space_id: config.skill_space_id.clone(),
            subject: subject.to_string(),
            client_type: ClientType::Service,
        }
    } else {
        if let Some(expected) = &config.auth_token {
            // An explicitly configured empty/whitespace token must never turn
            // the protected routes into the unauthenticated local mode.
            if expected.trim().is_empty() {
                return unauthorized();
            }
            let ok: bool = expected
                .as_bytes()
                .ct_eq(bearer.unwrap_or("").as_bytes())
                .into();
            if !ok {
                return unauthorized();
            }
        }
        ConsumerPrincipal {
            id: "local".into(),
            skill_space_id: config.skill_space_id.clone(),
            subject: "local".into(),
            client_type: ClientType::ConsumerKey,
        }
    };
    let (mut parts, body) = request.into_parts();
    parts.extensions.insert(principal);
    request = axum::http::Request::from_parts(parts, body);
    next.run(request).await
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({ "ok": false, "msg": "permission denied" })),
    )
        .into_response()
}

fn valid_subject(subject: &str) -> Option<&str> {
    if subject.is_empty()
        || subject.chars().count() > MAX_SUBJECT_CHARS
        || subject.chars().any(char::is_control)
    {
        None
    } else {
        Some(subject)
    }
}

fn principal_id(space_id: &str, service_key_id: &str, subject: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("{space_id}|{service_key_id}|{subject}").as_bytes(),
    )
    .simple()
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::get;
    use tower::ServiceExt;

    async fn whoami(State(_config): State<Arc<StandaloneConfig>>, req: Request<Body>) -> Response {
        let principal = req
            .extensions()
            .get::<ConsumerPrincipal>()
            .expect("principal injected");
        axum::Json(serde_json::json!({
            "id": principal.id,
            "subject": principal.subject,
            "space": principal.skill_space_id,
            "client_type": format!("{:?}", principal.client_type),
        }))
        .into_response()
    }

    fn app(config: StandaloneConfig) -> Router {
        let state = Arc::new(config);
        Router::new()
            .route("/mcp", get(whoami))
            .with_state(state.clone())
            .layer(axum::middleware::from_fn_with_state(
                state,
                inject_local_principal,
            ))
    }

    #[tokio::test]
    async fn service_token_derives_stable_per_subject_principal() {
        let config = StandaloneConfig {
            service_token: Some("service-secret".into()),
            ..StandaloneConfig::default()
        };
        let app = app(config.clone());
        for subject in ["alice", "bob"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/mcp")
                        .header(header::AUTHORIZATION, "Bearer service-secret")
                        .header(SERVICE_USER_HEADER, subject)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["subject"], subject);
            assert_eq!(value["space"], "custos_team");
            assert_eq!(value["client_type"], "Service");
            assert_eq!(
                value["id"],
                principal_id(&config.skill_space_id, &config.service_key_id, subject)
            );
        }
    }

    #[tokio::test]
    async fn service_token_rejects_missing_or_bad_credentials() {
        let config = StandaloneConfig {
            service_token: Some("service-secret".into()),
            auth_token: Some("local-secret".into()),
            ..StandaloneConfig::default()
        };
        let app = app(config);
        let cases = [
            ("Bearer service-secret", None),
            ("Bearer local-secret", Some("alice")),
            ("Bearer wrong", Some("alice")),
            ("Bearer service-secret", Some("")),
            ("Bearer service-secret", Some("  ")),
        ];
        for (auth, subject) in cases {
            let mut builder = Request::builder()
                .uri("/mcp")
                .header(header::AUTHORIZATION, auth);
            if let Some(subject) = subject {
                builder = builder.header(SERVICE_USER_HEADER, subject);
            }
            let response = app
                .clone()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{auth} {subject:?}"
            );
        }
        assert!(valid_subject("alice").is_some());
        assert!(valid_subject("a\nb").is_none());
        assert!(valid_subject(&"x".repeat(MAX_SUBJECT_CHARS + 1)).is_none());
    }

    #[tokio::test]
    async fn local_mode_and_docs_remain_compatible() {
        let config = StandaloneConfig {
            auth_token: Some("local-secret".into()),
            ..StandaloneConfig::default()
        };
        let app = app(config);
        for (uri, auth, expected) in [
            ("/mcp", Some("Bearer local-secret"), StatusCode::OK),
            ("/mcp", Some("Bearer wrong"), StatusCode::UNAUTHORIZED),
            ("/docs", None, StatusCode::NOT_FOUND),
        ] {
            let mut builder = Request::builder().uri(uri);
            if let Some(auth) = auth {
                builder = builder.header(header::AUTHORIZATION, auth);
            }
            let response = app
                .clone()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{uri} {auth:?}");
        }
    }

    #[tokio::test]
    async fn empty_auth_token_never_authenticates_a_request() {
        let config = StandaloneConfig {
            auth_token: Some(String::new()),
            ..StandaloneConfig::default()
        };
        let response = app(config)
            .oneshot(Request::builder().uri("/mcp").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
