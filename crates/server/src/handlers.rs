//! HTTP route handlers for API endpoints, Match Library, live SSE events, and static fallbacks.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{FromRequest, Multipart, Path, Request, State};
use axum::http::header::HeaderName;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures_core::Stream;
use http_body_util::BodyExt;
use serde::Serialize;
use tokio::sync::{broadcast, mpsc};
use tracing::{error, info, warn};

use crate::error::ApiError;
use crate::sha256::sha256_hex;
use crate::store::{normalize_source, MatchStore, MatchSummary};

/// Shared server runtime state passed to HTTP handlers.
#[derive(Debug, Clone)]
pub struct AppState {
    pub max_upload_bytes: usize,
    pub store: MatchStore,
    pub watch_dirs: Arc<Vec<String>>,
}

/// Extra allowance for multipart form boundaries and headers when pre-checking `Content-Length`.
const MULTIPART_HEADER_OVERHEAD_BYTES: usize = 1024 * 1024;
/// Upper bound for eager buffer pre-allocation from untrusted `Content-Length` headers.
const MAX_EAGER_PREALLOC_BYTES: usize = 16 * 1024 * 1024;
/// Keep-alive ping interval for SSE clients.
const SSE_KEEP_ALIVE_SECS: u64 = 15;

static X_MATCH_ID: HeaderName = HeaderName::from_static("x-match-id");
static X_CACHE: HeaderName = HeaderName::from_static("x-cache");
static X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

static SAMPLE_MATCH_JSON: OnceLock<Bytes> = OnceLock::new();

const EMBEDDED_INDEX_HTML: &str = include_str!("../../../web/index.html");
const EMBEDDED_STYLES_CSS: &str = include_str!("../../../web/styles.css");
const EMBEDDED_APP_JS: &str = include_str!("../../../web/app.js");
const EMBEDDED_REPLAY_JS: &str = include_str!("../../../web/replay.js");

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
#[serde(rename_all = "camelCase")]
struct HealthResponse<'a> {
    status: &'static str,
    version: &'static str,
    auto_watch: bool,
    watch_dirs: &'a [String],
}

/// `GET /api/health` and `GET /api/status`
pub async fn health(State(state): State<AppState>) -> Response {
    let watch_dirs = state.watch_dirs.as_slice();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(HealthResponse {
            status: "ok",
            version: env!("CARGO_PKG_VERSION"),
            auto_watch: !watch_dirs.is_empty(),
            watch_dirs,
        }),
    )
        .into_response()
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

#[derive(Debug, Serialize)]
struct MatchListResponse {
    matches: Vec<MatchSummary>,
}

/// `GET /api/matches` -> `{ "matches": [ MatchSummary, ... ] }` (newest first).
pub async fn list_matches(State(state): State<AppState>) -> impl IntoResponse {
    let matches = state.store.list();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(MatchListResponse { matches }),
    )
}

/// `GET /api/matches/{id}` -> full `MatchAnalysis` JSON or 404.
pub async fn get_match(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let store = state.store.clone();
    let id_lookup = id.clone();

    let payload = tokio::task::spawn_blocking(move || store.get_json_bytes(&id_lookup))
        .await
        .map_err(|join_err| {
            error!(error = %join_err, "match lookup worker task failed");
            ApiError::Internal("Internal error while loading match.".to_string())
        })?
        .map_err(|io_err| {
            error!(id = %id, error = %io_err, "failed reading stored match");
            ApiError::Internal("Failed to read stored match.".to_string())
        })?;

    let Some(bytes) = payload else {
        return Err(ApiError::NotFound("Match not found.".to_string()));
    };

    let mut response = (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response();

    if let Ok(val) = HeaderValue::from_str(&id) {
        response.headers_mut().insert(X_MATCH_ID.clone(), val);
    }

    Ok(response)
}

/// `DELETE /api/matches/{id}` -> `204 No Content` or `404`.
pub async fn delete_match(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let store = state.store.clone();
    let id_delete = id.clone();

    let deleted = tokio::task::spawn_blocking(move || store.delete(&id_delete))
        .await
        .map_err(|join_err| {
            error!(error = %join_err, "match delete worker task failed");
            ApiError::Internal("Internal error while deleting match.".to_string())
        })?
        .map_err(|io_err| {
            error!(id = %id, error = %io_err, "failed deleting stored match");
            ApiError::Internal("Failed to delete stored match.".to_string())
        })?;

    if !deleted {
        return Err(ApiError::NotFound("Match not found.".to_string()));
    }

    Ok((
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
    )
        .into_response())
}

#[derive(Debug, Serialize)]
struct MatchExistsResponse {
    exists: bool,
    id: Option<String>,
}

/// `GET /api/matches/exists/{sha256}` -> `{ "exists": bool, "id": Option<String> }`.
pub async fn match_exists(
    State(state): State<AppState>,
    Path(sha256): Path<String>,
) -> impl IntoResponse {
    let id = state.store.find_id_by_sha256(&sha256);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(MatchExistsResponse {
            exists: id.is_some(),
            id,
        }),
    )
}

