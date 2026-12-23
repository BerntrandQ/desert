//! HTTP route handlers for API endpoints and embedded static asset fallbacks.

use std::sync::OnceLock;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{FromRequest, Multipart, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use http_body_util::BodyExt;
use serde::Serialize;
use tracing::{error, info};

use crate::error::ApiError;

/// Shared server configuration state passed to handlers.
#[derive(Debug, Clone, Copy)]
pub struct AppState {
    pub max_upload_bytes: usize,
}

/// Extra allowance for multipart form boundaries and headers when pre-checking `Content-Length`.
const MULTIPART_HEADER_OVERHEAD_BYTES: usize = 1024 * 1024;
/// Upper bound for eager buffer pre-allocation from untrusted `Content-Length` headers.
const MAX_EAGER_PREALLOC_BYTES: usize = 16 * 1024 * 1024;

static SAMPLE_MATCH_JSON: OnceLock<Bytes> = OnceLock::new();

const EMBEDDED_INDEX_HTML: &str = include_str!("../../../web/index.html");
const EMBEDDED_STYLES_CSS: &str = include_str!("../../../web/styles.css");
const EMBEDDED_APP_JS: &str = include_str!("../../../web/app.js");

/// Pre-compute and cache the serialized `/api/sample` JSON payload.
pub fn warm_sample_cache() {
    let _ = cached_sample_json();
}

fn cached_sample_json() -> &'static Bytes {
    SAMPLE_MATCH_JSON.get_or_init(|| {
        let analysis = cs2_analytics::analyze_sample_match();
        let bytes = serde_json::to_vec(&analysis)
            .expect("MatchAnalysis serialization for sample match should never fail");
        Bytes::from(bytes)
    })
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
}

/// `GET /api/health`
pub async fn health() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(HealthResponse {
            status: "ok",
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
}

/// `GET /api/sample`
pub async fn sample() -> impl IntoResponse {
    let payload = cached_sample_json().clone();
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            ),
        ],
        payload,
    )
}

/// `POST /api/analyze`
///
/// Supports both:
/// - `multipart/form-data` with file field `"demo"`
/// - raw `application/octet-stream` (or raw binary body) with optional `X-Filename` header
pub async fn analyze(
    State(state): State<AppState>,
    req: Request<Body>,
) -> Result<Response, ApiError> {
    let is_multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| {
            ct.trim()
                .to_ascii_lowercase()
                .starts_with("multipart/form-data")
        })
        .unwrap_or(false);

    let (filename, demo_bytes) = if is_multipart {
        extract_multipart_demo(req, state.max_upload_bytes).await?
    } else {
        extract_raw_demo(req, state.max_upload_bytes).await?
    };

    if demo_bytes.is_empty() {
        return Err(ApiError::BadRequest(
            "The uploaded demo file is empty.".to_string(),
        ));
    }

    let file_size_bytes = demo_bytes.len() as u64;
    let started = Instant::now();
    let filename_for_task = filename.clone();

    let result = tokio::task::spawn_blocking(move || {
        let parsed = cs2_parser::parse_demo_bytes(&demo_bytes, &filename_for_task)?;
        let mut analysis = cs2_analytics::analyze_match(&parsed);
        let elapsed_ms = started.elapsed().as_millis() as u64;

        analysis.match_info.parse_time_ms = elapsed_ms;
        if analysis.match_info.file_size_bytes == 0 {
            analysis.match_info.file_size_bytes = file_size_bytes;
        }
        if analysis.match_info.filename.trim().is_empty() {
            analysis.match_info.filename = filename_for_task;
        }
        analysis.match_info.is_sample = false;

        Ok::<_, cs2_parser::ParseError>(analysis)
    })
    .await
    .map_err(|join_err| {
        error!(error = %join_err, "demo analysis worker task failed");
        ApiError::Internal("Internal error while analyzing demo file.".to_string())
    })?;

    let analysis = result.map_err(ApiError::from)?;

    info!(
        filename = %analysis.match_info.filename,
        map = %analysis.match_info.map_name,
        rounds = analysis.match_info.total_rounds,
        file_size_bytes = analysis.match_info.file_size_bytes,
        parse_time_ms = analysis.match_info.parse_time_ms,
        "analyzed CS2 demo"
    );

    Ok((
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(analysis),
    )
        .into_response())
}

