use pgb_core::i18n::fa;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUser {
    pub telegram_id: i64,
    pub amount: i64,
    pub time_s: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPanel {
    pub source_id: String,
    pub name: String,
    pub base_url: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedService {
    pub source_panel_id: String,
    pub owner_id: i64,
    pub username_candidates: Vec<String>,
    pub created_at: Option<i64>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedMigration {
    pub source_slug: String,
    pub source_label: String,
    pub users: Vec<ParsedUser>,
    pub panels: Vec<ParsedPanel>,
    pub services: Vec<ParsedService>,
    pub skipped_panels: usize,
    pub skipped_services: usize,
}

impl ParsedMigration {
    pub fn new(slug: &str, label: &str) -> Self {
        Self {
            source_slug: slug.to_string(),
            source_label: label.to_string(),
            ..Self::default()
        }
    }
}

pub struct SourceAdapter {
    pub slug: &'static str,
    pub name_key: &'static str,
    pub parse: fn(&str) -> Result<ParsedMigration, String>,
}

impl SourceAdapter {
    pub fn display_name(&self) -> &'static str {
        fa(self.name_key)
    }

    pub fn parse(&self, sql_text: &str) -> Result<ParsedMigration, String> {
        (self.parse)(sql_text)
    }
}

pub(crate) fn as_int(value: Option<&str>) -> Option<i64> {
    value?.trim().parse::<i64>().ok()
}

pub(crate) fn non_empty_candidates(values: &[Option<&str>]) -> Vec<String> {
    values
        .iter()
        .flatten()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}
