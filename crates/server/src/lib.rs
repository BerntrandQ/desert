//! Fast Axum HTTP backend for the CS2 Demo Analyzer web application.

pub mod error;
pub mod handlers;

use std::path::{Path, PathBuf};

use axum::extract::DefaultBodyLimit;
use axum::http::{header, HeaderValue};
use axum::routing::{any, get, post};
use axum::Router;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

pub use crate::handlers::warm_sample_cache;
use crate::handlers::AppState;

/// Default bind host address.
pub const DEFAULT_HOST: &str = "0.0.0.0";
/// Default listening TCP port.
pub const DEFAULT_PORT: u16 = 3000;
/// Maximum accepted `.dem` upload size (512 MiB).
pub const MAX_UPLOAD_BYTES: usize = 512 * 1024 * 1024;

/// Runtime configuration for the CS2 Demo Analyzer HTTP server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub web_dir: Option<PathBuf>,
    pub max_upload_bytes: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST.to_string(),
            port: DEFAULT_PORT,
            web_dir: resolve_web_dir(None),
            max_upload_bytes: MAX_UPLOAD_BYTES,
        }
    }
}

impl ServerConfig {
    /// Load configuration from `HOST`, `PORT`, and `WEB_DIR` environment variables.
    pub fn from_env() -> Self {
        let host = std::env::var("HOST")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_HOST.to_string());

        let port = std::env::var("PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(DEFAULT_PORT);

        let web_dir_env = std::env::var("WEB_DIR").ok();
        let web_dir = resolve_web_dir(web_dir_env.as_deref());

        Self {
            host,
            port,
            web_dir,
            max_upload_bytes: MAX_UPLOAD_BYTES,
        }
    }

    /// Format the TCP socket bind address (`HOST:PORT`).
    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// Locate the static web directory on disk, preferring `WEB_DIR`, then `./web`,
/// then `CARGO_MANIFEST_DIR/../../web`. Returns `None` if no directory exists
/// (in which case the server falls back to embedded static assets).
pub fn resolve_web_dir(env_override: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }

    let cwd_web = Path::new("./web");
    if cwd_web.is_dir() {
        return Some(cwd_web.to_path_buf());
    }

    let manifest_web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
    if manifest_web.is_dir() {
        return Some(manifest_web);
    }

    None
}

