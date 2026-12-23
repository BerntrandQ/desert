//! Lightweight HTTP/1.1 client used by `desert-watch` to talk to `cs2-server`.
//!
//! Uses pure-Rust `tokio::net::TcpStream` + `httparse` for `http://` targets (zero extra
//! crate bloat) and falls back cleanly to system `curl` for `https://` deployments.

use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

use crate::handlers::sanitize_filename;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(300);
const WRITE_CHUNK_BYTES: usize = 64 * 1024;

/// Response from `GET /api/matches/exists/{sha256}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExistsResponse {
    pub exists: bool,
    pub id: Option<String>,
}

/// Summary returned to `desert-watch` after a successful `POST /api/analyze` upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResponse {
    pub match_id: Option<String>,
    pub map_name: String,
    pub team_a_name: String,
    pub team_a_score: u32,
    pub team_b_name: String,
    pub team_b_score: u32,
    pub total_rounds: u32,
    pub cached: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartialMatchAnalysis {
    match_info: PartialMatchInfo,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartialMatchInfo {
    map_name: String,
    total_rounds: u32,
    team_a: PartialTeamSummary,
    team_b: PartialTeamSummary,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartialTeamSummary {
    name: String,
    score: u32,
}

#[derive(Debug, Deserialize)]
struct ErrorPayload {
    error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub base_path: String,
}

impl ParsedUrl {
    /// Parse an HTTP(S) base URL such as `http://127.0.0.1:3000` or `https://desert.example.com/app`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim().trim_end_matches('/');
        let (https, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
            (false, r)
        } else if let Some(r) = trimmed.strip_prefix("https://") {
            (true, r)
        } else {
            return Err(format!(
                "Invalid server URL '{raw}': must start with http:// or https://"
            ));
        };

        let (authority, base_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/').to_string()),
            None => (rest, String::new()),
        };

        if authority.is_empty() {
            return Err(format!("Invalid server URL '{raw}': missing host"));
        }

        let default_port = if https { 443 } else { 80 };
        let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
            let end_bracket = after_bracket
                .find(']')
                .ok_or_else(|| format!("Invalid IPv6 host in URL '{raw}'"))?;
            let host = &after_bracket[..end_bracket];
            let port_part = &after_bracket[end_bracket + 1..];
            let port = if port_part.is_empty() {
                default_port
            } else if let Some(p) = port_part.strip_prefix(':') {
                p.parse::<u16>()
                    .map_err(|_| format!("Invalid port in URL '{raw}'"))?
            } else {
                return Err(format!("Invalid authority in URL '{raw}'"));
            };
            (host.to_string(), port)
        } else if let Some((h, p)) = authority.rsplit_once(':') {
            let port = p
                .parse::<u16>()
                .map_err(|_| format!("Invalid port in URL '{raw}'"))?;
            (h.to_string(), port)
        } else {
            (authority.to_string(), default_port)
        };

        if host.is_empty() {
            return Err(format!("Invalid server URL '{raw}': empty host"));
        }

        Ok(Self {
            https,
            host,
            port,
            base_path,
        })
    }

    fn host_header(&self) -> String {
        let is_default = (!self.https && self.port == 80) || (self.https && self.port == 443);
        let formatted_host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if is_default {
            formatted_host
        } else {
            format!("{formatted_host}:{}", self.port)
        }
    }

    fn connect_addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn full_url(&self, api_path: &str) -> String {
        let scheme = if self.https { "https" } else { "http" };
        format!("{scheme}://{}{}{api_path}", self.host_header(), self.base_path)
    }

    fn request_target(&self, api_path: &str) -> String {
        format!("{}{api_path}", self.base_path)
    }
}

struct RawHttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RawHttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Query `GET /api/matches/exists/{sha256}` to skip uploading demos already stored on the server.
pub async fn check_exists(server_url: &str, sha256: &str) -> Result<ExistsResponse, String> {
    let parsed = ParsedUrl::parse(server_url)?;
    let api_path = format!("/api/matches/exists/{sha256}");

    let resp = if parsed.https {
        curl_request(&parsed.full_url(&api_path), "GET", &[], None).await?
    } else {
        http1_request(&parsed, "GET", &api_path, &[], &[]).await?
    };

    if resp.status != 200 {
        return Err(format_error_response(resp.status, &resp.body));
    }

    serde_json::from_slice::<ExistsResponse>(&resp.body)
        .map_err(|e| format!("Invalid JSON from /api/matches/exists: {e}"))
}

