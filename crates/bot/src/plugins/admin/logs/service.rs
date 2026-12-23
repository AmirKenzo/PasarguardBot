use pgb_domain::models::Settings;
use pgb_domain::repo::settings as settings_repo;
use pgb_services::Ctx;

pub const LOG_LANGUAGE_SETTING: &str = "log_language";

fn stored_language(settings: Option<&Settings>) -> &'static str {
    let stored = settings.and_then(|settings| settings.get_str(LOG_LANGUAGE_SETTING));
    match stored.as_deref().map(str::trim) {
        Some("en") => "en",
        Some("both") => "both",
        _ => "fa",
    }
}

pub async fn get_log_language(ctx: &Ctx) -> &'static str {
    stored_language(settings_repo::get_settings(&ctx.app.db).await.as_deref())
}

pub fn next_log_language(language: &str) -> &'static str {
    match language {
        "fa" => "en",
        "en" => "both",
        _ => "fa",
    }
}
