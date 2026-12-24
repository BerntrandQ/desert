//! Fast Axum HTTP backend for the CS2 Demo Analyzer web application.

pub mod error;
pub mod handlers;
pub mod http_client;
pub mod sha256;
pub mod store;
pub mod watcher;

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
pub use crate::store::{MatchStore, MatchSummary, DEFAULT_DATA_DIR, MAX_STORED_MATCHES};
pub use crate::watcher::{
    detect_cs2_demo_dirs, parse_watch_dir_list, resolve_watch_dirs, spawn_server_watcher,
    DEFAULT_WATCH_INTERVAL_SECS,
};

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
    /// Directory for persisted match library files (`None` uses an in-memory store).
    pub data_dir: Option<PathBuf>,
    /// Directories monitored by the built-in CS2 demo auto-watcher.
    pub watch_dirs: Vec<PathBuf>,
    /// Polling interval for the built-in CS2 demo auto-watcher (seconds).
    pub watch_interval_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST.to_string(),
            port: DEFAULT_PORT,
            web_dir: resolve_web_dir(None),
            max_upload_bytes: MAX_UPLOAD_BYTES,
            data_dir: None,
            watch_dirs: Vec::new(),
            watch_interval_secs: DEFAULT_WATCH_INTERVAL_SECS,
        }
    }
}

impl ServerConfig {
    /// Load configuration from `HOST`, `PORT`, `WEB_DIR`, `DATA_DIR`, `WATCH_DIR`,
    /// `AUTO_WATCH`, and `WATCH_INTERVAL_SECS` environment variables.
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

        let data_dir = match std::env::var("DATA_DIR") {
            Ok(v) if !v.trim().is_empty() => Some(PathBuf::from(v.trim())),
            _ => Some(PathBuf::from(DEFAULT_DATA_DIR)),
        };

        let explicit_watch_dirs = std::env::var("WATCH_DIR")
            .ok()
            .map(|v| parse_watch_dir_list(&v))
            .unwrap_or_default();

        let auto_watch = std::env::var("AUTO_WATCH")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));

        let watch_dirs = resolve_watch_dirs(&explicit_watch_dirs, auto_watch);

        let watch_interval_secs = std::env::var("WATCH_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&secs| secs > 0)
            .unwrap_or(DEFAULT_WATCH_INTERVAL_SECS);

        Self {
            host,
            port,
            web_dir,
            max_upload_bytes: MAX_UPLOAD_BYTES,
            data_dir,
            watch_dirs,
            watch_interval_secs,
        }
    }

    /// Load configuration from environment variables and then apply CLI flags
    /// (`--auto-watch`, `--watch <DIR>`, `--host <HOST>`, `--port <PORT>`,
    /// `--interval <SECS>`, `--data-dir <DIR>`, `--help`).
    ///
    /// Returns `Ok(None)` when `--help` was requested.
    pub fn from_env_and_args<I, S>(args: I) -> Result<Option<Self>, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut config = Self::from_env();
        let mut explicit_watch_dirs = Vec::new();
        let mut auto_watch = false;

        let mut iter = args.into_iter();
        while let Some(raw) = iter.next() {
            let arg = raw.as_ref();
            match arg {
                "-h" | "--help" => return Ok(None),
                "--auto-watch" => auto_watch = true,
                "--watch" | "--dir" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| format!("{arg} requires a directory path"))?;
                    explicit_watch_dirs.extend(parse_watch_dir_list(val.as_ref()));
                }
                "--host" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--host requires an address".to_string())?;
                    if !val.as_ref().trim().is_empty() {
                        config.host = val.as_ref().trim().to_string();
                    }
                }
                "--port" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--port requires a port number".to_string())?;
                    config.port = val
                        .as_ref()
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| format!("invalid --port value: {}", val.as_ref()))?;
                }
                "--interval" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--interval requires seconds".to_string())?;
                    let secs = val
                        .as_ref()
                        .trim()
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --interval value: {}", val.as_ref()))?;
                    if secs == 0 {
                        return Err("--interval must be greater than 0".to_string());
                    }
                    config.watch_interval_secs = secs;
                }
                "--data-dir" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--data-dir requires a path".to_string())?;
                    if !val.as_ref().trim().is_empty() {
                        config.data_dir = Some(PathBuf::from(val.as_ref().trim()));
                    }
                }
                other => return Err(format!("unknown argument: {other} (try --help)")),
            }
        }

        if auto_watch || !explicit_watch_dirs.is_empty() {
            let mut merged = config.watch_dirs;
            for dir in resolve_watch_dirs(&explicit_watch_dirs, auto_watch) {
                if !merged.contains(&dir) {
                    merged.push(dir);
                }
            }
            config.watch_dirs = merged;
        }

        Ok(Some(config))
    }

    /// Usage string for `--help`.
    pub fn cli_usage() -> &'static str {
        "Usage: cs2-server [OPTIONS]\n\n\
         Options:\n  \
           --auto-watch          Auto-detect and watch Steam CS2 replays folders\n  \
           --watch <DIR>         Watch a specific demo directory (repeatable)\n  \
           --host <ADDR>         Bind address (default: 0.0.0.0, env: HOST)\n  \
           --port <PORT>         HTTP port (default: 3000, env: PORT)\n  \
           --interval <SECS>     Watcher poll interval in seconds (default: 5)\n  \
           --data-dir <DIR>      Match library storage directory (default: ./.desert-data)\n  \
           -h, --help            Print this help message"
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

