use crate::db::ColKind;

model! {
    BotText => "bot_texts", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        key: String = "key", ColKind::Text;
        value: String = "value", ColKind::Text;
        lang: String = "lang", ColKind::Text;
        banner_url: Option<String> = "banner_url", ColKind::Text;
        banner_position: Option<String> = "banner_position", ColKind::Text;
    }
}
