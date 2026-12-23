use crate::db::ColKind;

model! {
    DiscountCode => "discount_codes", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        code: String = "code", ColKind::Text;
        discount_percentage: i64 = "discount_percentage", ColKind::Int;
        is_public: Option<bool> = "is_public", ColKind::Bool;
        user_id: Option<i64> = "user_id", ColKind::Int;
        expiration_date: Option<i64> = "expiration_date", ColKind::Int;
        usage_limit: Option<i64> = "usage_limit", ColKind::Int;
        times_used: Option<i64> = "times_used", ColKind::Int;
        created_at: Option<i64> = "created_at", ColKind::Int;
        per_user_limit: Option<i64> = "per_user_limit", ColKind::Int;
    }
}

// How often one user has used one code, counted with or without a per-user limit.
model! {
    DiscountCodeUse => "discount_code_uses", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        code_id: i64 = "code_id", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        times_used: i64 = "times_used", ColKind::Int;
    }
}
