use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Serialize;

use crate::error::internal_error_response;
use crate::json;

pub trait Failure: Sized {
    fn failure(error: impl Into<String>) -> Self;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Json<T>(pub T);

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        match json::to_model_bytes(&self.0) {
            Ok(bytes) => Reply::bytes(bytes).media_type("application/json").into_response(),
            Err(err) => internal_error_response(&err.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Reply {
    status: u16,
    body: Bytes,
    media_type: Option<String>,
    headers: Vec<(HeaderName, HeaderValue)>,
    serialize_error: bool,
}

impl Reply {
    pub fn bytes(body: impl Into<Bytes>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            media_type: None,
            headers: Vec::new(),
            serialize_error: false,
        }
    }

    pub fn empty() -> Self {
        Self::bytes(Bytes::new())
    }

    pub fn json<T: Serialize + ?Sized>(content: &T) -> Self {
        match json::to_python_bytes(content) {
            Ok(bytes) => Self::bytes(bytes).media_type("application/json"),
            Err(_) => Self {
                serialize_error: true,
                ..Self::empty()
            },
        }
    }

    pub fn html(content: impl Into<String>) -> Self {
        Self::bytes(content.into()).media_type("text/html")
    }

    pub fn text(content: impl Into<String>) -> Self {
        Self::bytes(content.into()).media_type("text/plain")
    }

    pub fn status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn media_type(mut self, media_type: &str) -> Self {
        self.media_type = Some(media_type.to_string());
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            self.headers.push((name, value));
        }
        self
    }
}

pub(crate) fn content_type_value(media_type: &str) -> String {
    if media_type.starts_with("text/") && !media_type.to_ascii_lowercase().contains("charset=") {
        format!("{media_type}; charset=utf-8")
    } else {
        media_type.to_string()
    }
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        if self.serialize_error {
            return internal_error_response(&anyhow::anyhow!("response is not JSON serializable"));
        }
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        let has_type = self.headers.iter().any(|(name, _)| name == header::CONTENT_TYPE);
        let has_length = self
            .headers
            .iter()
            .any(|(name, _)| name == header::CONTENT_LENGTH);
        let mut builder = Response::builder().status(status);
        for (name, value) in &self.headers {
            builder = builder.header(name, value);
        }
        let sized = !(self.status < 200 || matches!(self.status, 204 | 304));
        if sized && !has_length {
            builder = builder.header(header::CONTENT_LENGTH, self.body.len());
        }
        if let Some(media_type) = &self.media_type
            && !has_type
        {
            builder = builder.header(header::CONTENT_TYPE, content_type_value(media_type));
        }
        builder
            .body(Body::from(self.body))
            .unwrap_or_else(|err| internal_error_response(&err.into()))
    }
}
