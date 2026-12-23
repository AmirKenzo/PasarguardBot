use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder};
use pgb_core::send_queue::{Button, Outgoing, Target};
use pgb_domain::language::log_languages;
use pgb_domain::repo::settings as settings_repo;

use crate::Ctx;

const DIVIDER: &str = "\n\n➖➖➖➖➖\n\n";
const TEXT_LIMIT: usize = 4096;
const CAPTION_LIMIT: usize = 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogText {
    fa: String,
    en: String,
}

impl LogText {
    pub fn new(fa: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            fa: fa.into(),
            en: en.into(),
        }
    }

    pub fn t(key: &str, placeholders: &[Placeholder<'_>]) -> Self {
        let i18n = I18n::global();
        Self {
            fa: i18n.t(key, Some(DEFAULT_LANGUAGE), placeholders),
            en: i18n.t(key, Some("en"), placeholders),
        }
    }

    pub fn append(&mut self, other: &Self) {
        self.push(&other.fa, &other.en);
    }

    pub fn push(&mut self, fa: &str, en: &str) {
        self.fa.push_str(fa);
        self.en.push_str(en);
    }

    fn render(&self, langs: &[&'static str], limit: usize) -> String {
        let texts = langs
            .iter()
            .map(|lang| match *lang {
                DEFAULT_LANGUAGE => self.fa.clone(),
                _ => self.en.clone(),
            })
            .collect();
        join_languages(texts, limit).unwrap_or_else(|| self.fa.clone())
    }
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

    pub async fn render_log_text(&self, text: LogText) -> String {
        match self.log_translation().await {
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
