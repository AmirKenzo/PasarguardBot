use pgb_core::panel_type::PanelType;
use serde_json::Value;

use crate::db::ColKind;

model! {
    Panels => "panels", pk = ["code"] {
        code: i64 = "code", ColKind::Int;
        name: String = "name", ColKind::Text;
        enable: Option<bool> = "enable", ColKind::Bool;
        base_url: String = "base_url", ColKind::Text;
        tunnel_url: Option<String> = "tunnel_url", ColKind::Text;
        username: String = "username", ColKind::Text;
        password: String = "password", ColKind::Text;
        cookie: String = "cookie", ColKind::Text;
        auth_type: String = "auth_type", ColKind::Text;
        panel_type: String = "panel_type", ColKind::Text;
        button_settings: Value = "button_settings", ColKind::Json;
        subscription_settings: Value = "subscription_settings", ColKind::Json;
        test_settings: Value = "test_settings", ColKind::Json;
        renewal_settings: Value = "renewal_settings", ColKind::Json;
        feature_settings: Value = "feature_settings", ColKind::Json;
    }
}

impl Panels {
    pub fn kind(&self) -> PanelType {
        PanelType::parse(&self.panel_type).unwrap_or_default()
    }
}