/// Lightweight stream bridging `broadcast::Receiver<MatchSummary>` to Axum SSE events.
struct SseEventStream {
    rx: mpsc::Receiver<Result<Event, Infallible>>,
}

impl Stream for SseEventStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// `GET /api/events` -> Server-Sent Events emitting `"new_match"` JSON payloads + keep-alive pings.
pub async fn events(State(state): State<AppState>) -> impl IntoResponse {
    let mut broadcast_rx = state.store.subscribe();
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(32);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                msg = broadcast_rx.recv() => {
                    match msg {
                        Ok(summary) => {
                            match Event::default().event("new_match").json_data(&summary) {
                                Ok(event) => {
                                    if tx.send(Ok(event)).await.is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    warn!(error = %err, "failed serializing SSE new_match event");
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped, "SSE client lagged behind match event stream");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let sse = Sse::new(SseEventStream { rx }).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(SSE_KEEP_ALIVE_SECS))
            .text("ping"),
    );

    (
        [
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (X_ACCEL_BUFFERING.clone(), HeaderValue::from_static("no")),
        ],
        sse,
    )
}

enum AnalyzeTaskOutcome {
    CacheHit {
        id: String,
        filename: String,
        map_name: String,
        payload: Bytes,
    },
    Analyzed {
        id: String,
        filename: String,
        map_name: String,
        total_rounds: u32,
        file_size_bytes: u64,
        parse_time_ms: u64,
        payload: Bytes,
    },
}

/// `POST /api/analyze`
///
/// Supports both:
/// - `multipart/form-data` with file field `"demo"`
/// - raw `application/octet-stream` (or raw binary body) with optional `X-Filename` header
///
/// Computes SHA-256 of uploaded bytes; if already stored in [`MatchStore`], returns the cached
/// `MatchAnalysis` immediately. Otherwise parses, analyzes, persists (using `X-Source` header
/// `"auto"` or `"upload"`), broadcasts an SSE `"new_match"` event, and returns `MatchAnalysis`
/// with the `X-Match-Id` header.
pub async fn analyze(
    State(state): State<AppState>,
    req: Request<Body>,
) -> Result<Response, ApiError> {
    let source = req
        .headers()
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .map(normalize_source)
        .unwrap_or("upload");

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
    let store = state.store.clone();

    let outcome = tokio::task::spawn_blocking(move || -> Result<AnalyzeTaskOutcome, ApiError> {
        let sha256 = sha256_hex(&demo_bytes);

        match store.get_by_sha256_json_bytes(&sha256) {
            Ok(Some((summary, payload))) => {
                return Ok(AnalyzeTaskOutcome::CacheHit {
                    id: summary.id,
                    filename: summary.filename,
                    map_name: summary.map_name,
                    payload,
                });
            }
            Ok(None) => {}
            Err(err) => {
                warn!(error = %err, "match cache lookup failed; falling back to parse");
            }
        }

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

        let (summary, payload, _) = store.insert(&sha256, &analysis, source).map_err(|err| {
            error!(error = %err, "failed storing analyzed match");
            ApiError::Internal("Failed to store analyzed match.".to_string())
        })?;

        Ok(AnalyzeTaskOutcome::Analyzed {
            id: summary.id,
            filename: analysis.match_info.filename,
            map_name: analysis.match_info.map_name,
            total_rounds: analysis.match_info.total_rounds,
            file_size_bytes: analysis.match_info.file_size_bytes,
            parse_time_ms: analysis.match_info.parse_time_ms,
            payload,
        })
    })
    .await
    .map_err(|join_err| {
        error!(error = %join_err, "demo analysis worker task failed");
        ApiError::Internal("Internal error while analyzing demo file.".to_string())
    })??;

    let (match_id, cache_status, payload) = match outcome {
        AnalyzeTaskOutcome::CacheHit {
            id,
            filename,
            map_name,
            payload,
        } => {
            info!(
                match_id = %id,
                filename = %filename,
                map = %map_name,
                source,
                "served cached CS2 demo analysis by SHA-256"
            );
            (id, "hit", payload)
        }
        AnalyzeTaskOutcome::Analyzed {
            id,
            filename,
            map_name,
            total_rounds,
            file_size_bytes,
            parse_time_ms,
            payload,
        } => {
            info!(
                match_id = %id,
                filename = %filename,
                map = %map_name,
                rounds = total_rounds,
                file_size_bytes,
                parse_time_ms,
                source,
                "analyzed CS2 demo"
            );
            (id, "miss", payload)
        }
    };

    let mut response = (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (X_CACHE.clone(), HeaderValue::from_static(cache_status)),
        ],
        payload,
    )
        .into_response();

    if let Ok(val) = HeaderValue::from_str(&match_id) {
        response.headers_mut().insert(X_MATCH_ID.clone(), val);
    }

    Ok(response)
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

/// Embedded fallback for `GET /replay.js`.
pub async fn embedded_replay_js() -> impl IntoResponse {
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
        EMBEDDED_REPLAY_JS,
    )
}

/// Embedded fallback for `GET /maps/{name}` serving optimized official CS2 radar WebPs.
pub async fn embedded_map_radar(Path(name): Path<String>) -> Response {
    let bytes: Option<&'static [u8]> = match name.as_str() {
        "de_mirage.webp" => Some(include_bytes!("../../../web/maps/de_mirage.webp")),
        "de_dust2.webp" => Some(include_bytes!("../../../web/maps/de_dust2.webp")),
        "de_inferno.webp" => Some(include_bytes!("../../../web/maps/de_inferno.webp")),
        "de_nuke.webp" => Some(include_bytes!("../../../web/maps/de_nuke.webp")),
        "de_nuke_lower.webp" => Some(include_bytes!("../../../web/maps/de_nuke_lower.webp")),
        "de_ancient.webp" => Some(include_bytes!("../../../web/maps/de_ancient.webp")),
        "de_anubis.webp" => Some(include_bytes!("../../../web/maps/de_anubis.webp")),
        "de_overpass.webp" => Some(include_bytes!("../../../web/maps/de_overpass.webp")),
        "de_vertigo.webp" => Some(include_bytes!("../../../web/maps/de_vertigo.webp")),
        "de_vertigo_lower.webp" => Some(include_bytes!("../../../web/maps/de_vertigo_lower.webp")),
        "de_train.webp" => Some(include_bytes!("../../../web/maps/de_train.webp")),
        "de_train_lower.webp" => Some(include_bytes!("../../../web/maps/de_train_lower.webp")),
        "de_cache.webp" => Some(include_bytes!("../../../web/maps/de_cache.webp")),
        "cs_office.webp" => Some(include_bytes!("../../../web/maps/cs_office.webp")),
        _ => None,
    };

    match bytes {
        Some(data) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("image/webp")),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=86400"),
                ),
            ],
            data,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
