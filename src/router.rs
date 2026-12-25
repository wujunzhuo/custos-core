//! Core HTTP router: MCP, session files and agent-facing docs.
//!
//! The host authenticates callers and injects `Extension<ConsumerPrincipal>`
//! before delegating matching paths to this router.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::ServerConfig;
use crate::context::RequestContext;
use crate::docs;
use crate::error::{AUTH_DENIED, AppError, NOT_FOUND, Result};
use crate::mcp::{clean_sandbox_id, execute_run_code, mcp_handler, mcp_handler_with_space};
use crate::ports::ConsumerPrincipal;
use crate::sandbox::SandboxKey;
use crate::sandbox_files::FILE_NOTICE;
use crate::state::CoreState;

/// Core routes parameterized by `CoreState` using default request limits.
/// Hosts with custom [`ServerConfig`] values should call
/// [`routes_with_limits`] to apply those limits before `.with_state(...)`.
pub fn routes() -> Router<CoreState> {
    routes_with_limits(&ServerConfig::default())
}

/// Core routes with configured request-body limits. The general limit is a
/// hard ceiling; MCP and multipart routes may set smaller limits.
pub fn routes_with_limits(server: &ServerConfig) -> Router<CoreState> {
    let mcp_limit = server.body_limit_bytes.min(server.mcp_body_limit_bytes);
    let upload_limit = server.body_limit_bytes.min(server.upload_body_limit_bytes);
    Router::new()
        .route(
            "/mcp",
            post(mcp_handler).layer(DefaultBodyLimit::max(mcp_limit)),
        )
        .route(
            "/mcp/{space_id}",
            post(mcp_handler_with_space).layer(DefaultBodyLimit::max(mcp_limit)),
        )
        .route(
            "/api/space/{space_id}/sandbox/{sandbox_id}/file",
            post(upload_sandbox_file)
                .layer(DefaultBodyLimit::max(upload_limit))
                .get(get_sandbox_file),
        )
        .route(
            "/api/space/{space_id}/run_code",
            post(run_code).layer(DefaultBodyLimit::max(mcp_limit)),
        )
}

/// REST body for the direct `run_code` endpoint. Mirrors the MCP `run_code`
/// tool arguments: `session_id` selects a cached sandbox, `_meta` carries the
/// same harness correlation fields and context envelope as MCP `_meta`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunCodeRequest {
    code: String,
    #[serde(default)]
    skill_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    ttl_seconds: Option<u64>,
    #[serde(default, rename = "_meta")]
    meta: Option<Value>,
}

/// Direct REST execution route backed by the same `ExecutionService` and
/// `execute_run_code` helper as MCP `tools/call`.
async fn run_code(
    State(state): State<CoreState>,
    Extension(client): Extension<ConsumerPrincipal>,
    Path(space_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if client.skill_space_id != space_id {
        return AppError::Forbidden(AUTH_DENIED.into()).into_response();
    }
    let request: RunCodeRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => {
            return AppError::BadRequest(format!("invalid run_code request: {err}"))
                .into_response();
        }
    };
    if request.meta.as_ref().is_some_and(|meta| !meta.is_object()) {
        return AppError::BadRequest("_meta must be an object".into()).into_response();
    }
    let context = RequestContext::from_headers(&headers).with_mcp_meta(request.meta.as_ref());
    let explicit_sandbox = clean_sandbox_id(request.session_id.as_deref());
    let skill_id = request
        .skill_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let started = std::time::Instant::now();
    match execute_run_code(
        &state,
        &client,
        skill_id,
        &request.code,
        &context,
        explicit_sandbox.as_deref(),
        request.ttl_seconds,
    )
    .await
    {
        Ok(data) => {
            let is_error = data
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_none_or(|code| code != 0)
                || data
                    .get("timed_out")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let duration_ms = started.elapsed().as_millis() as u64;
            if is_error {
                let execution_id = data.get("execution_id").and_then(|v| v.as_str());
                let result_session_id = data.get("session_id").and_then(|v| v.as_str());
                tracing::warn!(
                    client_key_id = ?client.id,
                    skill_space_id = %client.skill_space_id,
                    skill_id = ?skill_id,
                    ?execution_id,
                    session_id = ?result_session_id,
                    duration_ms,
                    "direct run_code failed"
                );
            }
            Json(json!({"ok": true, "data": data})).into_response()
        }
        Err(err) => err.into_response(),
    }
}

