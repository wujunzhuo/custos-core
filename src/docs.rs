//! Public read-only routes for the core agent-facing guides.

use axum::Router;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

const INDEX: &str = include_str!("../docs/index.md");
const CONVENTIONS: &str = include_str!("../docs/conventions.md");
const ROOT: &str = include_str!("../docs/root.md");
const ADMIN: &str = include_str!("../docs/admin.md");
const SKILL_AUTHORING: &str = include_str!("../docs/skill-authoring.md");
const CONSUMER: &str = include_str!("../docs/consumer.md");
const INTEGRATION: &str = include_str!("../docs/integration.md");

pub fn router() -> Router {
    Router::new()
        .route("/docs", get(index))
        .route("/docs/", get(index))
        .route("/docs/index.md", get(index))
        .route("/docs/conventions.md", get(conventions))
        .route("/docs/root.md", get(root))
        .route("/docs/admin.md", get(admin))
        .route("/docs/skill-authoring.md", get(skill_authoring))
        .route("/docs/consumer.md", get(consumer))
        .route("/docs/integration.md", get(integration))
}

fn markdown_document(content: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
        content,
    )
        .into_response()
}

async fn index() -> Response {
    markdown_document(INDEX)
}
async fn conventions() -> Response {
    markdown_document(CONVENTIONS)
}
async fn root() -> Response {
    markdown_document(ROOT)
}
async fn admin() -> Response {
    markdown_document(ADMIN)
}
async fn skill_authoring() -> Response {
    markdown_document(SKILL_AUTHORING)
}
async fn consumer() -> Response {
    markdown_document(CONSUMER)
}
async fn integration() -> Response {
    markdown_document(INTEGRATION)
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    use super::router;

    #[tokio::test]
    async fn docs_routes_serve_markdown() {
        for (path, marker) in [
            ("/docs", "# Custos"),
            ("/docs/conventions.md", "# "),
            ("/docs/consumer.md", "# "),
            ("/docs/integration.md", "# "),
        ] {
            let response = router()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/markdown; charset=utf-8",
                "{path}"
            );
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(String::from_utf8_lossy(&bytes).contains(marker), "{path}");
        }
    }
}
