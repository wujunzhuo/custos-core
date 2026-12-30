//! Static-token authentication and principal injection for the standalone service.
//!
//! One required `auth_token` guards `/mcp` and session-file routes; `/docs` stays
//! public. A request carrying `x-custos-on-behalf-of` derives a stable per-subject
//! principal, while a request without that header uses the reserved anonymous
//! subject `"."`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use subtle::ConstantTimeEq;

use crate::model::ClientType;
use crate::ports::ConsumerPrincipal;

use super::config::StandaloneConfig;

/// Fixed trusted header naming the end user on behalf of whom the caller acts.
pub const SERVICE_USER_HEADER: &str = "x-custos-on-behalf-of";

/// Reserved subject used when `SERVICE_USER_HEADER` is absent.
pub const ANONYMOUS_SUBJECT: &str = ".";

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
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    let ok: bool = config.auth_token.as_bytes().ct_eq(bearer.as_bytes()).into();
    if !ok || config.auth_token.trim().is_empty() {
        return unauthorized();
    }
    let subject = match request.headers().get(SERVICE_USER_HEADER) {
        Some(value) => {
            let Some(text) = value.to_str().ok().map(str::trim).and_then(valid_subject) else {
                return unauthorized();
            };
            text
        }
        None => ANONYMOUS_SUBJECT,
    };
    let principal = ConsumerPrincipal {
        id: principal_id(&config.skill_space_id, subject),
        skill_space_id: config.skill_space_id.clone(),
        subject: subject.to_string(),
        client_type: ClientType::Service,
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

fn principal_id(space_id: &str, subject: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("{space_id}|{subject}").as_bytes(),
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

    fn config() -> StandaloneConfig {
        StandaloneConfig {
            auth_token: "shared-secret".into(),
            ..StandaloneConfig::default()
        }
    }

    #[tokio::test]
    async fn derives_stable_per_subject_principal() {
        let config = config();
        let app = app(config.clone());
        for subject in ["alice", "bob"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/mcp")
                        .header(header::AUTHORIZATION, "Bearer shared-secret")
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
            assert_eq!(value["id"], principal_id(&config.skill_space_id, subject));
        }
    }

    #[tokio::test]
    async fn missing_on_behalf_of_header_uses_anonymous_subject() {
        let config = config();
        let response = app(config.clone())
            .oneshot(
                Request::builder()
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, "Bearer shared-secret")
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
        assert_eq!(value["subject"], ANONYMOUS_SUBJECT);
        assert_eq!(
            value["id"],
            principal_id(&config.skill_space_id, ANONYMOUS_SUBJECT)
        );
    }

    #[tokio::test]
    async fn rejects_missing_or_bad_credentials_and_malformed_subjects() {
        let app = app(config());
        let cases = [
            ("Bearer wrong", Some("alice")),
            ("Bearer shared-secret", Some("")),
            ("Bearer shared-secret", Some("  ")),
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
        assert_eq!(valid_subject(ANONYMOUS_SUBJECT), Some(ANONYMOUS_SUBJECT));
        assert!(valid_subject(&"x".repeat(MAX_SUBJECT_CHARS + 1)).is_none());
    }

    #[tokio::test]
    async fn docs_route_stays_public_and_empty_token_never_authenticates() {
        let response = app(config())
            .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = app(StandaloneConfig::default())
            .oneshot(
                Request::builder()
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, "Bearer shared-secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
