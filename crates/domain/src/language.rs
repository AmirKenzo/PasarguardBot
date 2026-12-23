use pgb_core::AppContext;
use pgb_core::i18n::{DEFAULT_LANGUAGE, current_language, normalize_language};

use crate::models::Settings;
use crate::repo::{settings as settings_repo, user as user_repo};

pub const CHOICE_SETTING: &str = "language_choice_mode";
pub const LOG_SETTING: &str = "log_language";

pub fn choice_enabled(settings: Option<&Settings>) -> bool {
    settings.is_some_and(|s| s.flag(CHOICE_SETTING))
}

/// Admins may switch before the choice is open to users, to check the texts.
pub fn can_choose(app: &AppContext, user_id: i64, settings: Option<&Settings>) -> bool {
    choice_enabled(settings) || app.config.admin_ids.contains(&user_id)
}

pub async fn user_language(app: &AppContext, user_id: i64) -> &'static str {
    let settings = settings_repo::get_settings(&app.db).await;
    if !can_choose(app, user_id, settings.as_deref()) {
        return DEFAULT_LANGUAGE;
    }
    match user_repo::read_user(&app.db, user_id).await {
        Ok(Some(user)) => normalize_language(Some(&user.language)),
        // Not saved yet: /start is still running for someone who just picked a language.
        Ok(None) => current_language(),
        Err(_) => DEFAULT_LANGUAGE,
    }
}

pub fn log_languages(settings: Option<&Settings>) -> Vec<&'static str> {
    let stored = settings.and_then(|s| s.get_str(LOG_SETTING));
    match stored.unwrap_or_default().trim().to_lowercase().as_str() {
        "en" => vec!["en"],
        "both" => vec![DEFAULT_LANGUAGE, "en"],
        _ => vec![DEFAULT_LANGUAGE],
    }
}