/// Construct the configured Axum [`Router`] with API endpoints, static file serving,
/// gzip/brotli compression, CORS, and structured HTTP tracing.
pub fn build_router(config: &ServerConfig) -> Router {
    let state = AppState {
        max_upload_bytes: config.max_upload_bytes,
    };

    let analyze_route = Router::new()
        .route("/api/analyze", post(handlers::analyze))
        .layer(DefaultBodyLimit::disable());

    let api_router = Router::new()
        .route("/api/health", get(handlers::health))
        .route("/api/sample", get(handlers::sample))
        .merge(analyze_route)
        .route("/api/{*path}", any(handlers::api_not_found))
        .with_state(state);

    let app = if let Some(web_dir) = &config.web_dir {
        let serve_dir = ServeDir::new(web_dir).append_index_html_on_directories(true);
        api_router.fallback_service(serve_dir)
    } else {
        api_router
            .route("/", get(handlers::embedded_index))
            .route("/index.html", get(handlers::embedded_index))
            .route("/styles.css", get(handlers::embedded_styles))
            .route("/app.js", get(handlers::embedded_app_js))
    };

    app.layer(SetResponseHeaderLayer::if_not_present(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=60"),
    ))
    .layer(CompressionLayer::new().gzip(true).br(true))
    .layer(CorsLayer::permissive())
    .layer(TraceLayer::new_for_http())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use cs2_core::MatchAnalysis;
    use http_body_util::BodyExt;
    use serde_json::Value;
    use tower::ServiceExt;

    async fn read_body_bytes(response: axum::response::Response) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .expect("collect response body")
            .to_bytes()
            .to_vec()
    }

    fn multipart_body(boundary: &str, field_name: &str, filename: &str, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(payload);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        body
    }

    #[tokio::test]
    async fn health_endpoint_returns_ok_json() {
        let app = build_router(&ServerConfig::default());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = read_body_bytes(response).await;
        let json: Value = serde_json::from_slice(&body).expect("valid health JSON");
        assert_eq!(json["status"], "ok");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn sample_endpoint_returns_valid_match_analysis_json() {
        let app = build_router(&ServerConfig::default());
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sample")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(content_type.contains("application/json"));

        let body = read_body_bytes(response).await;
        let analysis: MatchAnalysis =
            serde_json::from_slice(&body).expect("valid MatchAnalysis JSON");
        assert!(!analysis.players.is_empty(), "sample should contain players");
        assert!(!analysis.rounds.is_empty(), "sample should contain rounds");
        assert!(analysis.match_info.is_sample);

        // Second request should return identical cached bytes cleanly.
        let response2 = app
            .oneshot(
                Request::builder()
                    .uri("/api/sample")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response2.status(), StatusCode::OK);
        let body2 = read_body_bytes(response2).await;
        assert_eq!(body, body2);
    }

    #[tokio::test]
    async fn analyze_rejects_invalid_raw_bytes_with_json_error() {
        let app = build_router(&ServerConfig::default());
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .header("x-filename", "corrupt.dem")
                    .body(Body::from(b"NOT_A_VALID_CS2_DEMO_FILE".to_vec()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = read_body_bytes(response).await;
        let json: Value = serde_json::from_slice(&body).expect("JSON error payload");
        assert!(json["error"].as_str().is_some_and(|s| !s.is_empty()));
    }

    #[tokio::test]
    async fn analyze_rejects_source1_and_truncated_pbdems2_with_422_json() {
        let app = build_router(&ServerConfig::default());

        // Legacy CS:GO (Source 1) demo
        let mut hl2 = b"HL2DEMO\0".to_vec();
        hl2.extend_from_slice(&[0u8; 32]);
        let res_s1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(hl2))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_s1.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let json_s1: Value = serde_json::from_slice(&read_body_bytes(res_s1).await).unwrap();
        assert!(json_s1["error"].as_str().unwrap().contains("Source 2"));

        // Truncated Source 2 demo
        let res_trunc = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(b"PBDEMS2\0\x01\x02".to_vec()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_trunc.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let json_trunc: Value = serde_json::from_slice(&read_body_bytes(res_trunc).await).unwrap();
        assert!(json_trunc["error"].as_str().is_some_and(|s| !s.is_empty()));
    }

    #[tokio::test]
    async fn analyze_handles_multipart_invalid_and_missing_field() {
        let app = build_router(&ServerConfig::default());
        let boundary = "----cs2testboundary";

        // Invalid bytes inside "demo" field
        let body = multipart_body(boundary, "demo", "bad.dem", b"GARBAGE_BYTES");
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let json: Value = serde_json::from_slice(&read_body_bytes(res).await).unwrap();
        assert!(json["error"].as_str().is_some_and(|s| !s.is_empty()));

        // Wrong field name -> 400 missing "demo" field
        let body_wrong_field = multipart_body(boundary, "file", "bad.dem", b"GARBAGE_BYTES");
        let res_missing = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body_wrong_field))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_missing.status(), StatusCode::BAD_REQUEST);
        let json_missing: Value =
            serde_json::from_slice(&read_body_bytes(res_missing).await).unwrap();
        assert!(json_missing["error"].as_str().unwrap().contains("demo"));
    }

    #[tokio::test]
    async fn analyze_enforces_payload_too_large_413_with_json_error() {
        let config = ServerConfig {
            max_upload_bytes: 64,
            ..ServerConfig::default()
        };
        let app = build_router(&config);

        // Raw upload over limit
        let res_raw = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(vec![b'A'; 128]))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_raw.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let json_raw: Value = serde_json::from_slice(&read_body_bytes(res_raw).await).unwrap();
        assert!(json_raw["error"].as_str().is_some_and(|s| !s.is_empty()));

        // Multipart upload over limit
        let boundary = "----cs2limitboundary";
        let body = multipart_body(boundary, "demo", "huge.dem", &[b'B'; 128]);
        let res_mp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_mp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let json_mp: Value = serde_json::from_slice(&read_body_bytes(res_mp).await).unwrap();
        assert!(json_mp["error"].as_str().is_some_and(|s| !s.is_empty()));
    }

    #[tokio::test]
    async fn root_serves_html_with_title_from_disk_and_embedded_fallback() {
        // 1. Default config (auto-detected web/ directory on disk)
        let disk_app = build_router(&ServerConfig::default());
        let res_disk = disk_app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res_disk.status(), StatusCode::OK);
        let html_disk = String::from_utf8(read_body_bytes(res_disk).await).unwrap();
        assert!(html_disk.contains("<title>"));

        let res_css = disk_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/styles.css")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_css.status(), StatusCode::OK);

        let res_js = disk_app
            .oneshot(
                Request::builder()
                    .uri("/app.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_js.status(), StatusCode::OK);

        // 2. Embedded fallback (when web_dir is None)
        let embedded_app = build_router(&ServerConfig {
            web_dir: None,
            ..ServerConfig::default()
        });
        let res_embedded = embedded_app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res_embedded.status(), StatusCode::OK);
        let html_embedded = String::from_utf8(read_body_bytes(res_embedded).await).unwrap();
        assert!(html_embedded.contains("<title>"));
    }

    #[tokio::test]
    async fn analyze_rejects_empty_uploads_with_400_json() {
        let app = build_router(&ServerConfig::default());

        // Empty raw upload
        let res_raw = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_raw.status(), StatusCode::BAD_REQUEST);
        let json_raw: Value = serde_json::from_slice(&read_body_bytes(res_raw).await).unwrap();
        assert!(json_raw["error"].as_str().unwrap().contains("empty"));

        // Empty multipart "demo" field
        let boundary = "----cs2emptyboundary";
        let body = multipart_body(boundary, "demo", "empty.dem", b"");
        let res_mp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_mp.status(), StatusCode::BAD_REQUEST);
        let json_mp: Value = serde_json::from_slice(&read_body_bytes(res_mp).await).unwrap();
        assert!(json_mp["error"].as_str().unwrap().contains("empty"));
    }

    #[tokio::test]
    async fn sample_supports_gzip_compression() {
        let app = build_router(&ServerConfig::default());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/sample")
                    .header(header::ACCEPT_ENCODING, "gzip")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
    }

    #[tokio::test]
    async fn unknown_api_route_returns_404_json() {
        let app = build_router(&ServerConfig::default());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let json: Value = serde_json::from_slice(&read_body_bytes(response).await).unwrap();
        assert!(json["error"].as_str().is_some_and(|s| !s.is_empty()));
    }
}
