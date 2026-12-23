use crate::db::ColKind;

model! {
    WalletLedgerEntry => "wallet_ledger", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        delta: i64 = "delta", ColKind::Int;
        balance_after: Option<i64> = "balance_after", ColKind::Int;
        reason: String = "reason", ColKind::Text;
        ref_type: Option<String> = "ref_type", ColKind::Text;
        ref_id: Option<String> = "ref_id", ColKind::Text;
        actor_id: Option<i64> = "actor_id", ColKind::Int;
        note: Option<String> = "note", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
    }
}
