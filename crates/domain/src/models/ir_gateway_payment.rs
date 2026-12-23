use crate::db::ColKind;

model! {
    IrGatewayPayment => "ir_gateway_payments", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        gateway: String = "gateway", ColKind::Text;
        order_id: String = "order_id", ColKind::Text;
        authority: Option<String> = "authority", ColKind::Text;
        user_id: i64 = "user_id", ColKind::Int;
        sandbox: bool = "sandbox", ColKind::Bool;
        source: String = "source", ColKind::Text;
        amount: i64 = "amount", ColKind::Int;
        credited_amount: Option<i64> = "credited_amount", ColKind::Int;
        status: String = "status", ColKind::Text;
        ref_id: Option<String> = "ref_id", ColKind::Text;
        card_pan: Option<String> = "card_pan", ColKind::Text;
        message_id: Option<i64> = "message_id", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        updated_at: Option<i64> = "updated_at", ColKind::Int;
        paid_at: Option<i64> = "paid_at", ColKind::Int;
    }
}
