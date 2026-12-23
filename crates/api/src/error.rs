use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::response::Reply;
use crate::validate::ErrorItem;

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone, Copy)]
pub(crate) struct Unhandled;

#[derive(Debug)]
pub enum ApiError {
    Http(HttpError),
    Validation(Vec<ErrorItem>),
    Internal(anyhow::Error),
}

impl ApiError {
    pub fn internal(err: impl Into<anyhow::Error>) -> Self {
        Self::Internal(err.into())
    }
}

impl From<HttpError> for ApiError {
    fn from(err: HttpError) -> Self {
        Self::Http(err)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Http(err) => err.into_response(),
            Self::Validation(errors) => Reply::json(&json!({ "detail": errors }))
                .status(422)
                .into_response(),
            Self::Internal(err) => internal_error_response(&err),
        }
    }
}

pub fn internal_error_response(err: &anyhow::Error) -> Response {
    tracing::error!("[API] unhandled error: {err:#}");
    let mut response = (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        "Internal Server Error",
    )
        .into_response();
    response.extensions_mut().insert(Unhandled);
    response
}

#[derive(Debug, Clone)]
pub struct HttpError {
    pub status: u16,
    pub detail: Value,
    pub headers: Vec<(HeaderName, HeaderValue)>,
}

impl HttpError {
    pub fn new(status: u16, detail: impl Into<Value>) -> Self {
        Self {
            status,
            detail: detail.into(),
            headers: Vec::new(),
        }
    }

    pub fn status(status: u16) -> Self {
        Self::new(status, reason_phrase(status))
    }

    pub fn header(mut self, name: &'static str, value: &str) -> Self {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.headers.push((HeaderName::from_static(name), value));
        }
        self
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let reply = if body_allowed(self.status) {
            Reply::json(&json!({ "detail": self.detail }))
        } else {
            Reply::empty()
        };
        let mut response = reply.status(self.status).into_response();
        let headers: &mut HeaderMap = response.headers_mut();
        for (name, value) in self.headers {
            headers.insert(name, value);
        }
        response
    }
}

pub(crate) fn body_allowed(status: u16) -> bool {
    !(status < 200 || matches!(status, 204 | 205 | 304))
}

pub fn reason_phrase(status: u16) -> &'static str {
    match status {
        413 => "Content Too Large",
        416 => "Range Not Satisfiable",
        422 => "Unprocessable Content",
        other => StatusCode::from_u16(other)
            .ok()
            .and_then(|code| code.canonical_reason())
            .unwrap_or(""),
    }
}
