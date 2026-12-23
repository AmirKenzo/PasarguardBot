use crate::db::ColKind;

model! {
    KeyboardButton => "keyboard_buttons", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        button_key: String = "button_key", ColKind::Text;
        button_text: String = "button_text", ColKind::Text;
        button_text_en: Option<String> = "button_text_en", ColKind::Text;
        button_style: Option<String> = "button_style", ColKind::Text;
        button_icon: Option<i64> = "button_icon", ColKind::Int;
        description: Option<String> = "description", ColKind::Text;
        sort_row: Option<i64> = "sort_row", ColKind::Int;
        sort_order: Option<i64> = "sort_order", ColKind::Int;
        hidden: bool = "hidden", ColKind::Bool;
    }
}
