use crate::db::ColKind;

model! {
    ManualCard => "manual_cards", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        number: String = "number", ColKind::Text;
        name: String = "name", ColKind::Text;
        active: Option<bool> = "active", ColKind::Bool;
    }
}
