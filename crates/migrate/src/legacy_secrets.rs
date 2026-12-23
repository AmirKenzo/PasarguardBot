use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;

#[derive(Clone, Default)]
pub struct LegacySecrets {
    pub crypto_key: Option<String>,
    pub webhook_secret: Option<String>,
}

impl LegacySecrets {
    pub async fn load(env_file: &Path) -> anyhow::Result<Self> {
        let text = read_env_file(env_file).await?;
        let value = |key: &str| {
            std::env::var(key)
                .ok()
                .and_then(|value| not_blank(&value))
                .or_else(|| env_file_value(&text, key))
        };
        Ok(Self {
            crypto_key: value("CRYPTO_KEY"),
            webhook_secret: value("WEBHOOK_SECRET"),
        })
    }
}

// With an unreadable file a new key would replace the one existing data is encrypted with.
async fn read_env_file(path: &Path) -> anyhow::Result<String> {
    match tokio::fs::read_to_string(path).await {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        result => result.with_context(|| format!("could not read the old secrets from {}", path.display())),
    }
}

fn env_file_value(text: &str, key: &str) -> Option<String> {
    let value = text
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .rfind(|(name, _)| name.trim() == key)?
        .1;
    not_blank(value.trim().trim_matches('\'').trim_matches('"'))
}

fn not_blank(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_values_in_an_env_file() {
        let text = "# A=no\n#A=no\n A = 'first'\nB=\"x=y==\"\nA=second\nEMPTY=\"\"\nnoise\n";
        assert_eq!(env_file_value(text, "A").as_deref(), Some("second"));
        assert_eq!(env_file_value(text, "B").as_deref(), Some("x=y=="));
        assert_eq!(env_file_value(text, "EMPTY"), None);
        assert_eq!(env_file_value(text, "MISSING"), None);
    }

    #[tokio::test]
    async fn an_unreadable_env_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_env_file(&dir.path().join("missing")).await.unwrap(), "");
        assert!(read_env_file(dir.path()).await.is_err());
    }
}
