use crate::db::ColKind;

model! {
    AppFile => "app_files", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        app_key: String = "app_key", ColKind::Text;
        file_name: String = "file_name", ColKind::Text;
        file_url: String = "file_url", ColKind::Text;
        message_id: i64 = "message_id", ColKind::Int;
        chat_id: i64 = "chat_id", ColKind::Int;
        topic_id: Option<i64> = "topic_id", ColKind::Int;
        tag_name: Option<String> = "tag_name", ColKind::Text;
        file_size_mb: Option<f64> = "file_size_mb", ColKind::Float;
        created_at: String = "created_at", ColKind::DateTime;
        updated_at: String = "updated_at", ColKind::DateTime;
    }
}
