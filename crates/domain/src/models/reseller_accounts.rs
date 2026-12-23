use crate::db::ColKind;

model! {
    ResellerAccount => "reseller_accounts", pk = ["code"] {
        code: i64 = "code", ColKind::Int;
        telegram_id: i64 = "telegram_id", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        panel_admin_id: Option<i64> = "panel_admin_id", ColKind::Int;
        username: String = "username", ColKind::Text;
        password_encrypted: String = "password_encrypted", ColKind::Text;
        plan_id: Option<i64> = "plan_id", ColKind::Int;
        pricing_mode: String = "pricing_mode", ColKind::Text;
        data_limit: Option<i64> = "data_limit", ColKind::Int;
        max_users: Option<i64> = "max_users", ColKind::Int;
        purchased_volume: Option<f64> = "purchased_volume", ColKind::Float;
        usage_cap_bytes: Option<i64> = "usage_cap_bytes", ColKind::Int;
        createtime: Option<i64> = "createtime", ColKind::Int;
        expiration_time: Option<i64> = "expiration_time", ColKind::Int;
        status: String = "status", ColKind::Text;
        billing_state: Option<String> = "billing_state", ColKind::Text;
        billed_traffic: Option<i64> = "billed_traffic", ColKind::Int;
        extra_users: Option<i64> = "extra_users", ColKind::Int;
    }
}
