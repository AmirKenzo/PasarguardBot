use serde::Serialize;

use super::common::{ServiceStatus, UserProfile, WebAppAuthRequest};
use crate::validate::Validate;

#[derive(Debug, Clone, Validate)]
pub struct PhoneLoginStartRequest {
    pub phone: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PhoneLoginVerifyRequest {
    pub phone: String,
    pub code: String,
}

#[derive(Debug, Clone, Validate)]
pub struct LogoutRequest {
    pub session_token: String,
}

#[derive(Debug, Clone, Validate)]
pub struct ApiKeyLoginRequest {
    pub api_key: String,
}

#[derive(Debug, Clone, Validate)]
pub struct ApiKeyGenerateRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ApiKeyGenerateResponse {
    pub ok: bool,
    pub api_key: Option<String>,
    pub created_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppInfoResponse {
    pub ok: bool,
    pub user: Option<UserProfile>,
    pub services: Option<Vec<ServiceStatus>>,
    pub error: Option<String>,
    pub error_code: Option<String>,
    pub session_token: Option<String>,
    #[model(default = "none")]
    pub api_key_login_mode: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppChangeResponse {
    pub ok: bool,
    pub subscription_url: Option<String>,
    pub error: Option<String>,
    pub bot_url: Option<String>,
}
