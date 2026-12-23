use serde_json::Value;

use crate::db::ColKind;

model! {
    Settings => "settings", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        core_settings: Value = "core_settings", ColKind::Json;
        payment_settings: Value = "payment_settings", ColKind::Json;
        purchase_settings: Value = "purchase_settings", ColKind::Json;
        service_tools_settings: Value = "service_tools_settings", ColKind::Json;
        reseller_settings: Value = "reseller_settings", ColKind::Json;
    }
}
