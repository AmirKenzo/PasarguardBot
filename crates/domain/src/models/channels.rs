use crate::db::ColKind;

model! {
    Channel => "channels", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        link: String = "link", ColKind::Text;
        title: String = "title", ColKind::Text;
    }
}
