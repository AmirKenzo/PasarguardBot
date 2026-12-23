use serde::Serialize;
use serde_json::Value;

use crate::validate::{Cx, Validate, parse_int_text};

fn int_cast_input(value: &Value, cx: &mut Cx) -> Option<Value> {
    let cast = match value {
        Value::Null => return Some(Value::Null),
        Value::Bool(flag) => Value::from(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(int) => Value::from(int),
            None => {
                let float = number.as_f64().unwrap_or(f64::NAN);
                if !float.is_finite() {
                    cx.error(
                        "value_error",
                        "Value error, cannot convert float to integer",
                        value,
                        None,
                    );
                    return None;
                }
                Value::from(float.trunc() as i64)
            }
        },
        Value::String(text) => match parse_int_text(text) {
            Ok(int) => Value::from(int),
            Err(_) => {
                cx.error(
                    "value_error",
                    format!("Value error, invalid literal for int() with base 10: {text:?}"),
                    value,
                    None,
                );
                return None;
            }
        },
        other => {
            cx.error(
                "value_error",
                "Value error, int() argument must be a string or a real number",
                other,
                None,
            );
            return None;
        }
    };
    Some(cast)
}

pub fn cast_int(value: &Value, cx: &mut Cx) -> Option<i64> {
    let cast = int_cast_input(value, cx)?;
    i64::validate(&cast, cx)
}

pub fn cast_opt_int(value: &Value, cx: &mut Cx) -> Option<Option<i64>> {
    let cast = int_cast_input(value, cx)?;
    Option::<i64>::validate(&cast, cx)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrOrInt {
    Str(String),
    Int(i64),
}

impl StrOrInt {
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Str(text) => !text.is_empty(),
            Self::Int(value) => *value != 0,
        }
    }
}

impl std::fmt::Display for StrOrInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Str(text) => f.write_str(text),
            Self::Int(value) => write!(f, "{value}"),
        }
    }
}

impl Validate for StrOrInt {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        match value {
            Value::String(text) => Some(Self::Str(text.clone())),
            other => i64::validate(other, cx).map(Self::Int),
        }
    }
}

