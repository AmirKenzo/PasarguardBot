use pgb_core::Db;
use pgb_core::I18n;
use pgb_core::i18n::current_language;
use pgb_core::i18n::tr;
use pgb_domain::repo::keyboards::is_button_text;
use pgb_services::theme::catalog;

pub use pgb_domain::texts::ir_gateway_button_key;

pub fn static_text(key: &'static str) -> &'static str {
    I18n::global()
        .lookup(key, Some(current_language()))
        .unwrap_or(key)
}

pub async fn is_menu_button(db: &Db, key: &str, text: &str) -> bool {
    is_button_text(db, key, &tr(&format!("buttons.{key}"), &[]), text).await
}

pub fn style_label(style: Option<&str>) -> Option<&'static str> {
    let key = match style? {
        "primary" => "common.color_blue",
        "success" => "common.color_green",
        "danger" => "common.color_red",
        _ => return None,
    };
    Some(static_text(key))
}

pub fn button_title(key: &str) -> Option<&'static str> {
    catalog::button_title(key)
}

pub fn button_default(i18n: &I18n, key: &str) -> Option<&'static str> {
    catalog::button_defaults(i18n).get(key).map(String::as_str)
}

pub fn button_default_or_key<'a>(i18n: &I18n, key: &'a str) -> &'a str {
    match catalog::button_defaults(i18n).get(key) {
        Some(text) => text.as_str(),
        None => key,
    }
}

pub fn button_default_style(key: &str) -> (Option<&'static str>, Option<i64>) {
    catalog::button_default_style(key)
}
