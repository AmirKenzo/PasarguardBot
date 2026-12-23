use pgb_core::i18n::fa;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use parking_lot::Mutex;
use serde_json::Value;

use super::init_data::{parse_init_data, py_int, validate_webapp_data};
use super::session::{self};
use crate::error::{Unhandled, internal_error_response};
use crate::json;
use crate::state::ApiState;

pub const GENERIC_ERROR: &str = "internal_error";
pub const SESSION_INVALID: &str = "session_invalid";

pub const AUTH_HEADER_PREFIXES: [&str; 2] = ["/api/webapp", "/api/panel"];
const SESSION_CODE_PREFIX: &str = "/api/webapp";

#[derive(Default)]
pub struct RequestAuth {
    active: bool,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    invalid: AtomicBool,
    verified: Mutex<HashSet<String>>,
}

impl RequestAuth {
    fn from_headers(headers: &HeaderMap) -> Self {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let session =
            header("x-session-token").or_else(|| extract_bearer(header("authorization").as_deref()));
        Self {
            active: true,
            session_token: session,
            init_data: header("x-telegram-init-data"),
            ..Self::default()
        }
    }

    pub fn merge(
        &self,
        init_data: Option<&str>,
        session_token: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let session = self
            .session_token
            .clone()
            .or_else(|| session_token.filter(|v| !v.is_empty()).map(str::to_string));
        let init = self
            .init_data
            .clone()
            .or_else(|| init_data.filter(|v| !v.is_empty()).map(str::to_string));
        (session, init)
    }

    pub fn mark_session_invalid(&self) {
        if self.active {
            self.invalid.store(true, Ordering::Relaxed);
        }
    }

    pub fn mark_session_verified(&self, token: &str) {
        if self.active {
            self.verified.lock().insert(token.to_string());
        }
    }
}

fn extract_bearer(authorization: Option<&str>) -> Option<String> {
    let authorization = authorization?;
    let (scheme, value) = authorization.split_once(' ').unwrap_or((authorization, ""));
    let value = value.trim();
    if !scheme.eq_ignore_ascii_case("bearer") || value.is_empty() {
        return None;
    }
    Some(value.to_string())
}

pub async fn header_auth_middleware(mut request: Request, next: Next) -> Response {
    let path = crate::routing::decoded_path(request.uri().path());
    if !AUTH_HEADER_PREFIXES.iter().any(|prefix| path.starts_with(prefix)) {
        return next.run(request).await;
    }
    let auth = Arc::new(RequestAuth::from_headers(request.headers()));
    request.extensions_mut().insert(Arc::clone(&auth));
    let response = next.run(request).await;
    if response.extensions().get::<Unhandled>().is_some() {
        return response;
    }
    let mut response = if auth.invalid.load(Ordering::Relaxed) && path.starts_with(SESSION_CODE_PREFIX) {
        tag_session_invalid(response).await
    } else {
        response
    };
    if let Some(session) = &auth.session_token
        && auth.verified.lock().contains(session)
        && let Some(renewed) = session::maybe_renew_session_token(session)
        && let Ok(value) = HeaderValue::from_str(&renewed)
    {
        response.headers_mut().insert("x-session-token", value);
    }
    response
}

fn is_falsy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => !flag,
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::Object(map)) => map.is_empty(),
    }
}

async fn tag_session_invalid(response: Response) -> Response {
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !is_json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let mut bytes = match to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes.to_vec(),
        Err(err) => return internal_error_response(&anyhow::anyhow!(err)),
    };
    if let Ok(Value::Object(mut payload)) = json::loads(&bytes)
        && payload.get("ok") == Some(&Value::Bool(false))
        && is_falsy(payload.get("error_code"))
    {
        payload.insert("error_code".into(), Value::String(SESSION_INVALID.into()));
        match json::to_python_bytes(&payload) {
            Ok(encoded) => bytes = encoded,
            Err(err) => return internal_error_response(&err.into()),
        }
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    Response::from_parts(parts, Body::from(bytes)).into_response()
}