/// Upload raw `.dem` bytes to `POST /api/analyze` with `X-Filename` and `X-Source: auto`.
pub async fn upload_demo(
    server_url: &str,
    filename: &str,
    demo_bytes: &[u8],
) -> Result<UploadResponse, String> {
    let parsed = ParsedUrl::parse(server_url)?;
    let safe_name = sanitize_filename(filename);
    let headers = [
        ("Content-Type", "application/octet-stream"),
        ("X-Filename", safe_name.as_str()),
        ("X-Source", "auto"),
    ];

    let resp = if parsed.https {
        curl_request(
            &parsed.full_url("/api/analyze"),
            "POST",
            &headers,
            Some(demo_bytes),
        )
        .await?
    } else {
        http1_request(&parsed, "POST", "/api/analyze", &headers, demo_bytes).await?
    };

    if resp.status != 200 {
        return Err(format_error_response(resp.status, &resp.body));
    }

    let match_id = resp.header("x-match-id").map(ToString::to_string);
    let cached = resp
        .header("x-cache")
        .is_some_and(|v| v.eq_ignore_ascii_case("hit"));

    let analysis: PartialMatchAnalysis = serde_json::from_slice(&resp.body)
        .map_err(|e| format!("Invalid MatchAnalysis JSON from /api/analyze: {e}"))?;

    Ok(UploadResponse {
        match_id,
        map_name: analysis.match_info.map_name,
        team_a_name: analysis.match_info.team_a.name,
        team_a_score: analysis.match_info.team_a.score,
        team_b_name: analysis.match_info.team_b.name,
        team_b_score: analysis.match_info.team_b.score,
        total_rounds: analysis.match_info.total_rounds,
        cached,
    })
}

fn format_error_response(status: u16, body: &[u8]) -> String {
    if let Ok(parsed) = serde_json::from_slice::<ErrorPayload>(body) {
        return format!("HTTP {status}: {}", parsed.error);
    }
    let snippet = String::from_utf8_lossy(body);
    let trimmed = snippet.trim();
    if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {}", &trimmed[..trimmed.len().min(200)])
    }
}

async fn http1_request(
    url: &ParsedUrl,
    method: &str,
    api_path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<RawHttpResponse, String> {
    let addr = url.connect_addr();
    let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("Timed out connecting to {addr}"))?
        .map_err(|e| format!("Failed connecting to {addr}: {e}"))?;

    let target = url.request_target(api_path);
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: desert-watch/{}\r\nAccept: application/json\r\nConnection: close\r\n",
        url.host_header(),
        env!("CARGO_PKG_VERSION")
    );
    for (name, value) in extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() || method == "POST" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");

    tokio::time::timeout(IO_TIMEOUT, async {
        stream
            .write_all(head.as_bytes())
            .await
            .map_err(|e| format!("Failed writing HTTP request headers: {e}"))?;

        for chunk in body.chunks(WRITE_CHUNK_BYTES) {
            stream
                .write_all(chunk)
                .await
                .map_err(|e| format!("Failed uploading request body: {e}"))?;
        }
        stream
            .flush()
            .await
            .map_err(|e| format!("Failed flushing HTTP request: {e}"))?;

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .map_err(|e| format!("Failed reading HTTP response: {e}"))?;

        parse_http_response(&raw)
    })
    .await
    .map_err(|_| format!("HTTP request to {addr}{target} timed out"))?
}

