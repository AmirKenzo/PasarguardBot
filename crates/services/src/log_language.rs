use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder};
use pgb_core::send_queue::{Button, Outgoing, Target};
use pgb_domain::language::log_languages;
use pgb_domain::repo::log_channels::resolve_send_target;
use pgb_domain::repo::settings as settings_repo;

use crate::Ctx;

const DIVIDER: &str = "\n\n➖➖➖➖➖\n\n";
const TEXT_LIMIT: usize = 4096;
const CAPTION_LIMIT: usize = 1024;
const LEFT_TO_RIGHT_MARK: char = '\u{200E}';

type LogStyle = fn(String) -> Outgoing;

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
    let (before, after) = (&text[..at], &text[at + id.len()..]);
    let named = format!("{before}{LEFT_TO_RIGHT_MARK}{contact} ({id}){LEFT_TO_RIGHT_MARK}{after}");
    if named.chars().count() > TEXT_LIMIT {
        return text.to_string();
    }
    named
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

    pub async fn render_log_caption(&self, caption: LogText) -> String {
        match self.log_translation().await {
            Some(langs) => caption.render(&langs, CAPTION_LIMIT),
            None => caption.fa,
        }
    }

    async fn has_log_channel(&self, log_type: &str) -> bool {
        let fallback = self.app.config.log_channel;
        matches!(
            resolve_send_target(&self.app.db, log_type, fallback).await,
            Ok(Some(_))
        )
    }

    async fn render_log_text(&self, log_type: &str, mut text: LogText) -> String {
        let langs = self.log_translation().await;
        let sent = langs.as_deref().unwrap_or(&[DEFAULT_LANGUAGE]);
        if let Some(user_id) = text.user_id.filter(|id| text.mentions_user(*id, sent))
            && self.has_log_channel(log_type).await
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

    async fn enqueue_log(
        &self,
        log_type: &str,
        text: LogText,
        style: LogStyle,
        rows: Vec<Vec<Button>>,
    ) -> bool {
        let outgoing = style(self.render_log_text(log_type, text).await).with_buttons(rows);
        self.enqueue(Target::LogType(log_type.to_string()), outgoing)
            .await
    }

    async fn send_log(&self, log_type: &str, text: LogText, style: LogStyle, rows: Vec<Vec<Button>>) -> bool {
        if text.user_id.is_none() {
            return self.enqueue_log(log_type, text, style, rows).await;
        }
        let (ctx, log_type) = (self.clone(), log_type.to_string());
        self.log_tasks.spawn(async move {
            ctx.enqueue_log(&log_type, text, style, rows).await;
        });
        true
    }

    pub async fn finish_logs(&self) {
        self.log_tasks.close();
        self.log_tasks.wait().await;
    }

    pub async fn enqueue_log_text(&self, log_type: &str, text: LogText) -> bool {
        self.send_log(log_type, text, Outgoing::html, Vec::new()).await
    }

    pub async fn enqueue_log_markdown(&self, log_type: &str, text: LogText) -> bool {
        self.send_log(log_type, text, Outgoing::markdown, Vec::new())
            .await
    }

    pub async fn enqueue_log_with_buttons(
        &self,
        log_type: &str,
        text: LogText,
        rows: Vec<Vec<Button>>,
    ) -> bool {
        self.send_log(log_type, text, Outgoing::html, rows).await
    }

    pub async fn enqueue_log_markdown_with_buttons(
        &self,
        log_type: &str,
        text: LogText,
        rows: Vec<Vec<Button>>,
    ) -> bool {
        self.send_log(log_type, text, Outgoing::markdown, rows).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_goes_before_the_id_in_both_languages() {
        let mut log = LogText::t("admin_logs.crypto_invoice_trx", &[("user_id", &123_456_789_i64)]);
        assert_eq!(log.user_id, Some(123_456_789));
        log.name_user(123_456_789, "@sara_k");
        for text in [&log.fa, &log.en] {
            assert!(
                text.contains("\u{200E}@sara_k (<code>123456789</code>)\u{200E}"),
                "{text}"
            );
            assert!(text.contains("tg://user?id=123456789"), "{text}");
        }
    }

    #[test]
    fn only_the_first_coded_id_is_named() {
        let named = name_user("User: `42`\nCode: `42`", 42, "@sara_k");
        assert_eq!(named, "User: \u{200E}@sara_k (`42`)\u{200E}\nCode: `42`");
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
