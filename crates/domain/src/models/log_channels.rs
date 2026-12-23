use crate::db::ColKind;

model! {
    LogChannel => "log_channels", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        log_type: String = "log_type", ColKind::Text;
        destination_type: String = "destination_type", ColKind::Text;
        chat_id: i64 = "chat_id", ColKind::Int;
        topic_id: Option<i64> = "topic_id", ColKind::Int;
        is_active: bool = "is_active", ColKind::Bool;
        description: Option<String> = "description", ColKind::Text;
    }
}