fn parse_http_response(raw: &[u8]) -> Result<RawHttpResponse, String> {
    let mut headers_buf = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Response::new(&mut headers_buf);

    let body_offset = match parsed
        .parse(raw)
        .map_err(|e| format!("Malformed HTTP response: {e}"))?
    {
        httparse::Status::Complete(offset) => offset,
        httparse::Status::Partial => {
            return Err("Incomplete HTTP response headers from server".to_string());
        }
    };

    let status = parsed
        .code
        .ok_or_else(|| "Missing HTTP status code in response".to_string())?;

    let mut headers = Vec::with_capacity(parsed.headers.len());
    let mut is_chunked = false;
    for h in parsed.headers.iter() {
        let value = String::from_utf8_lossy(h.value).trim().to_string();
        if h.name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            is_chunked = true;
        }
        headers.push((h.name.to_string(), value));
    }

    let raw_body = &raw[body_offset..];
    let body = if is_chunked {
        decode_chunked_body(raw_body)?
    } else {
        raw_body.to_vec()
    };

    Ok(RawHttpResponse {
        status,
        headers,
        body,
    })
}

fn decode_chunked_body(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(crlf) = find_crlf(input) else {
            return Err("Malformed chunked HTTP response: missing chunk size CRLF".to_string());
        };
        let size_line = std::str::from_utf8(&input[..crlf])
            .map_err(|_| "Invalid UTF-8 in chunk size line".to_string())?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("Invalid chunk length '{size_hex}'"))?;

        input = &input[crlf + 2..];
        if chunk_len == 0 {
            break;
        }
        if input.len() < chunk_len + 2 {
            return Err("Truncated chunked HTTP response body".to_string());
        }
        out.extend_from_slice(&input[..chunk_len]);
        input = &input[chunk_len + 2..];
    }
    Ok(out)
}

fn find_crlf(bytes: &[u8]) -> Option<usize> {
    bytes.windows(2).position(|w| w == b"\r\n")
}

async fn curl_request(
    url: &str,
    method: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<RawHttpResponse, String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("--http1.1")
        .arg("--max-time")
        .arg(IO_TIMEOUT.as_secs().to_string())
        .arg("-i")
        .arg("-X")
        .arg(method);

    for (k, v) in extra_headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }

    if body.is_some() {
        cmd.arg("--data-binary").arg("@-");
        cmd.stdin(std::process::Stdio::piped());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    cmd.arg(url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "HTTPS upload requires `curl` in PATH (failed to launch curl: {e}); for local servers use http://"
        )
    })?;

    if let Some(payload) = body {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(payload)
                .await
                .map_err(|e| format!("Failed piping demo bytes to curl: {e}"))?;
        }
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("curl process failed: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("HTTPS request via curl failed: {}", stderr.trim()));
    }

    // Skip any 100-Continue interim response block if present.
    let mut slice = output.stdout.as_slice();
    while slice.starts_with(b"HTTP/1.1 100") || slice.starts_with(b"HTTP/1.0 100") {
        if let Some(pos) = slice.windows(4).position(|w| w == b"\r\n\r\n") {
            slice = &slice[pos + 4..];
        } else {
            break;
        }
    }

    parse_http_response(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_https_and_ipv6_urls() {
        let u1 = ParsedUrl::parse("http://127.0.0.1:3000/").unwrap();
        assert!(!u1.https);
        assert_eq!(u1.host, "127.0.0.1");
        assert_eq!(u1.port, 3000);
        assert_eq!(u1.base_path, "");

        let u2 = ParsedUrl::parse("https://desert.gg/api-proxy/").unwrap();
        assert!(u2.https);
        assert_eq!(u2.host, "desert.gg");
        assert_eq!(u2.port, 443);
        assert_eq!(u2.base_path, "/api-proxy");
        assert_eq!(u2.host_header(), "desert.gg");

        let u3 = ParsedUrl::parse("http://[::1]:8080").unwrap();
        assert_eq!(u3.host, "::1");
        assert_eq!(u3.port, 8080);
        assert_eq!(u3.connect_addr(), "[::1]:8080");
    }

    #[test]
    fn decodes_chunked_http_responses() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-Match-Id: abc123\r\n\r\n7\r\n{\"ok\": \r\n5\r\ntrue}\r\n0\r\n\r\n";
        let resp = parse_http_response(raw).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.header("x-match-id"), Some("abc123"));
        assert_eq!(resp.body, br#"{"ok": true}"#);
    }
}