async fn extract_multipart_demo(
    req: Request<Body>,
    max_upload_bytes: usize,
) -> Result<(String, Vec<u8>), ApiError> {
    if let Some(content_len) = parse_content_length(req.headers()) {
        let multipart_limit = max_upload_bytes.saturating_add(MULTIPART_HEADER_OVERHEAD_BYTES);
        if content_len > multipart_limit {
            return Err(ApiError::PayloadTooLarge {
                max_bytes: max_upload_bytes,
            });
        }
    }

    let mut multipart = Multipart::from_request(req, &())
        .await
        .map_err(|err| ApiError::BadRequest(format!("Invalid multipart upload: {err}")))?;

    let mut demo_bytes: Option<Vec<u8>> = None;
    let mut filename = "upload.dem".to_string();

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|err| ApiError::BadRequest(format!("Malformed multipart stream: {err}")))?
    {
        if field.name() == Some("demo") {
            if let Some(raw_name) = field.file_name() {
                filename = sanitize_filename(raw_name);
            }

            let mut buf = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|err| ApiError::BadRequest(format!("Failed reading demo upload: {err}")))?
            {
                if buf.len().saturating_add(chunk.len()) > max_upload_bytes {
                    return Err(ApiError::PayloadTooLarge {
                        max_bytes: max_upload_bytes,
                    });
                }
                buf.extend_from_slice(&chunk);
            }

            demo_bytes = Some(buf);
            break;
        }
    }

    match demo_bytes {
        Some(bytes) => Ok((filename, bytes)),
        None => Err(ApiError::BadRequest(
            "Missing multipart file field \"demo\".".to_string(),
        )),
    }
}

async fn extract_raw_demo(
    req: Request<Body>,
    max_upload_bytes: usize,
) -> Result<(String, Vec<u8>), ApiError> {
    let content_len = parse_content_length(req.headers());
    if let Some(len) = content_len {
        if len > max_upload_bytes {
            return Err(ApiError::PayloadTooLarge {
                max_bytes: max_upload_bytes,
            });
        }
    }

    let filename = req
        .headers()
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .map(sanitize_filename)
        .unwrap_or_else(|| "upload.dem".to_string());

    let initial_cap = content_len
        .unwrap_or(0)
        .min(max_upload_bytes)
        .min(MAX_EAGER_PREALLOC_BYTES);
    let mut buf = Vec::with_capacity(initial_cap);
    let mut body = req.into_body();

    while let Some(frame_res) = body.frame().await {
        let frame = frame_res
            .map_err(|err| ApiError::BadRequest(format!("Failed reading request body: {err}")))?;
        if let Ok(data) = frame.into_data() {
            if buf.len().saturating_add(data.len()) > max_upload_bytes {
                return Err(ApiError::PayloadTooLarge {
                    max_bytes: max_upload_bytes,
                });
            }
            buf.extend_from_slice(&data);
        }
    }

    Ok((filename, buf))
}

fn parse_content_length(headers: &HeaderMap) -> Option<usize> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let cleaned = base.trim();
    if cleaned.is_empty() {
        "upload.dem".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Fallback JSON 404 handler for unknown `/api/*` routes.
pub async fn api_not_found() -> ApiError {
    ApiError::NotFound("API endpoint not found.".to_string())
}

/// Embedded fallback for `GET /` and `GET /index.html`.
pub async fn embedded_index() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        EMBEDDED_INDEX_HTML,
    )
}

/// Embedded fallback for `GET /styles.css`.
pub async fn embedded_styles() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/css; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=60"),
            ),
        ],
        EMBEDDED_STYLES_CSS,
    )
}

/// Embedded fallback for `GET /app.js`.
pub async fn embedded_app_js() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=60"),
            ),
        ],
        EMBEDDED_APP_JS,
    )
}