#[derive(Debug)]
pub enum AuthError {
    Banned,
    SessionInvalid(String),
    Invalid(String),
    Internal(anyhow::Error),
}

impl AuthError {
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Banned => Some(fa("api_auth.account_banned")),
            Self::SessionInvalid(message) | Self::Invalid(message) => Some(message),
            Self::Internal(_) => None,
        }
    }

    pub fn user_message(&self) -> &str {
        self.message().unwrap_or(GENERIC_ERROR)
    }
}

impl From<anyhow::Error> for AuthError {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err)
    }
}

impl From<sqlx::Error> for AuthError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

pub async fn ensure_not_banned(state: &ApiState, user_id: i64) -> Result<(), AuthError> {
    let status = pgb_domain::repo::user::get_user_status(&state.app.db, user_id).await?;
    if status.as_deref() == Some("ban") {
        return Err(AuthError::Banned);
    }
    Ok(())
}

fn session_rejected(auth: &RequestAuth, message: &str) -> AuthError {
    auth.mark_session_invalid();
    AuthError::SessionInvalid(message.to_string())
}

pub fn init_data_user_id(user_json: Option<&str>) -> Result<Option<i64>, AuthError> {
    let Some(user_json) = user_json else {
        return Err(AuthError::Internal(anyhow::anyhow!(
            "init data has no user field"
        )));
    };
    let user = json::loads_str(user_json).map_err(|err| match err {
        json::JsonError::Decode { .. } => AuthError::Invalid(err.to_string()),
        other => AuthError::Internal(other.into()),
    })?;
    let Value::Object(user) = user else {
        return Err(AuthError::Internal(anyhow::anyhow!(
            "init data user is not an object"
        )));
    };
    match user.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(id) => Ok(Some(id)),
            None => number
                .as_f64()
                .filter(|float| float.is_finite())
                .map(|float| Some(float.trunc() as i64))
                .ok_or_else(|| AuthError::Internal(anyhow::anyhow!("invalid user id"))),
        },
        Some(Value::Bool(flag)) => Ok(Some(i64::from(*flag))),
        Some(Value::String(text)) => py_int(text)
            .map(Some)
            .ok_or_else(|| AuthError::Invalid(format!("invalid literal for int() with base 10: '{text}'"))),
        Some(_) => Err(AuthError::Internal(anyhow::anyhow!("invalid user id"))),
    }
}

pub async fn authenticate_user(
    state: &ApiState,
    auth: &RequestAuth,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> Result<Option<i64>, AuthError> {
    let (session_token, init_data) = auth.merge(init_data, session_token);

    if let Some(init_data) = init_data {
        let params = parse_init_data(&init_data);
        let bot_token = state.app.config.bot_token.expose();
        if let Err(message) = validate_webapp_data(&params, bot_token)? {
            return Err(AuthError::Invalid(message.to_string()));
        }
        let user_id = init_data_user_id(params.get("user").map(String::as_str))?;
        if let Some(user_id) = user_id {
            ensure_not_banned(state, user_id).await?;
        }
        return Ok(user_id);
    }

    if let Some(token) = session_token {
        let store = state.auth();
        store.prune();
        if store.is_revoked(&token) {
            return Err(session_rejected(auth, fa("errors.session_expired")));
        }
        let payload = match session::parse_session_token(&token)? {
            Ok(payload) => payload,
            Err(message) => return Err(session_rejected(auth, message)),
        };
        let current = pgb_domain::repo::user::get_session_version(&state.app.db, payload.uid).await?;
        if payload.ver != current {
            return Err(session_rejected(auth, fa("api_auth.session_outdated")));
        }
        ensure_not_banned(state, payload.uid).await?;
        auth.mark_session_verified(&token);
        return Ok(Some(payload.uid));
    }

    Err(session_rejected(auth, fa("api_auth.credentials_incomplete")))
}
