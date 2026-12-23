use pgb_domain::models::Plan;
use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct RenewPlanItem {
    pub id: i64,
    pub storage: f64,
    pub duration: i64,
    pub price: i64,
    pub plan_type: String,
    pub data_limit_reset_strategy: String,
    pub ip_limit: i64,
}

fn or_default(value: &str, default: &str) -> String {
    if value.is_empty() {
        default.to_string()
    } else {
        value.to_string()
    }
}

impl From<&Plan> for RenewPlanItem {
    fn from(plan: &Plan) -> Self {
        Self {
            id: plan.id,
            storage: plan.storage,
            duration: plan.duration,
            price: plan.price.trunc() as i64,
            plan_type: or_default(&plan.plan_type, "volume"),
            data_limit_reset_strategy: or_default(&plan.data_limit_reset_strategy, "no_reset"),
            ip_limit: plan.ip_limit,
        }
    }
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppRenewOptionsRequest {
    pub code: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppRenewOptionsResponse {
    pub ok: bool,
    pub service_code: Option<String>,
    pub panel_name: Option<String>,
    pub is_fair_usage: bool,
    pub renew_time_add_mode: bool,
    pub durations: Option<Vec<i64>>,
    pub plans: Option<Vec<RenewPlanItem>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppRenewConfirmRequest {
    pub code: i64,
    pub plan_id: i64,
    pub discount_code: Option<String>,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppRenewConfirmResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub new_balance: Option<i64>,
    pub new_volume_bytes: Option<i64>,
    pub amount_paid: Option<i64>,
    pub config_name: Option<String>,
    pub error: Option<String>,
}
