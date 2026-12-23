use crate::db::ColKind;

model! {
    ReceiptHash => "receipt_hashes", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        phash: String = "phash", ColKind::Text;
        transaction_id: Option<i64> = "transaction_id", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
    }
}
