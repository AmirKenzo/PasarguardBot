use crate::db::ColKind;

model! {
    ManualAutoApproveRule => "manual_auto_approve_rules", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        min_successful_tx: i64 = "min_successful_tx", ColKind::Int;
        max_successful_tx: Option<i64> = "max_successful_tx", ColKind::Int;
        auto_approve_delay_minutes: i64 = "auto_approve_delay_minutes", ColKind::Int;
        is_active: bool = "is_active", ColKind::Bool;
        sort_order: i64 = "sort_order", ColKind::Int;
    }
}
