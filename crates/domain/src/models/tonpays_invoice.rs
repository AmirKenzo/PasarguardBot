use crate::db::ColKind;

model! {
    TonPaysInvoice => "tonpays_invoices", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        order_id: String = "order_id", ColKind::Text;
        invoice_id: Option<String> = "invoice_id", ColKind::Text;
        user_id: i64 = "user_id", ColKind::Int;
        mode: String = "mode", ColKind::Text;
        source: String = "source", ColKind::Text;
        amount: i64 = "amount", ColKind::Int;
        final_amount: Option<i64> = "final_amount", ColKind::Int;
        credited_amount: Option<i64> = "credited_amount", ColKind::Int;
        status: String = "status", ColKind::Text;
        invoice_url: Option<String> = "invoice_url", ColKind::Text;
        web_invoice_url: Option<String> = "web_invoice_url", ColKind::Text;
        card_number: Option<String> = "card_number", ColKind::Text;
        card_name: Option<String> = "card_name", ColKind::Text;
        receipt_sent: bool = "receipt_sent", ColKind::Bool;
        message_id: Option<i64> = "message_id", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        updated_at: Option<i64> = "updated_at", ColKind::Int;
        paid_at: Option<i64> = "paid_at", ColKind::Int;
    }
}
