use crate::db::ColKind;

model! {
    Secret => "secrets", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        name: String = "name", ColKind::Text;
        value: String = "value", ColKind::Text;
    }
}
