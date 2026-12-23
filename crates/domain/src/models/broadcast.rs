use serde_json::Value;

use crate::db::ColKind;

model! {
    BroadcastJob => "broadcast_jobs", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        created_by: i64 = "created_by", ColKind::Int;
        status: String = "status", ColKind::Text;
        target_mode: String = "target_mode", ColKind::Text;
        payload_json: Value = "payload_json", ColKind::Json;
        delay_ms: i64 = "delay_ms", ColKind::Int;
        batch_size: i64 = "batch_size", ColKind::Int;
        batch_delay_ms: i64 = "batch_delay_ms", ColKind::Int;
        cursor_user_id: Option<i64> = "cursor_user_id", ColKind::Int;
        total_targets: i64 = "total_targets", ColKind::Int;
        sent_ok: i64 = "sent_ok", ColKind::Int;
        sent_fail: i64 = "sent_fail", ColKind::Int;
        blocked: i64 = "blocked", ColKind::Int;
        deleted: i64 = "deleted", ColKind::Int;
        floodwait_count: i64 = "floodwait_count", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        started_at: Option<i64> = "started_at", ColKind::Int;
        finished_at: Option<i64> = "finished_at", ColKind::Int;
        error_message: Option<String> = "error_message", ColKind::Text;
    }
}
