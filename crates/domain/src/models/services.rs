use crate::db::ColKind;

model! {
    Service => "services", pk = ["code"] {
        code: i64 = "code", ColKind::Int;
        username: String = "username", ColKind::Text;
        enable: bool = "enable", ColKind::Bool;
        in_panel: Option<i64> = "in_panel", ColKind::Int;
        panel_userid: Option<i64> = "panel_userid", ColKind::Int;
        id: Option<i64> = "id", ColKind::Int;
        package_size: Option<i64> = "package_size", ColKind::Int;
        createtime: Option<i64> = "createtime", ColKind::Int;
        expiration_time: Option<i64> = "expiration_time", ColKind::Int;
        warning: i64 = "warning", ColKind::Int;
        warning_time: Option<i64> = "warning_time", ColKind::Int;
        low_volume_notified: bool = "low_volume_notified", ColKind::Bool;
        expire_notified: bool = "expire_notified", ColKind::Bool;
        data_limit_reset_strategy: String = "data_limit_reset_strategy", ColKind::Text;
        ip_limit: i64 = "ip_limit", ColKind::Int;
        is_test: Option<bool> = "is_test", ColKind::Bool;
        period_start: Option<i64> = "period_start", ColKind::Int;
    }
}
