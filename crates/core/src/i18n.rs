use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, LazyLock};

use serde_json::Value;

pub const DEFAULT_LANGUAGE: &str = "fa";
const META_NAMESPACE: &str = "meta";
const CATALOGS: [(&str, &str); 2] = [
    (DEFAULT_LANGUAGE, include_str!("../../../locales/fa.json")),
    ("en", include_str!("../../../locales/en.json")),
];

type Catalog = HashMap<String, HashMap<String, String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    pub code: &'static str,
    pub name: String,
    pub flag: String,
}

impl Language {
    pub fn label(&self) -> String {
        format!("{} {}", self.flag, self.name).trim().to_string()
    }
}

tokio::task_local! {
    static CURRENT: &'static str;
}

/// Language of the user being answered; the default one outside `with_language`.
pub fn current_language() -> &'static str {
    CURRENT.try_with(|lang| *lang).unwrap_or(DEFAULT_LANGUAGE)
}

/// A task spawned inside `future` starts in the default language again.
pub async fn with_language<F: Future>(lang: &'static str, future: F) -> F::Output {
    CURRENT.scope(lang, future).await
}

pub fn language_code(lang: &str) -> Option<&'static str> {
    let code = lang.trim().to_ascii_lowercase();
    let code = code.split(['-', '_']).next().unwrap_or("");
    languages()
        .iter()
        .find(|language| language.code == code)
        .map(|language| language.code)
}

pub fn normalize_language(lang: Option<&str>) -> &'static str {
    lang.and_then(language_code).unwrap_or(DEFAULT_LANGUAGE)
}

pub fn languages() -> &'static [Language] {
    &I18n::global().languages
}

#[derive(Debug, Clone, Default)]
pub struct I18n {
    languages: Vec<Language>,
    catalogs: HashMap<&'static str, Catalog>,
}

static GLOBAL: LazyLock<Arc<I18n>> = LazyLock::new(|| Arc::new(I18n::embedded()));

impl I18n {
    fn embedded() -> Self {
        let mut loaded = Self::default();
        for (code, text) in CATALOGS {
            match parse_catalog(text) {
                Ok(catalog) => loaded.add(code, catalog),
                Err(err) => panic!("broken locale file {code}.json: {err}"),
            }
        }
        loaded
    }

    fn add(&mut self, code: &'static str, catalog: Catalog) {
        let meta = |name: &str| {
            catalog
                .get(META_NAMESPACE)
                .and_then(|entries| entries.get(name))
                .cloned()
                .unwrap_or_default()
        };
        self.languages.push(Language {
            code,
            name: meta("name"),
            flag: meta("flag"),
        });
        self.catalogs.insert(code, catalog);
    }

    pub fn global() -> &'static Self {
        &GLOBAL
    }

    pub fn shared() -> Arc<Self> {
        Arc::clone(&GLOBAL)
    }

    /// The entry of exactly this language, without the fallback.
    pub fn translation(&self, key: &str, lang: &str) -> Option<&str> {
        let (namespace, name) = key.split_once('.').unwrap_or((key, ""));
        self.catalogs
            .get(lang)?
            .get(namespace)?
            .get(name)
            .map(String::as_str)
    }

    pub fn lookup(&self, key: &str, lang: Option<&str>) -> Option<&str> {
        self.translation(key, normalize_language(lang))
            .or_else(|| self.translation(key, DEFAULT_LANGUAGE))
    }

    pub fn t(&self, key: &str, lang: Option<&str>, placeholders: &[Placeholder<'_>]) -> String {
        let Some(text) = self.lookup(key, lang) else {
            tracing::warn!("Missing translation key: {key}");
            return key.to_string();
        };
        fill(text, placeholders)
    }

    pub fn namespace(&self, name: &str, lang: Option<&str>) -> HashMap<String, String> {
        let mut merged = self
            .catalogs
            .get(DEFAULT_LANGUAGE)
            .and_then(|catalog| catalog.get(name))
            .cloned()
            .unwrap_or_default();
        let code = normalize_language(lang);
        if code != DEFAULT_LANGUAGE
            && let Some(entries) = self.catalogs.get(code).and_then(|catalog| catalog.get(name))
        {
            merged.extend(entries.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        merged
    }
}

pub fn fill(text: &str, placeholders: &[Placeholder<'_>]) -> String {
    let mut out = text.to_string();
    for (name, value) in placeholders {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

pub fn language_label(code: &str) -> String {
    languages()
        .iter()
        .find(|language| language.code == code)
        .map_or_else(|| code.to_string(), Language::label)
}

/// `Sync` so a text can be built inside a handler that awaits afterwards.
pub type Placeholder<'a> = (&'a str, &'a (dyn std::fmt::Display + Sync));

pub fn tr(key: &str, placeholders: &[Placeholder<'_>]) -> String {
    I18n::global().t(key, Some(current_language()), placeholders)
}

/// Whether `text` is the entry of `key` in any language.
pub fn is_text(key: &str, text: &str) -> bool {
    languages()
        .iter()
        .any(|language| I18n::global().translation(key, language.code) == Some(text))
}

/// For texts that are Persian whatever the user's language is, such as API errors.
pub fn fa(key: &'static str) -> &'static str {
    I18n::global()
        .lookup(key, Some(DEFAULT_LANGUAGE))
        .unwrap_or_else(|| {
            tracing::warn!("Missing translation key: {key}");
            key
        })
}

pub fn fa_with(key: &str, placeholders: &[Placeholder<'_>]) -> String {
    I18n::global().t(key, Some(DEFAULT_LANGUAGE), placeholders)
}

fn parse_catalog(text: &str) -> Result<Catalog, serde_json::Error> {
    let data: Value = serde_json::from_str(text)?;
    let mut catalog = Catalog::new();
    if let Value::Object(namespaces) = data {
        for (namespace, entries) in namespaces {
            let Value::Object(entries) = entries else {
                continue;
            };
            let entries = entries
                .into_iter()
                .filter_map(|(key, value)| match value {
                    Value::String(text) => Some((key, text)),
                    Value::Null => None,
                    other => Some((key, other.to_string())),
                })
                .collect();
            catalog.insert(namespace, entries);
        }
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_are_in_the_binary() {
        let codes: Vec<&str> = languages().iter().map(|language| language.code).collect();
        assert_eq!(codes, ["fa", "en"]);
        assert!(
            languages()
                .iter()
                .all(|l| !l.name.is_empty() && !l.flag.is_empty())
        );
        assert!(I18n::global().lookup("buttons.in.balance.usdt", None).is_some());
    }

    #[test]
    fn english_only_translates_existing_keys() {
        let i18n = I18n::global();
        for (namespace, entries) in &i18n.catalogs["en"] {
            for name in entries.keys() {
                let key = format!("{namespace}.{name}");
                assert!(i18n.translation(&key, DEFAULT_LANGUAGE).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn codes_are_normalized_like_python() {
        for (code, expected) in [("en-US", "en"), (" EN_gb", "en"), ("de", "fa"), ("", "fa")] {
            assert_eq!(normalize_language(Some(code)), expected);
        }
        assert_eq!(normalize_language(None), "fa");
    }

    #[test]
    fn unknown_placeholders_stay() {
        assert_eq!(fill("{a} {b}", &[("a", &1)]), "1 {b}");
    }
}
