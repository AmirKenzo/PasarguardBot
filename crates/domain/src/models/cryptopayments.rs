use crate::db::ColKind;

model! {
    CryptoPayments => "cryptopayments", pk = ["order_id"] {
        order_id: i64 = "order_id", ColKind::Int;
        status: Option<String> = "status", ColKind::Text;
        user_id: i64 = "user_id", ColKind::Int;
        arz: Option<String> = "arz", ColKind::Text;
        amount: String = "amount", ColKind::Text;
        amount_irt: i64 = "amount_irt", ColKind::Int;
        paytime: Option<i64> = "paytime", ColKind::Int;
        createtime: i64 = "createtime", ColKind::Int;
        msg_id: Option<i64> = "msg_id", ColKind::Int;
        tx_hash: Option<String> = "tx_hash", ColKind::Text;
    }
}
