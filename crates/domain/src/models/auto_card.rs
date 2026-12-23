use crate::db::ColKind;

model! {
    AutoCard => "auto_cart", pk = ["code"] {
        code: i64 = "code", ColKind::Int;
        time: i64 = "time", ColKind::Int;
        amount: i64 = "amount", ColKind::Int;
        first_amount: i64 = "first_amount", ColKind::Int;
        id: i64 = "id", ColKind::Int;
        status: Option<bool> = "status", ColKind::Bool;
        msg_id: Option<i64> = "msg_id", ColKind::Int;
    }
}
