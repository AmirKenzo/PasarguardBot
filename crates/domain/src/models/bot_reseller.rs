use crate::db::ColKind;

model! {
    BotResellerService => "bot_reseller_services", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        name: String = "name", ColKind::Text;
        description: Option<String> = "description", ColKind::Text;
        group_ids: String = "group_ids", ColKind::Text;
        price_per_gb: i64 = "price_per_gb", ColKind::Int;
        sale_enabled: bool = "sale_enabled", ColKind::Bool;
        max_users: i64 = "max_users", ColKind::Int;
        max_user_gb: f64 = "max_user_gb", ColKind::Float;
        max_user_days: i64 = "max_user_days", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        updated_at: i64 = "updated_at", ColKind::Int;
    }
}

model! {
    BotReseller => "bot_resellers", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        telegram_id: i64 = "telegram_id", ColKind::Int;
        status: String = "status", ColKind::Text;
        username_prefix: String = "username_prefix", ColKind::Text;
        username_suffix: String = "username_suffix", ColKind::Text;
        carry: f64 = "carry", ColKind::Float;
        warned_hours: Option<i64> = "warned_hours", ColKind::Int;
        frozen_at: Option<i64> = "frozen_at", ColKind::Int;
        renew_alerts: bool = "renew_alerts", ColKind::Bool;
        renew_checked_day: Option<String> = "renew_checked_day", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
    }
}

model! {
    BotResellerGrant => "bot_reseller_grants", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        reseller_id: i64 = "reseller_id", ColKind::Int;
        service_id: i64 = "service_id", ColKind::Int;
        status: String = "status", ColKind::Text;
        price_per_gb: Option<i64> = "price_per_gb", ColKind::Int;
        max_users: Option<i64> = "max_users", ColKind::Int;
        max_user_gb: Option<f64> = "max_user_gb", ColKind::Float;
        max_user_days: Option<i64> = "max_user_days", ColKind::Int;
        reject_reason: Option<String> = "reject_reason", ColKind::Text;
        requested_at: i64 = "requested_at", ColKind::Int;
        decided_at: Option<i64> = "decided_at", ColKind::Int;
        decided_by: Option<i64> = "decided_by", ColKind::Int;
    }
}

model! {
    BotResellerUser => "bot_reseller_users", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        reseller_id: i64 = "reseller_id", ColKind::Int;
        service_id: i64 = "service_id", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        panel_user_id: i64 = "panel_user_id", ColKind::Int;
        username: String = "username", ColKind::Text;
        display_name: String = "display_name", ColKind::Text;
        note: Option<String> = "note", ColKind::Text;
        baseline_bytes: i64 = "baseline_bytes", ColKind::Int;
        disabled_by: Option<String> = "disabled_by", ColKind::Text;
        renew_alerted: Option<String> = "renew_alerted", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
        deleted_at: Option<i64> = "deleted_at", ColKind::Int;
    }
}

model! {
    BotResellerUsageHourly => "bot_reseller_usage_hourly", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        reseller_id: i64 = "reseller_id", ColKind::Int;
        service_id: i64 = "service_id", ColKind::Int;
        hour: i64 = "hour", ColKind::Int;
        bytes: i64 = "bytes", ColKind::Int;
        amount: f64 = "amount", ColKind::Float;
    }
}
