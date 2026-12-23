use crate::db::ColKind;

model! {
    PendingConfig => "pending_configs", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        panel_code: i64 = "panel_code", ColKind::Int;
        panel_userid: i64 = "panel_userid", ColKind::Int;
        username: String = "username", ColKind::Text;
        telegram_id: i64 = "telegram_id", ColKind::Int;
        approved: bool = "approved", ColKind::Bool;
    }
}
