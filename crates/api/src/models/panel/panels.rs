use pgb_core::panel_type::PanelType;
use pgb_services::panels::auth::permission_labels;
use serde::Serialize;
use serde_json::{Map, Value};

use super::common::PanelRequest;
use crate::validate::{self, Cx, Validate};

pub const AUTH_TYPES: [&str; 2] = ["password", "api_key"];
pub const BUTTON_STYLES: [&str; 4] = ["primary", "success", "danger", ""];

#[derive(Debug, Clone, Serialize)]
pub struct PanelRow {
    pub code: i64,
    pub name: String,
    pub base_url: String,
    pub tunnel_url: Option<String>,
    pub username: Option<String>,
    pub panel_type: String,
    pub auth_type: String,
    pub enable: bool,
    pub test_enabled: bool,
    pub test_volume_gb: f64,
    pub test_duration_days: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTypeOption {
    pub value: String,
    pub label: String,
    pub password_login: bool,
    pub resellers: bool,
    pub config_import: bool,
    pub required_permissions: Vec<String>,
    pub optional_permissions: Vec<String>,
}

fn panel_types() -> Vec<PanelTypeOption> {
    PanelType::ALL
        .into_iter()
        .map(|kind| PanelTypeOption {
            value: kind.as_str().to_string(),
            label: kind.label().to_string(),
            password_login: kind.supports_password_login(),
            resellers: kind.supports_resellers(),
            config_import: kind.supports_config_import(),
            required_permissions: permission_labels(kind, kind.required_permissions()),
            optional_permissions: permission_labels(kind, kind.optional_permissions()),
        })
        .collect()
}

fn auth_types() -> Vec<String> {
    AUTH_TYPES.iter().map(|kind| kind.to_string()).collect()
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelListResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub panels: Vec<PanelRow>,
    #[model(default = auth_types())]
    pub auth_types: Vec<String>,
    #[model(default = panel_types())]
    pub panel_types: Vec<PanelTypeOption>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: Option<i64>,
    #[field(min_length = 1, max_length = 50)]
    pub name: String,
    #[field(min_length = 4, max_length = 255)]
    pub base_url: String,
    #[field(default = "", max_length = 255)]
    pub tunnel_url: String,
    #[field(default = "pasarguard", choices("pasarguard", "nx"))]
    pub panel_type: String,
    #[field(default = "password")]
    pub auth_type: String,
    #[field(default = "", max_length = 50)]
    pub username: String,
    #[field(default = "", max_length = 512)]
    pub secret: String,
    #[field(default = true)]
    pub enable: bool,
    #[field(default = false)]
    pub test_enabled: bool,
    #[field(default = 2.0, ge = 0)]
    pub test_volume_gb: f64,
    #[field(default = 3, ge = 0)]
    pub test_duration_days: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelCodeRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTestResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub latency_ms: Option<f64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelConfigImportRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(default = 0)]
    pub page: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelConfigImportApproveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub last_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelConfigImportRow {
    pub username: String,
    pub telegram_id: i64,
    pub approved: bool,
    pub started: bool,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelConfigImportResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub enabled: bool,
    pub total: usize,
    pub in_bot: usize,
    pub new: usize,
    pub waiting: usize,
    pub without_id: usize,
    pub bad_id: Vec<String>,
    pub other_owner: Vec<String>,
    pub expired: usize,
    pub unusable_name: usize,
    pub last_id: i64,
    pub page: usize,
    pub pages: usize,
    pub rows: Vec<PanelConfigImportRow>,
}

pub fn coerce<T: Validate>(value: &Value) -> anyhow::Result<T> {
    validate::run::<T>(value, Cx::body()).map_err(|errors| {
        let messages: Vec<String> = errors.iter().map(|item| item.msg.clone()).collect();
        anyhow::anyhow!("invalid settings value: {}", messages.join("; "))
    })
}

pub trait SettingsPayload: Sized + Default {
    fn dump(&self) -> Map<String, Value>;
    fn from_map(map: &Map<String, Value>) -> anyhow::Result<Self>;
}

macro_rules! settings_payload {
    ($name:ident { $($field:ident),* $(,)? }) => {
        impl SettingsPayload for $name {
            fn dump(&self) -> Map<String, Value> {
                let mut map = Map::new();
                $(
                    if let Some(value) = &self.$field {
                        map.insert(
                            stringify!($field).to_string(),
                            serde_json::to_value(value).unwrap_or(Value::Null),
                        );
                    }
                )*
                map
            }

            fn from_map(map: &Map<String, Value>) -> anyhow::Result<Self> {
                Ok(Self {
                    $(
                        $field: match map.get(stringify!($field)) {
                            Some(value) => coerce(value)?,
                            None => None,
                        },
                    )*
                })
            }
        }
    };
}

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelButtonSettingsPayload {
    pub time: Option<bool>,
    pub volume: Option<bool>,
    pub renew: Option<bool>,
    pub change_subscription: Option<bool>,
    pub other_links: Option<bool>,
    pub change_link: Option<bool>,
    pub copy_link: Option<bool>,
    pub qr: Option<bool>,
    pub transfer: Option<bool>,
    pub clients: Option<bool>,
    pub usage_chart: Option<bool>,
    pub info: Option<bool>,
    pub delete_service: Option<bool>,
}

settings_payload!(PanelButtonSettingsPayload {
    time,
    volume,
    renew,
    change_subscription,
    other_links,
    change_link,
    copy_link,
    qr,
    transfer,
    clients,
    usage_chart,
    info,
    delete_service,
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelSubscriptionSettingsPayload {
    pub default_group_ids: Option<Vec<i64>>,
    pub user_limit: Option<i64>,
    pub display_mode: Option<String>,
    pub node_prefixes: Option<Vec<String>>,
    pub show_prefixes_in_locations: Option<bool>,
    #[field(choices("auto", "manual", "hidden"))]
    pub locations_mode: Option<String>,
    pub locations_text: Option<String>,
    pub link_mode: Option<String>,
    pub single_config_link_indexes: Option<String>,
    pub admin_login_path: Option<String>,
}

settings_payload!(PanelSubscriptionSettingsPayload {
    default_group_ids,
    user_limit,
    display_mode,
    node_prefixes,
    show_prefixes_in_locations,
    locations_mode,
    locations_text,
    link_mode,
    single_config_link_indexes,
    admin_login_path,
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelTrialSettingsPayload {
    pub enabled: Option<bool>,
    pub volume_gb: Option<f64>,
    pub duration_days: Option<i64>,
}

settings_payload!(PanelTrialSettingsPayload {
    enabled,
    volume_gb,
    duration_days
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelRenewalSettingsPayload {
    pub auto_renew_enabled: Option<bool>,
    pub webhook_notifications_enabled: Option<bool>,
    pub renew_volume_remaining_mode: Option<bool>,
    pub renew_time_add_mode: Option<bool>,
    pub expired_auto_delete_enabled: Option<bool>,
    #[field(ge = 1, le = 365)]
    pub expired_grace_days: Option<i64>,
}

settings_payload!(PanelRenewalSettingsPayload {
    auto_renew_enabled,
    webhook_notifications_enabled,
    renew_volume_remaining_mode,
    renew_time_add_mode,
    expired_auto_delete_enabled,
    expired_grace_days,
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelSalesSettingsPayload {
    pub shop_enabled: Option<bool>,
    pub reseller_enabled: Option<bool>,
}

settings_payload!(PanelSalesSettingsPayload {
    shop_enabled,
    reseller_enabled
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelCustomBuySettingsPayload {
    pub enabled: Option<bool>,
    pub price_per_gb: Option<i64>,
    pub price_per_day: Option<i64>,
    pub min_gb: Option<f64>,
    pub max_gb: Option<f64>,
    pub min_days: Option<i64>,
    pub max_days: Option<i64>,
    pub ip_limit: Option<i64>,
}

settings_payload!(PanelCustomBuySettingsPayload {
    enabled,
    price_per_gb,
    price_per_day,
    min_gb,
    max_gb,
    min_days,
    max_days,
    ip_limit,
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelResellerCapacitySettingsPayload {
    pub enabled: Option<bool>,
    pub price_per_user: Option<i64>,
}

settings_payload!(PanelResellerCapacitySettingsPayload {
    enabled,
    price_per_user
});

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct PanelResellerButtonSettingsPayload {
    pub credentials: Option<bool>,
    pub change_password: Option<bool>,
    pub toggle_status: Option<bool>,
    pub usage_report: Option<bool>,
    pub usage_cap: Option<bool>,
    pub buy_user_capacity: Option<bool>,
    pub extra_days: Option<bool>,
    pub extra_volume: Option<bool>,
    pub delete: Option<bool>,
}

settings_payload!(PanelResellerButtonSettingsPayload {
    credentials,
    change_password,
    toggle_status,
    usage_report,
    usage_cap,
    buy_user_capacity,
    extra_days,
    extra_volume,
    delete,
});

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelVolumeUpgradePlanPayload {
    #[field(ge = 1)]
    pub id: Option<i64>,
    #[field(gt = 0)]
    pub storage_gb: f64,
    #[field(ge = 0)]
    pub price: i64,
}

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelTimeUpgradePlanPayload {
    #[field(ge = 1)]
    pub id: Option<i64>,
    #[field(gt = 0)]
    pub duration_days: i64,
    #[field(ge = 0)]
    pub price: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelSettingsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub code: i64,
    pub buttons: PanelButtonSettingsPayload,
    pub subscription: PanelSubscriptionSettingsPayload,
    pub trial: PanelTrialSettingsPayload,
    pub renewal: PanelRenewalSettingsPayload,
    pub sales: PanelSalesSettingsPayload,
    pub custom_buy: PanelCustomBuySettingsPayload,
    pub reseller_capacity: PanelResellerCapacitySettingsPayload,
    pub reseller_buttons: PanelResellerButtonSettingsPayload,
    pub volume_plans: Vec<PanelVolumeUpgradePlanPayload>,
    pub time_plans: Vec<PanelTimeUpgradePlanPayload>,
    pub webhook_supported: bool,
    pub usage_chart_supported: bool,
    pub client_list_supported: bool,
    pub node_prefixes_supported: bool,
    pub own_webhook: bool,
    pub webhook_url: Option<String>,
    pub webhook_events: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelSettingsSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub buttons: Option<PanelButtonSettingsPayload>,
    pub subscription: Option<PanelSubscriptionSettingsPayload>,
    pub trial: Option<PanelTrialSettingsPayload>,
    pub renewal: Option<PanelRenewalSettingsPayload>,
    pub sales: Option<PanelSalesSettingsPayload>,
    pub custom_buy: Option<PanelCustomBuySettingsPayload>,
    pub reseller_capacity: Option<PanelResellerCapacitySettingsPayload>,
    pub reseller_buttons: Option<PanelResellerButtonSettingsPayload>,
    #[field(max_length = 50)]
    pub volume_plans: Option<Vec<PanelVolumeUpgradePlanPayload>>,
    #[field(max_length = 50)]
    pub time_plans: Option<Vec<PanelTimeUpgradePlanPayload>>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelStatusResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub code: i64,
    pub name: String,
    #[model(default = true)]
    pub enable: bool,
    #[model(default = true)]
    pub shop_enabled: bool,
    #[model(default = true)]
    pub reseller_enabled: bool,
    #[model(default = "password")]
    pub panel_type: String,
    pub auth_type: String,
    pub base_url: String,
    pub tunnel_url: Option<String>,
    pub status_error: Option<String>,
    pub version: Option<String>,
    pub mem_total: Option<f64>,
    pub mem_used: Option<f64>,
    pub cpu_cores: Option<i64>,
    pub cpu_usage: Option<f64>,
    pub total_user: Option<i64>,
    pub online_users: Option<i64>,
    pub active_users: Option<i64>,
    pub on_hold_users: Option<i64>,
    pub disabled_users: Option<i64>,
    pub expired_users: Option<i64>,
    pub limited_users: Option<i64>,
    pub incoming_bandwidth: Option<i64>,
    pub outgoing_bandwidth: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelGroupOption {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelGroupsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub groups: Vec<PanelGroupOption>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelButtonStyleResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub text: String,
    pub style: String,
    pub icon_id: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelButtonStyleSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub text: Option<String>,
    pub style: Option<String>,
    pub icon_id: Option<String>,
    #[field(default = false)]
    pub clear_icon: bool,
}
