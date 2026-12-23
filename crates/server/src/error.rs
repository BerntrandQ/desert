//! Structured JSON API error responses and parser error status mapping.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use cs2_parser::ParseError;
use serde::Serialize;

/// JSON error payload returned by all failing API routes.
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Typed HTTP error returned by server handlers.
#[derive(Debug)]
pub enum ApiError {
    BadRequest(String),
    NotFound(String),
    PayloadTooLarge { max_bytes: usize },
    UnprocessableEntity(String),
    Internal(String),
}

impl ApiError {
    fn status_and_message(self) -> (StatusCode, String) {
        match self {
            ApiError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
            ApiError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            ApiError::PayloadTooLarge { max_bytes } => {
                let max_mib = max_bytes as f64 / (1024.0 * 1024.0);
                let limit_label = if max_bytes >= 1024 * 1024 {
                    format!("{max_mib:.0} MiB")
                } else {
                    format!("{max_bytes} bytes")
                };
                (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("Uploaded demo exceeds the maximum size limit of {limit_label}."),
                )
            }
            ApiError::UnprocessableEntity(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
            ApiError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, error) = self.status_and_message();
        (
            status,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(ErrorResponse { error }),
        )
            .into_response()
    }
}

impl From<ParseError> for ApiError {
    fn from(err: ParseError) -> Self {
        match err {
            ParseError::EmptyFile | ParseError::InvalidHeader => {
                ApiError::BadRequest(err.to_string())
            }
            ParseError::Source1DemoUnsupported
            | ParseError::CorruptDemo(_)
            | ParseError::NoCompetitiveRounds => ApiError::UnprocessableEntity(err.to_string()),
        }
    }
}
