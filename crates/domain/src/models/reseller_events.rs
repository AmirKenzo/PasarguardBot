use crate::db::ColKind;

model! {
    ResellerEvent => "reseller_events", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        reseller_type: String = "reseller_type", ColKind::Text;
        account_code: Option<i64> = "account_code", ColKind::Int;
        telegram_id: Option<i64> = "telegram_id", ColKind::Int;
        kind: String = "kind", ColKind::Text;
        title: String = "title", ColKind::Text;
        actor_id: Option<i64> = "actor_id", ColKind::Int;
        actor_role: Option<String> = "actor_role", ColKind::Text;
        data: Option<String> = "data", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
    }
}
