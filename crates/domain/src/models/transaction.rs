use crate::db::ColKind;
use crate::models::enums::TransactionStatus;

model! {
    Transaction => "transactions", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        amount: i64 = "amount", ColKind::Int;
        method: String = "method", ColKind::Text;
        status: TransactionStatus = "status", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
        completed_at: Option<i64> = "completed_at", ColKind::Int;
        message_id: Option<i64> = "message_id", ColKind::Int;
        message_chat_id: Option<i64> = "message_chat_id", ColKind::Int;
        auto_approve_at: Option<i64> = "auto_approve_at", ColKind::Int;
        auto_approve_rule_id: Option<i64> = "auto_approve_rule_id", ColKind::Int;
    }
}
