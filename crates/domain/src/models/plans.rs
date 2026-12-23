use crate::db::ColKind;

model! {
    Plan => "plans", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        price: f64 = "price", ColKind::Float;
        storage: f64 = "storage", ColKind::Float;
        duration: i64 = "duration", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        plan_type: String = "plan_type", ColKind::Text;
        data_limit_reset_strategy: String = "data_limit_reset_strategy", ColKind::Text;
        ip_limit: i64 = "ip_limit", ColKind::Int;
        display_button_text: Option<String> = "display_button_text", ColKind::Text;
        button_style: Option<String> = "button_style", ColKind::Text;
        button_icon: Option<i64> = "button_icon", ColKind::Int;
    }
}
