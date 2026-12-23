use serde_json::Value;

use crate::db::ColKind;

model! {
    HelpButton => "help_buttons", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        button_number: i64 = "button_number", ColKind::Int;
        button_text: Option<String> = "button_text", ColKind::Text;
        button_url: Option<String> = "button_url", ColKind::Text;
        button_style: Option<String> = "button_style", ColKind::Text;
        button_icon: Option<i64> = "button_icon", ColKind::Int;
        callback_key: Option<String> = "callback_key", ColKind::Text;
        repo_owner: Option<String> = "repo_owner", ColKind::Text;
        repo_name: Option<String> = "repo_name", ColKind::Text;
        categories: Option<Value> = "categories", ColKind::Json;
        download_targets: Option<Value> = "download_targets", ColKind::Json;
        default_file: Option<String> = "default_file", ColKind::Text;
        ios_url: Option<String> = "ios_url", ColKind::Text;
        custom_message: Option<String> = "custom_message", ColKind::Text;
    }
}
