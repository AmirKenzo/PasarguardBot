use crate::db::ColKind;

model! {
    WebappTheme => "webapp_themes", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        name: String = "name", ColKind::Text;
        data: String = "data", ColKind::Text;
        source_bot: Option<String> = "source_bot", ColKind::Text;
        imported: bool = "imported", ColKind::Bool;
        created_by: Option<i64> = "created_by", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        updated_at: i64 = "updated_at", ColKind::Int;
    }
}