#[derive(Debug, Clone, Validate)]
pub struct UserNotificationEnable {
    #[field(default = true)]
    pub create: bool,
    #[field(default = true)]
    pub modify: bool,
    #[field(default = true)]
    pub delete: bool,
    #[field(default = true)]
    pub status_change: bool,
    #[field(default = true)]
    pub reset_data_usage: bool,
    #[field(default = true)]
    pub data_reset_by_next: bool,
    #[field(default = true)]
    pub subscription_revoked: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct AdminContactInfo {
    #[field(default)]
    pub id: Option<i64>,
    pub username: String,
    #[field(default)]
    pub telegram_id: Option<i64>,
    #[field(default)]
    pub discord_webhook: Option<String>,
    #[field(default)]
    pub sub_domain: Option<String>,
    #[field(default)]
    pub profile_title: Option<String>,
    #[field(default)]
    pub support_url: Option<String>,
    #[field(default)]
    pub notification_enable: Option<UserNotificationEnable>,
}

#[derive(Debug, Clone, Validate)]
pub struct AdminRoleData {
    #[field(default)]
    pub id: Option<i64>,
    #[field(default)]
    pub name: String,
    #[field(default)]
    pub is_owner: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct AdminDetails {
    #[field(flatten)]
    pub contact: AdminContactInfo,
    #[field(default)]
    pub total_users: i64,
    #[field(default, with = cast_int)]
    pub used_traffic: i64,
    #[field(default)]
    pub data_limit: Option<i64>,
    #[field(default = "active")]
    pub status: String,
    #[field(default)]
    pub sub_template: Option<String>,
    #[field(default, with = cast_opt_int)]
    pub lifetime_used_traffic: Option<i64>,
    #[field(default)]
    pub note: Option<String>,
    #[field(default)]
    pub role: Option<AdminRoleData>,
    #[field(default)]
    pub is_disabled: Option<bool>,
    #[field(default)]
    pub is_limited: Option<bool>,
    #[field(default)]
    pub is_sudo: Option<bool>,
}

#[derive(Debug, Clone, Validate)]
pub struct NextPlanModel {
    #[field(default)]
    pub user_template_id: Option<i64>,
    #[field(default)]
    pub data_limit: Option<i64>,
    #[field(default)]
    pub expire: Option<i64>,
    #[field(default)]
    pub add_remaining_traffic: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct VmessSettings {
    #[field(default)]
    pub id: String,
}

#[derive(Debug, Clone, Validate)]
pub struct VlessSettings {
    #[field(default)]
    pub id: String,
    #[field(default)]
    pub flow: String,
}

#[derive(Debug, Clone, Validate)]
pub struct TrojanSettings {
    #[field(default)]
    pub password: String,
}

#[derive(Debug, Clone, Validate)]
pub struct ShadowsocksSettings {
    #[field(default)]
    pub password: String,
    #[field(default = "chacha20-ietf-poly1305")]
    pub method: String,
}

#[derive(Debug, Clone, Validate)]
pub struct WireGuardSettings {
    #[field(default)]
    pub private_key: Option<String>,
    #[field(default)]
    pub public_key: Option<String>,
    #[field(default)]
    pub peer_ips: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct HysteriaSettings {
    #[field(default)]
    pub auth: String,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct ProxySettings {
    #[field(default)]
    pub vmess: Option<VmessSettings>,
    #[field(default)]
    pub vless: Option<VlessSettings>,
    #[field(default)]
    pub trojan: Option<TrojanSettings>,
    #[field(default)]
    pub shadowsocks: Option<ShadowsocksSettings>,
    #[field(default)]
    pub wireguard: Option<WireGuardSettings>,
    #[field(default)]
    pub hysteria: Option<HysteriaSettings>,
}

fn empty_list<T>() -> Option<Vec<T>> {
    Some(Vec::new())
}

#[derive(Debug, Clone, Validate)]
pub struct UserInfo {
    #[field(default)]
    pub proxy_settings: ProxySettings,
    #[field(default)]
    pub expire: Option<StrOrInt>,
    #[field(default, with = cast_opt_int)]
    pub data_limit: Option<i64>,
    #[field(default)]
    pub data_limit_reset_strategy: Option<String>,
    #[field(default)]
    pub note: Option<String>,
    #[field(default)]
    pub on_hold_expire_duration: Option<i64>,
    #[field(default)]
    pub on_hold_timeout: Option<StrOrInt>,
    #[field(default = empty_list::<i64>())]
    pub group_ids: Option<Vec<i64>>,
    #[field(default)]
    pub auto_delete_in_days: Option<i64>,
    #[field(default)]
    pub hwid_limit: Option<i64>,
    #[field(default)]
    pub next_plan: Option<NextPlanModel>,
    pub id: i64,
    pub username: String,
    pub status: String,
    #[field(default, with = cast_int)]
    pub used_traffic: i64,
    #[field(default, with = cast_int)]
    pub lifetime_used_traffic: i64,
    #[field(default)]
    pub created_at: Option<String>,
    #[field(default)]
    pub edit_at: Option<String>,
    #[field(default)]
    pub online_at: Option<String>,
    #[field(default)]
    pub subscription_url: String,
    #[field(default)]
    pub admin: Option<AdminContactInfo>,
    #[field(default = empty_list::<String>())]
    pub group_names: Option<Vec<String>>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebhookEvent {
    pub enqueued_at: f64,
    pub send_at: f64,
    #[field(default)]
    pub tries: i64,
    pub username: String,
    pub action: String,
    #[field(default)]
    pub by: Option<AdminDetails>,
    #[field(default)]
    pub user: Option<UserInfo>,
    #[field(default)]
    pub days_left: Option<i64>,
    #[field(default)]
    pub used_percent: Option<f64>,
    #[field(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebhookResponse {
    #[model(default = true)]
    pub ok: bool,
    #[model(default = "Webhook received")]
    pub message: String,
}
