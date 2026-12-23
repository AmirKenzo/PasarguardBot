use crate::db::ColKind;

model! {
    User => "user", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        status: Option<String> = "status", ColKind::Text;
        time_s: Option<i64> = "time_s", ColKind::Int;
        r#ref: Option<i64> = "ref", ColKind::Int;
        number: Option<String> = "number", ColKind::Text;
        amount: Option<i64> = "amount", ColKind::Int;
        invite: Option<i64> = "invite", ColKind::Int;
        tested: Option<bool> = "tested", ColKind::Bool;
        page: Option<i64> = "page", ColKind::Int;
        safe_mode: Option<bool> = "safe_mode", ColKind::Bool;
        language: String = "language", ColKind::Text;
        last_dice_roll: Option<i64> = "last_dice_roll", ColKind::Int;
        current_game_data: Option<String> = "current_game_data", ColKind::Text;
        show_volume: bool = "show_volume", ColKind::Bool;
        show_panel: bool = "show_panel", ColKind::Bool;
        show_service_word: bool = "show_service_word", ColKind::Bool;
        show_config_name: bool = "show_config_name", ColKind::Bool;
        service_buttons_per_row: i64 = "service_buttons_per_row", ColKind::Int;
        service_button_rows: i64 = "service_button_rows", ColKind::Int;
        session_version: i64 = "session_version", ColKind::Int;
        api_key_hash: Option<String> = "api_key_hash", ColKind::Text;
        api_key_encrypted: Option<String> = "api_key_encrypted", ColKind::Text;
        api_key_created_at: Option<i64> = "api_key_created_at", ColKind::Int;
    }
}
