use crate::db::ColKind;

model! {
    ResellerPlan => "reseller_plans", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        pricing_mode: String = "pricing_mode", ColKind::Text;
        price: f64 = "price", ColKind::Float;
        unit_price: f64 = "unit_price", ColKind::Float;
        min_volume: f64 = "min_volume", ColKind::Float;
        max_volume: f64 = "max_volume", ColKind::Float;
        volume_step: f64 = "volume_step", ColKind::Float;
        data_limit: i64 = "data_limit", ColKind::Int;
        max_users: i64 = "max_users", ColKind::Int;
        duration: i64 = "duration", ColKind::Int;
        role_id: i64 = "role_id", ColKind::Int;
        role_name: Option<String> = "role_name", ColKind::Text;
        allowed_group_ids: Option<String> = "allowed_group_ids", ColKind::Text;
        permission_overrides: Option<String> = "permission_overrides", ColKind::Text;
        enable: bool = "enable", ColKind::Bool;
        display_button_text: Option<String> = "display_button_text", ColKind::Text;
        button_style: Option<String> = "button_style", ColKind::Text;
        button_icon: Option<i64> = "button_icon", ColKind::Int;
        addon_day_price: f64 = "addon_day_price", ColKind::Float;
        addon_gb_price: f64 = "addon_gb_price", ColKind::Float;
        addon_user_price: f64 = "addon_user_price", ColKind::Float;
    }
}