/// Convenience router with `CoreState` and core docs already supplied.
pub fn router(state: CoreState) -> Router {
    let docs = docs::router_with(
        docs::GuideVars::from_core(&state.config),
        docs::GuideVars::new(),
    );
    routes_with_limits(&state.config.server)
        .with_state(state)
        .merge(docs)
}

fn sandbox_file_key(
    client: &ConsumerPrincipal,
    space_id: &str,
    sandbox_id: &str,
) -> Result<SandboxKey> {
    if client.skill_space_id != space_id {
        return Err(AppError::Forbidden(crate::error::AUTH_DENIED.into()));
    }
    if sandbox_id.is_empty() || sandbox_id.len() > crate::context::MAX_SANDBOX_ID_BYTES {
        return Err(AppError::BadRequest(format!(
            "sandbox_id must not be empty or exceed {} bytes",
            crate::context::MAX_SANDBOX_ID_BYTES
        )));
    }
    Ok(SandboxKey {
        skill_space_id: space_id.to_string(),
        client_key_id: client.id.clone(),
        sandbox_id: sandbox_id.to_string(),
    })
}

/// Uploads a user file into the session's `$HOME/uploads/` bind mount.
async fn upload_sandbox_file(
    State(state): State<CoreState>,
    Extension(client): Extension<ConsumerPrincipal>,
    Path((space_id, sandbox_id)): Path<(String, String)>,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let key = sandbox_file_key(&client, &space_id, &sandbox_id)?;
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut ttl_seconds: Option<u64> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::BadRequest(err.to_string()))?
    {
        match field.name() {
            Some("file") => {
                let name = field
                    .file_name()
                    .map(str::to_string)
                    .ok_or_else(|| AppError::BadRequest("missing file name".into()))?;
                file = Some((
                    name,
                    field
                        .bytes()
                        .await
                        .map_err(|err| AppError::BadRequest(err.to_string()))?
                        .to_vec(),
                ));
            }
            Some("ttl_seconds") => {
                let text = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(err.to_string()))?;
                ttl_seconds = Some(
                    text.trim()
                        .parse()
                        .map_err(|_| AppError::BadRequest("invalid ttl_seconds".into()))?,
                );
            }
            _ => {}
        }
    }
    let (name, bytes) =
        file.ok_or_else(|| AppError::BadRequest("missing multipart field 'file'".into()))?;
    let info = state
        .sandbox_files
        .write_upload(&key, &name, &bytes, ttl_seconds)
        .await?;
    state.execution.refresh_sandbox_activity(&key).await?;
    Ok(Json(
        json!({ "ok": true, "data": { "file": info, "notice": FILE_NOTICE } }),
    ))
}

#[derive(Deserialize)]
struct SandboxFileQuery {
    path: Option<String>,
}

/// Lists `uploads/` + `outputs/`, or downloads one file and renews its TTL.
async fn get_sandbox_file(
    State(state): State<CoreState>,
    Extension(client): Extension<ConsumerPrincipal>,
    Path((space_id, sandbox_id)): Path<(String, String)>,
    Query(query): Query<SandboxFileQuery>,
) -> Result<Response> {
    let key = sandbox_file_key(&client, &space_id, &sandbox_id)?;
    let Some(path) = query.path else {
        if state.sandbox_files.touch_if_exists(&key).await? {
            state.execution.refresh_sandbox_activity(&key).await?;
        }
        let files = state.sandbox_files.list(&key).await?;
        return Ok(Json(json!({
            "ok": true,
            "data": {
                "files": files,
                "expires_at": state.sandbox_files.expiry_for(&key),
                "notice": FILE_NOTICE,
            }
        }))
        .into_response());
    };
    let Some((bytes, mime)) = state.sandbox_files.read(&key, &path).await? else {
        return Err(AppError::NotFound(NOT_FOUND.to_string()));
    };
    state.sandbox_files.touch_checked(&key).await?;
    state.execution.refresh_sandbox_activity(&key).await?;
    let name = path.rsplit('/').next().unwrap_or(&path);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    if let Ok(disposition) = HeaderValue::from_str(&content_disposition(name)) {
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    if let Some(expires_at) = state.sandbox_files.expiry_for(&key)
        && let Ok(value) = HeaderValue::from_str(&expires_at.to_rfc3339())
    {
        headers.insert("x-custos-file-expires-at", value);
    }
    Ok((headers, bytes).into_response())
}

fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_graphic() && ch != '"' && ch != '\\' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for byte in name.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}
