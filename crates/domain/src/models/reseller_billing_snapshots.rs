use crate::db::ColKind;

model! {
    ResellerBillingSnapshot => "reseller_billing_snapshots", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        account_code: i64 = "account_code", ColKind::Int;
        used_traffic: i64 = "used_traffic", ColKind::Int;
        billed_amount: i64 = "billed_amount", ColKind::Int;
        snapshot_at: i64 = "snapshot_at", ColKind::Int;
        billed_minutes: Option<i64> = "billed_minutes", ColKind::Int;
        used_bytes: Option<i64> = "used_bytes", ColKind::Int;
        unit_price: Option<f64> = "unit_price", ColKind::Float;
        period_start: Option<i64> = "period_start", ColKind::Int;
        is_debt: Option<bool> = "is_debt", ColKind::Bool;
    }
}
