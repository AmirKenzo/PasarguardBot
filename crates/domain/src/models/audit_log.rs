use crate::db::ColKind;

model! {
    AuditLog => "audit_logs", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        actor_id: Option<i64> = "actor_id", ColKind::Int;
        actor_username: Option<String> = "actor_username", ColKind::Text;
        action: String = "action", ColKind::Text;
        target_type: Option<String> = "target_type", ColKind::Text;
        target_id: Option<String> = "target_id", ColKind::Text;
        detail: Option<String> = "detail", ColKind::Text;
        ip: Option<String> = "ip", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
    }
}