/// Construct the configured Axum [`Router`], creating a [`MatchStore`] from `config.data_dir`
/// (or an in-memory store when `config.data_dir` is `None`).
pub fn build_router(config: &ServerConfig) -> Router {
    let store = match &config.data_dir {
        Some(dir) => MatchStore::open(dir).unwrap_or_else(|err| {
            tracing::warn!(
                data_dir = %dir.display(),
                error = %err,
                "failed opening persistent match store; falling back to in-memory store"
            );
            MatchStore::in_memory()
        }),
        None => MatchStore::in_memory(),
    };
    build_router_with_store(config, store)
}

/// Construct the configured Axum [`Router`] using an existing shared [`MatchStore`].
pub fn build_router_with_store(config: &ServerConfig, store: MatchStore) -> Router {
    let watch_dirs = Arc::new(
        config
            .watch_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    );

    let state = AppState {
        max_upload_bytes: config.max_upload_bytes,
        store,
        watch_dirs,
    };

    let analyze_route = Router::new()
        .route("/api/analyze", post(handlers::analyze))
        .layer(DefaultBodyLimit::disable());

    let api_router = Router::new()
        .route("/api/health", get(handlers::health))
        .route("/api/status", get(handlers::health))
        .route("/api/sample", get(handlers::sample))
        .route("/api/matches", get(handlers::list_matches))
        .route("/api/matches/exists/{sha256}", get(handlers::match_exists))
        .route(
            "/api/matches/{id}",
            get(handlers::get_match).delete(handlers::delete_match),
        )
        .route("/api/events", get(handlers::events))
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
            .route("/replay.js", get(handlers::embedded_replay_js))
            .route("/maps/{name}", get(handlers::embedded_map_radar))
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
    use std::time::Duration;
    use tokio::net::TcpListener;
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
    async fn health_and_status_endpoints_return_ok_and_watch_dirs() {
        let config = ServerConfig {
            watch_dirs: vec![PathBuf::from("/tmp/cs2/replays")],
            ..ServerConfig::default()
        };
        let app = build_router(&config);

        for uri in ["/api/health", "/api/status"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK);
            let body = read_body_bytes(response).await;
            let json: Value = serde_json::from_slice(&body).expect("valid health JSON");
            assert_eq!(json["status"], "ok");
            assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(json["autoWatch"], true);
            assert_eq!(json["watchDirs"], serde_json::json!(["/tmp/cs2/replays"]));
        }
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
        let raw_json: Value = serde_json::from_slice(&body).expect("valid JSON");
        assert!(raw_json.get("highlights").is_none());
        assert!(raw_json["matchInfo"].get("tickrate").is_none());
        assert!(raw_json["aimStats"].is_array());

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
    async fn matches_crud_exists_and_analyze_sha256_cache_hit() {
        let store = MatchStore::in_memory();
        let app = build_router_with_store(&ServerConfig::default(), store.clone());

        // Initially empty
        let list_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/matches")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_res.status(), StatusCode::OK);
        let list_json: Value = serde_json::from_slice(&read_body_bytes(list_res).await).unwrap();
        assert_eq!(list_json["matches"].as_array().unwrap().len(), 0);

        // Seed store directly with a realistic MatchAnalysis keyed to fake demo bytes
        let fake_demo = b"SYNTHETIC_DEMO_PAYLOAD_FOR_CACHE_TEST";
        let sha = sha256::sha256_hex(fake_demo);
        let mut analysis = cs2_analytics::analyze_sample_match();
        analysis.match_info.is_sample = false;
        analysis.match_info.filename = "mirage_auto.dem".to_string();

        let (summary, _, inserted) = store.insert(&sha, &analysis, "auto").unwrap();
        assert!(inserted);

        // GET /api/matches returns camelCase summary
        let list_res2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/matches")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_res2.status(), StatusCode::OK);
        let list_json2: Value = serde_json::from_slice(&read_body_bytes(list_res2).await).unwrap();
        let matches = list_json2["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["id"], summary.id);
        assert_eq!(matches[0]["sha256"], sha);
        assert_eq!(matches[0]["filename"], "mirage_auto.dem");
        assert_eq!(matches[0]["mapName"], analysis.match_info.map_name);
        assert_eq!(matches[0]["teamAName"], analysis.match_info.team_a.name);
        assert_eq!(matches[0]["teamAScore"], analysis.match_info.team_a.score);
        assert_eq!(matches[0]["teamBName"], analysis.match_info.team_b.name);
        assert_eq!(matches[0]["teamBScore"], analysis.match_info.team_b.score);
        assert_eq!(matches[0]["totalRounds"], analysis.match_info.total_rounds);
        assert_eq!(matches[0]["source"], "auto");

        // GET /api/matches/exists/{sha256} -> true for stored, false for unknown
        let exists_yes = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/matches/exists/{sha}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exists_yes.status(), StatusCode::OK);
        let exists_yes_json: Value =
            serde_json::from_slice(&read_body_bytes(exists_yes).await).unwrap();
        assert_eq!(exists_yes_json["exists"], true);
        assert_eq!(exists_yes_json["id"], summary.id);

        let exists_no = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/matches/exists/0000000000000000000000000000000000000000000000000000000000000000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exists_no.status(), StatusCode::OK);
        let exists_no_json: Value =
            serde_json::from_slice(&read_body_bytes(exists_no).await).unwrap();
        assert_eq!(exists_no_json["exists"], false);
        assert!(exists_no_json["id"].is_null());

        // POST /api/analyze with matching SHA-256 returns cached MatchAnalysis immediately
        let cached_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/analyze")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .header("x-filename", "mirage_auto.dem")
                    .body(Body::from(fake_demo.to_vec()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cached_res.status(), StatusCode::OK);
        assert_eq!(
            cached_res
                .headers()
                .get("x-match-id")
                .and_then(|v| v.to_str().ok()),
            Some(summary.id.as_str())
        );
        assert_eq!(
            cached_res
                .headers()
                .get("x-cache")
                .and_then(|v| v.to_str().ok()),
            Some("hit")
        );
        let cached_analysis: MatchAnalysis =
            serde_json::from_slice(&read_body_bytes(cached_res).await).unwrap();
        assert_eq!(cached_analysis.match_info.filename, "mirage_auto.dem");

        // GET /api/matches/{id} returns full MatchAnalysis JSON
        let get_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/matches/{}", summary.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_res.status(), StatusCode::OK);
        let fetched: MatchAnalysis =
            serde_json::from_slice(&read_body_bytes(get_res).await).unwrap();
        assert_eq!(fetched.match_info.map_name, analysis.match_info.map_name);

        // DELETE /api/matches/{id} -> 204, then 404 on repeat and GET
        let del_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/matches/{}", summary.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_res.status(), StatusCode::NO_CONTENT);

        let del_again = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/matches/{}", summary.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_again.status(), StatusCode::NOT_FOUND);

        let get_missing = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/matches/{}", summary.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_missing.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn sse_events_endpoint_streams_new_match_summary() {
        let store = MatchStore::in_memory();
        let app = build_router_with_store(&ServerConfig::default(), store.clone());

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/events")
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
        assert!(content_type.contains("text/event-stream"));

        // Publish a new match into the store; the open SSE stream must emit `event: new_match`.
        let sha = sha256::sha256_hex(b"sse-live-demo");
        let mut analysis = cs2_analytics::analyze_sample_match();
        analysis.match_info.is_sample = false;
        analysis.match_info.filename = "live_sse.dem".to_string();
        let (summary, _, _) = store.insert(&sha, &analysis, "auto").unwrap();

        let mut body = response.into_body();
        let mut received = String::new();
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(frame_res) = body.frame().await {
                if let Ok(frame) = frame_res {
                    if let Ok(data) = frame.into_data() {
                        received.push_str(&String::from_utf8_lossy(&data));
                        if received.contains("\n\n") || received.contains("\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
        })
        .await
        .expect("received SSE event within timeout");

        assert!(
            received.contains("event: new_match"),
            "unexpected SSE payload: {received}"
        );
        let data_line = received
            .lines()
            .find_map(|line| line.strip_prefix("data:"))
            .expect("SSE data line")
            .trim();
        let parsed: MatchSummary =
            serde_json::from_str(data_line).expect("valid MatchSummary JSON in SSE");
        assert_eq!(parsed.id, summary.id);
        assert_eq!(parsed.filename, "live_sse.dem");
        assert_eq!(parsed.source, "auto");
    }

    #[tokio::test]
    async fn http_client_talks_to_live_server_exists_and_cached_analyze() {
        let store = MatchStore::in_memory();
        let app = build_router_with_store(&ServerConfig::default(), store.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_url = format!("http://{addr}");
        let raw_bytes = b"CLIENT_E2E_DEMO_BYTES";
        let sha = sha256::sha256_hex(raw_bytes);

        let before = http_client::check_exists(&base_url, &sha).await.unwrap();
        assert!(!before.exists);
        assert!(before.id.is_none());

        let mut analysis = cs2_analytics::analyze_sample_match();
        analysis.match_info.is_sample = false;
        analysis.match_info.filename = "e2e.dem".to_string();
        let (summary, _, _) = store.insert(&sha, &analysis, "auto").unwrap();

        let after = http_client::check_exists(&base_url, &sha).await.unwrap();
        assert!(after.exists);
        assert_eq!(after.id.as_deref(), Some(summary.id.as_str()));

        let uploaded = http_client::upload_demo(&base_url, "e2e.dem", raw_bytes)
            .await
            .unwrap();
        assert!(uploaded.cached);
        assert_eq!(uploaded.match_id.as_deref(), Some(summary.id.as_str()));
        assert_eq!(uploaded.map_name, analysis.match_info.map_name);

        server.abort();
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
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/app.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_js.status(), StatusCode::OK);

        let res_replay = disk_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/replay.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_replay.status(), StatusCode::OK);

        let res_map_disk = disk_app
            .oneshot(
                Request::builder()
                    .uri("/maps/de_mirage.webp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_map_disk.status(), StatusCode::OK);
        let map_disk_bytes = read_body_bytes(res_map_disk).await;
        assert!(map_disk_bytes.starts_with(b"RIFF"));

        // 2. Embedded fallback (when web_dir is None)
        let embedded_app = build_router(&ServerConfig {
            web_dir: None,
            ..ServerConfig::default()
        });
        let res_embedded = embedded_app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res_embedded.status(), StatusCode::OK);
        let html_embedded = String::from_utf8(read_body_bytes(res_embedded).await).unwrap();
        assert!(html_embedded.contains("<title>"));

        let res_embedded_replay = embedded_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/replay.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_embedded_replay.status(), StatusCode::OK);
        let replay_body = String::from_utf8(read_body_bytes(res_embedded_replay).await).unwrap();
        assert!(replay_body.contains("DesertReplay"));

        let res_map_emb = embedded_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/maps/de_mirage.webp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_map_emb.status(), StatusCode::OK);
        assert_eq!(
            res_map_emb.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/webp"
        );
        let map_emb_bytes = read_body_bytes(res_map_emb).await;
        assert!(map_emb_bytes.starts_with(b"RIFF"));

        let res_cache_emb = embedded_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/maps/de_cache.webp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_cache_emb.status(), StatusCode::OK);
        assert_eq!(
            res_cache_emb.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/webp"
        );
        assert!(read_body_bytes(res_cache_emb).await.starts_with(b"RIFF"));

        let res_map_404 = embedded_app
            .oneshot(
                Request::builder()
                    .uri("/maps/de_nonexistent.webp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_map_404.status(), StatusCode::NOT_FOUND);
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
