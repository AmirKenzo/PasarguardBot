use std::time::Duration;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder};
use pgb_core::send_queue::{Button, Outgoing, Target};
use pgb_domain::format::conversions::ascii_digit;
use pgb_domain::language::log_languages;
use pgb_domain::repo::settings as settings_repo;
use pgb_domain::repo::user::read_user;

use crate::Ctx;

const DIVIDER: &str = "\n\n➖➖➖➖➖\n\n";
const TEXT_LIMIT: usize = 4096;
const CAPTION_LIMIT: usize = 1024;
const CONTACT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogText {
    fa: String,
    en: String,
    user_id: Option<i64>,
}

impl LogText {
    pub fn new(fa: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            fa: fa.into(),
            en: en.into(),
            user_id: None,
        }
    }

    /// Names this user next to their ID when the text is sent.
    pub fn about(mut self, user_id: i64) -> Self {
        self.user_id = Some(user_id);
        self
    }

    pub fn t(key: &str, placeholders: &[Placeholder<'_>]) -> Self {
        let i18n = I18n::global();
        Self {
            fa: i18n.t(key, Some(DEFAULT_LANGUAGE), placeholders),
            en: i18n.t(key, Some("en"), placeholders),
            user_id: placeholders
                .iter()
                .find(|(name, _)| *name == "user_id")
                .and_then(|(_, value)| value.to_string().parse().ok()),
        }
    }

    pub fn append(&mut self, other: &Self) {
        self.push(&other.fa, &other.en);
        self.user_id = self.user_id.or(other.user_id);
    }

    pub fn push(&mut self, fa: &str, en: &str) {
        self.fa.push_str(fa);
        self.en.push_str(en);
    }

    fn name_user(&mut self, user_id: i64, contact: &str) {
        for text in [&mut self.fa, &mut self.en] {
            *text = name_user(text, user_id, contact);
        }
    }

    fn text_in(&self, lang: &str) -> &str {
        match lang {
            DEFAULT_LANGUAGE => &self.fa,
            _ => &self.en,
        }
    }

    fn mentions_user(&self, user_id: i64, langs: &[&str]) -> bool {
        langs
            .iter()
            .any(|lang| find_user_id(self.text_in(lang), user_id).is_some())
    }

    fn render(&self, langs: &[&'static str], limit: usize) -> String {
        let texts = langs.iter().map(|lang| self.text_in(lang).to_string()).collect();
        join_languages(texts, limit).unwrap_or_else(|| self.fa.clone())
    }
}

/// Only an ID set in code style is a user line; plain IDs sit inside sentences.
fn find_user_id(text: &str, user_id: i64) -> Option<(usize, String)> {
    [format!("`{user_id}`"), format!("<code>{user_id}</code>")]
        .into_iter()
        .filter_map(|id| text.find(&id).map(|at| (at, id)))
        .min_by_key(|(at, _)| *at)
}

fn name_user(text: &str, user_id: i64, contact: &str) -> String {
    let Some((at, id)) = find_user_id(text, user_id) else {
        return text.to_string();
    };
    let named = format!("{}{contact} ({id}){}", &text[..at], &text[at + id.len()..]);
    if named.chars().count() > TEXT_LIMIT {
        return text.to_string();
    }
    named
}

fn contact_label(username: Option<&str>, phone: Option<&str>) -> Option<String> {
    if let Some(username) = username.filter(|name| !name.is_empty()) {
        return Some(format!("@{username}"));
    }
    let digits: String = phone?
        .chars()
        .map(ascii_digit)
        .filter(char::is_ascii_digit)
        .collect();
    (!digits.is_empty()).then(|| format!("+{digits}"))
}

fn join_languages(texts: Vec<String>, limit: usize) -> Option<String> {
    Some(texts.join(DIVIDER))
        .filter(|text| texts.len() == 1 || text.chars().count() <= limit)
        .or_else(|| texts.into_iter().next())
}

impl Ctx {
    async fn log_translation(&self) -> Option<Vec<&'static str>> {
        let settings = settings_repo::get_settings(&self.app.db).await;
        let langs = log_languages(settings.as_deref());
        (langs != [DEFAULT_LANGUAGE]).then_some(langs)
    }

    async fn user_contact(&self, user_id: i64) -> Option<String> {
        let username = match tokio::time::timeout(CONTACT_TIMEOUT, self.tg.get_user(user_id)).await {
            Ok(Ok(user)) => user.username,
            _ => None,
        };
        if let Some(label) = contact_label(username.as_deref(), None) {
            return Some(label);
        }
        let user = read_user(&self.app.db, user_id).await.ok().flatten()?;
        contact_label(None, user.number.as_deref())
    }

    pub async fn render_log_caption(&self, caption: LogText) -> String {
        match self.log_translation().await {
            Some(langs) => caption.render(&langs, CAPTION_LIMIT),
            None => caption.fa,
        }
    }

    pub async fn render_log_text(&self, mut text: LogText) -> String {
        let langs = self.log_translation().await;
        let sent = langs.as_deref().unwrap_or(&[DEFAULT_LANGUAGE]);
        if let Some(user_id) = text.user_id.filter(|id| text.mentions_user(*id, sent))
            && let Some(contact) = self.user_contact(user_id).await
        {
            text.name_user(user_id, &contact);
        }
        match langs {
            Some(langs) => text.render(&langs, TEXT_LIMIT),
            None => text.fa,
        }
    }

    pub async fn render_log_button(&self, label: LogText) -> String {
        match self.log_translation().await.as_deref() {
            Some([lang, ..]) if *lang != DEFAULT_LANGUAGE => label.en,
            _ => label.fa,
        }
    }

    pub async fn enqueue_log_text(&self, log_type: &str, text: LogText) -> bool {
        let outgoing = Outgoing::html(self.render_log_text(text).await);
        self.enqueue(Target::LogType(log_type.to_string()), outgoing)
            .await
    }

    pub async fn enqueue_log_markdown(&self, log_type: &str, text: LogText) -> bool {
        let outgoing = Outgoing::markdown(self.render_log_text(text).await);
        self.enqueue(Target::LogType(log_type.to_string()), outgoing)
            .await
    }

    pub async fn enqueue_log_with_buttons(
        &self,
        log_type: &str,
        text: LogText,
        rows: Vec<Vec<Button>>,
    ) -> bool {
        let outgoing = Outgoing::html(self.render_log_text(text).await).with_buttons(rows);
        self.enqueue(Target::LogType(log_type.to_string()), outgoing)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_comes_before_phone() {
        assert_eq!(
            contact_label(Some("sara_k"), Some("989120000000")).as_deref(),
            Some("@sara_k")
        );
        assert_eq!(
            contact_label(Some(""), Some("+98 912 000 0000")).as_deref(),
            Some("+989120000000")
        );
        assert_eq!(
            contact_label(None, Some("+۹۸۹۱۲۰۰۰۰۰۰۰")).as_deref(),
            Some("+989120000000")
        );
        assert_eq!(contact_label(None, Some("-")), None);
        assert_eq!(contact_label(None, None), None);
    }

    #[test]
    fn contact_goes_before_the_id_in_both_languages() {
        let mut log = LogText::t("admin_logs.crypto_invoice_trx", &[("user_id", &123_456_789_i64)]);
        assert_eq!(log.user_id, Some(123_456_789));
        log.name_user(123_456_789, "@sara_k");
        for text in [&log.fa, &log.en] {
            assert!(text.contains("@sara_k (<code>123456789</code>)"), "{text}");
            assert!(text.contains("tg://user?id=123456789"), "{text}");
        }
    }

    #[test]
    fn only_the_first_coded_id_is_named() {
        let named = name_user("User: `42`\nCode: `42`", 42, "@sara_k");
        assert_eq!(named, "User: @sara_k (`42`)\nCode: `42`");
        assert_eq!(name_user("User 42 won", 42, "@sara_k"), "User 42 won");
        assert_eq!(name_user("User: `421`", 42, "@sara_k"), "User: `421`");
    }

    #[test]
    fn only_the_languages_sent_are_searched() {
        let log = LogText::new("no id here", "User: `42`");
        assert!(!log.mentions_user(42, &[DEFAULT_LANGUAGE]));
        assert!(log.mentions_user(42, &[DEFAULT_LANGUAGE, "en"]));
    }

    #[test]
    fn a_full_message_is_left_alone() {
        let text = format!("`42`{}", "x".repeat(TEXT_LIMIT - 4));
        assert_eq!(name_user(&text, 42, "@sara_k"), text);
    }
}
