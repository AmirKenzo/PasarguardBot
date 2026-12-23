use crate::db::ColKind;

model! {
    StarsTransaction => "stars_transactions", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        invoice_no: String = "invoice_no", ColKind::Text;
        user_id: i64 = "user_id", ColKind::Int;
        amount: i64 = "amount", ColKind::Int;
        stars: i64 = "stars", ColKind::Int;
        status: String = "status", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
        paid_at: Option<i64> = "paid_at", ColKind::Int;
        message_id: Option<i64> = "message_id", ColKind::Int;
    }
}
