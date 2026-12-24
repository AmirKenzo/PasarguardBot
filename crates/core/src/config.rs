use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono_tz::Tz;

use crate::dotenv;
use crate::time::DEFAULT_ZONE;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "\"\"" } else { "\"***\"" })
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("required setting {0} is missing")]
    Missing(&'static str),
    #[error("setting {key} has an invalid value: {reason}")]
    Invalid { key: &'static str, reason: String },
    #[error("cannot read {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
}

#[derive(Debug, Clone)]
pub struct Config {
    pub project_root: PathBuf,

    pub log_level: String,
    pub log_dir: String,
    pub log_to_file: bool,
    pub log_format: String,
    pub log_middleware_debug: bool,
    pub log_app_max_bytes: u64,
    pub log_app_backup_count: u32,
    pub log_error_max_bytes: u64,
    pub log_error_backup_count: u32,

    pub api_id: i32,
    pub api_hash: Secret,
    pub bot_token: Secret,
    pub admin_ids: Vec<i64>,
    pub database_url: Secret,

    pub log_channel: Option<i64>,
    pub fastapi_port: Option<u16>,
    pub ssl_certfile: String,
    pub ssl_keyfile: String,
    pub bot_tag: String,
    pub admin_id_tag: String,
    pub channel_id_tag: String,
    pub tutorial_help_links: String,
    pub disable_uptime_buttons: bool,
    pub link_uptime_buttons: String,
    pub trx_testnet_mode: Option<String>,
    pub ton_testnet_mode: Option<String>,
    pub github_token: Secret,
    pub redis_url: Secret,
    pub redis_namespace_prefix: String,
    pub redis_retry_interval_seconds: f64,
    pub redis_socket_connect_timeout: f64,
    pub redis_socket_timeout: f64,
    pub sqlalchemy_pool_size: i64,
    pub sqlalchemy_max_overflow: i64,
    pub sqlalchemy_pool_timeout: u64,
    pub send_queue_enabled: bool,
    pub send_queue_delay_sec: f64,
    pub send_queue_max_len: i64,
    pub state_ttl_seconds: i64,
    pub lock_ttl_seconds: i64,
    pub callback_ttl_seconds: i64,
    pub webapp_url: String,
    pub api_docs_enabled: bool,
    pub timezone: Tz,

    pub tg_session: PathBuf,
}

impl Config {
    pub fn load() -> Result<Self, ConfigError> {
        let root = std::env::current_dir().map_err(|source| ConfigError::Io {
            path: PathBuf::from("."),
            source,
        })?;
        let env = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self::load_from(&root, env)
    }

    pub fn load_from(
        root: &Path,
        process_env: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, ConfigError> {
        let env_path = root.join(".env");
        let file_pairs = dotenv::read(&env_path).map_err(|source| ConfigError::Io {
            path: env_path.clone(),
            source,
        })?;
        let vars = Vars(dotenv::merge(file_pairs, process_env));
        let project_root = root.to_path_buf();
        let bot_token = vars.required_string("BOT_TOKEN")?;

        Ok(Self {
            log_level: vars.string("LOG_LEVEL", "INFO"),
            log_dir: vars.string("LOG_DIR", "./logs"),
            log_to_file: vars.boolean("LOG_TO_FILE", true)?,
            log_format: vars.string("LOG_FORMAT", "%(asctime)s | %(levelname)-8s | %(message)s"),
            log_middleware_debug: vars.boolean("LOG_MIDDLEWARE_DEBUG", false)?,
            log_app_max_bytes: vars.count("LOG_APP_MAX_BYTES", 5 * 1024 * 1024)?,
            log_app_backup_count: vars.count("LOG_APP_BACKUP_COUNT", 5)?,
            log_error_max_bytes: vars.count("LOG_ERROR_MAX_BYTES", 2 * 1024 * 1024)?,
            log_error_backup_count: vars.count("LOG_ERROR_BACKUP_COUNT", 3)?,
            api_id: parse_number("API_ID", &vars.required_string("API_ID")?)?,
            api_hash: Secret::new(vars.required_string("API_HASH")?),
            admin_ids: parse_admin_ids(&vars.required_string("ADMIN_ID")?)?,
            database_url: Secret::new(vars.required_string("SQLALCHEMY_DATABASE_URL")?),

            log_channel: vars.optional("LOG_CHANNEL")?,
            fastapi_port: vars.optional("FASTAPI_PORT")?,
            ssl_certfile: vars.string("SSL_CERTFILE", ""),
            ssl_keyfile: vars.string("SSL_KEYFILE", ""),
            bot_tag: vars.string("BOT_TAG", ""),
            admin_id_tag: vars.string("ADMIN_ID_TAG", ""),
            channel_id_tag: vars.string("CHANNEL_ID_TAG", ""),
            tutorial_help_links: vars.string("TUTORIAL_HELP_LINKS", "https://t.me/"),
            disable_uptime_buttons: vars.boolean("DISABLE_UPTIME_BUTTONS", true)?,
            link_uptime_buttons: vars.string("LINK_UPTIME_BUTTONS", "https://t.me/"),
            trx_testnet_mode: vars.not_blank("TRX_TESTNET_MODE"),
            ton_testnet_mode: vars.not_blank("TON_TESTNET_MODE"),
            github_token: Secret::new(vars.string("GITHUB_TOKEN", "")),
            redis_url: Secret::new(vars.string("REDIS_URL", "redis://localhost:6161")),
            redis_namespace_prefix: vars
                .string("REDIS_NAMESPACE_PREFIX", "pasarguardbot:mainbot")
                .trim()
                .to_string(),
            redis_retry_interval_seconds: vars.nonzero_seconds("REDIS_RETRY_INTERVAL_SECONDS", 10.0)?,
            redis_socket_connect_timeout: vars.nonzero_seconds("REDIS_SOCKET_CONNECT_TIMEOUT", 2.0)?,
            redis_socket_timeout: vars.seconds("REDIS_SOCKET_TIMEOUT", 0.0)?,
            sqlalchemy_pool_size: vars.number("SQLALCHEMY_POOL_SIZE", 20)?,
            sqlalchemy_max_overflow: vars.number("SQLALCHEMY_MAX_OVERFLOW", 30)?,
            sqlalchemy_pool_timeout: vars.count("SQLALCHEMY_POOL_TIMEOUT", 30)?,
            send_queue_enabled: vars.boolean("SEND_QUEUE_ENABLED", false)?,
            send_queue_delay_sec: vars.seconds("SEND_QUEUE_DELAY_SEC", 1.0)?,
            send_queue_max_len: vars.number("SEND_QUEUE_MAX_LEN", 10_000)?,
            state_ttl_seconds: vars.number("STATE_TTL_SECONDS", 86_400)?,
            lock_ttl_seconds: vars.number("LOCK_TTL_SECONDS", 300)?,
            callback_ttl_seconds: vars.number("CALLBACK_TTL_SECONDS", 3_600)?,
            webapp_url: vars.string("WEBAPP_URL", ""),
            api_docs_enabled: vars.boolean("API_DOCS_ENABLED", false)?,
            timezone: vars.timezone("TIMEZONE")?,

            tg_session: project_root.join("sessions").join(session_file(&bot_token)),

            bot_token: Secret::new(bot_token),
            project_root,
        })
    }

    pub fn env_file(&self) -> PathBuf {
        self.project_root.join(".env")
    }

    pub fn create_folders(&self) -> std::io::Result<()> {
        for folder in [&self.log_dir, "sessions", "data/pwa_icons"] {
            std::fs::create_dir_all(self.project_root.join(folder))?;
        }
        Ok(())
    }
}

// Telethon only writes `*.session` and `*.session-journal`, so its login survives next to this file.
fn session_file(bot_token: &str) -> String {
    let bot_id: String = bot_token.chars().take_while(char::is_ascii_digit).collect();
    format!("pasarguardbot-{bot_id}.json")
}

pub fn parse_admin_ids(value: &str) -> Result<Vec<i64>, ConfigError> {
    value.split(',').map(|id| parse_number("ADMIN_ID", id)).collect()
}

pub fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" => Some(true),
        "" | "0" | "false" | "f" | "no" | "n" | "off" => Some(false),
        _ => None,
    }
}

struct Vars(HashMap<String, String>);

impl Vars {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    fn string(&self, key: &str, default: &str) -> String {
        self.get(key).unwrap_or(default).to_string()
    }

    fn not_blank(&self, key: &str) -> Option<String> {
        self.get(key)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
    }

    fn required_string(&self, key: &'static str) -> Result<String, ConfigError> {
        self.not_blank(key).ok_or(ConfigError::Missing(key))
    }

    fn optional<T: FromStr<Err: fmt::Display>>(&self, key: &'static str) -> Result<Option<T>, ConfigError> {
        self.not_blank(key).map(|raw| parse_number(key, &raw)).transpose()
    }

    fn number<T: FromStr<Err: fmt::Display>>(&self, key: &'static str, default: T) -> Result<T, ConfigError> {
        self.get(key).map_or(Ok(default), |raw| parse_number(key, raw))
    }

    fn count<T: TryFrom<i64>>(&self, key: &'static str, default: i64) -> Result<T, ConfigError> {
        T::try_from(self.number(key, default)?.max(0)).map_err(|_| ConfigError::Invalid {
            key,
            reason: "the number is too large".into(),
        })
    }

    fn seconds(&self, key: &'static str, default: f64) -> Result<f64, ConfigError> {
        let value = self.number(key, default)?;
        // Larger values would overflow a Duration.
        if value.is_finite() && value < 1e9 {
            return Ok(value);
        }
        Err(ConfigError::Invalid {
            key,
            reason: "not a usable number of seconds".into(),
        })
    }

    fn nonzero_seconds(&self, key: &'static str, default: f64) -> Result<f64, ConfigError> {
        let value = self.seconds(key, default)?;
        Ok(if value == 0.0 { default } else { value })
    }

    fn timezone(&self, key: &'static str) -> Result<Tz, ConfigError> {
        let Some(raw) = self.not_blank(key) else {
            return Ok(DEFAULT_ZONE);
        };
        raw.trim().parse().map_err(|_| ConfigError::Invalid {
            key,
            reason: format!("not a time zone name like Asia/Tehran: {raw:?}"),
        })
    }

    fn boolean(&self, key: &'static str, default: bool) -> Result<bool, ConfigError> {
        let Some(raw) = self.get(key) else {
            return Ok(default);
        };
        parse_bool(raw).ok_or_else(|| ConfigError::Invalid {
            key,
            reason: format!("not a boolean: {raw:?}"),
        })
    }
}

fn parse_number<T: FromStr<Err: fmt::Display>>(key: &'static str, raw: &str) -> Result<T, ConfigError> {
    plain_number(raw.trim())
        .parse()
        .map_err(|err: T::Err| ConfigError::Invalid {
            key,
            reason: err.to_string(),
        })
}

// Python's int() and float() also read Persian and Arabic digits and `_` between digits.
fn plain_number(text: &str) -> String {
    let digit = |c: char| match c {
        '0'..='9' => Some(c),
        '\u{6f0}'..='\u{6f9}' => char::from_digit(u32::from(c) - 0x6f0, 10),
        '\u{660}'..='\u{669}' => char::from_digit(u32::from(c) - 0x660, 10),
        _ => None,
    };
    let chars: Vec<char> = text.chars().map(|c| digit(c).unwrap_or(c)).collect();
    let is_digit = |index: Option<usize>| {
        index
            .and_then(|index| chars.get(index))
            .is_some_and(char::is_ascii_digit)
    };
    chars
        .iter()
        .enumerate()
        .filter(|(index, c)| **c != '_' || !(is_digit(index.checked_sub(1)) && is_digit(Some(index + 1))))
        .map(|(_, c)| *c)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = "API_ID=1\nAPI_HASH=hash\nBOT_TOKEN=77:token\nADMIN_ID=5, 6\n\
                           SQLALCHEMY_DATABASE_URL='mysql+asyncmy://u:p@h/d?charset=utf8mb4'\n";

    fn load_with(extra: &str, env: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), format!("{MINIMAL}{extra}")).unwrap();
        let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        Config::load_from(dir.path(), env)
    }

    fn load(extra: &str) -> Result<Config, ConfigError> {
        load_with(extra, &[])
    }

    #[test]
    fn timezone_is_tehran_unless_set() {
        assert_eq!(load("").unwrap().timezone, DEFAULT_ZONE);
        assert_eq!(load("TIMEZONE=\n").unwrap().timezone, DEFAULT_ZONE);
        let istanbul = load("TIMEZONE=Europe/Istanbul\n").unwrap();
        assert_eq!(istanbul.timezone, Tz::Europe__Istanbul);
        assert!(matches!(
            load("TIMEZONE=Tehran\n"),
            Err(ConfigError::Invalid { key: "TIMEZONE", .. })
        ));
    }

    #[test]
    fn defaults_are_the_python_ones() {
        let config = load("").unwrap();
        assert_eq!(config.admin_ids, [5, 6]);
        assert_eq!(
            config.database_url.expose(),
            "mysql+asyncmy://u:p@h/d?charset=utf8mb4"
        );
        assert_eq!(config.log_level, "INFO");
        assert_eq!(config.log_dir, "./logs");
        assert!(config.log_to_file && config.disable_uptime_buttons);
        assert!(!config.send_queue_enabled && !config.api_docs_enabled);
        assert!(!config.log_middleware_debug);
        assert_eq!(
            (config.log_app_max_bytes, config.log_app_backup_count),
            (5_242_880, 5)
        );
        assert_eq!(
            (config.log_error_max_bytes, config.log_error_backup_count),
            (2_097_152, 3)
        );
        assert_eq!((config.log_channel, config.fastapi_port), (None, None));
        assert_eq!(config.tutorial_help_links, "https://t.me/");
        assert_eq!(config.link_uptime_buttons, "https://t.me/");
        assert_eq!(config.webapp_url, "");
        assert_eq!(config.redis_url.expose(), "redis://localhost:6161");
        assert_eq!(config.redis_namespace_prefix, "pasarguardbot:mainbot");
        assert_eq!(config.redis_retry_interval_seconds, 10.0);
        assert_eq!(config.redis_socket_connect_timeout, 2.0);
        assert_eq!(
            (config.sqlalchemy_pool_size, config.sqlalchemy_max_overflow),
            (20, 30)
        );
        assert_eq!(config.sqlalchemy_pool_timeout, 30);
        assert_eq!(
            (config.send_queue_delay_sec, config.send_queue_max_len),
            (1.0, 10_000)
        );
        assert_eq!(
            (
                config.state_ttl_seconds,
                config.lock_ttl_seconds,
                config.callback_ttl_seconds
            ),
            (86_400, 300, 3_600)
        );
    }

    #[test]
    fn a_blank_value_is_not_a_missing_one() {
        let config = load(
            "REDIS_NAMESPACE_PREFIX=\nTUTORIAL_HELP_LINKS=\nLINK_UPTIME_BUTTONS=\nDISABLE_UPTIME_BUTTONS=\n\
             LOG_CHANNEL=\nFASTAPI_PORT=\nTRX_TESTNET_MODE=\nREDIS_SOCKET_CONNECT_TIMEOUT=0\n",
        )
        .unwrap();
        assert_eq!(config.redis_namespace_prefix, "");
        assert_eq!(config.tutorial_help_links, "");
        assert_eq!(config.link_uptime_buttons, "");
        assert!(!config.disable_uptime_buttons);
        assert_eq!((config.log_channel, config.fastapi_port), (None, None));
        assert_eq!(config.trx_testnet_mode, None);
        assert_eq!(config.redis_socket_connect_timeout, 2.0);
        assert!(load("STATE_TTL_SECONDS=").is_err());
        assert!(matches!(
            load("BOT_TOKEN="),
            Err(ConfigError::Missing("BOT_TOKEN"))
        ));
    }

    #[test]
    fn numbers_are_read_like_python() {
        let config =
            load("ADMIN_ID=\u{6f1}\u{6f2},+7\nLOG_APP_MAX_BYTES=1_000\nLOG_ERROR_MAX_BYTES=-1\n").unwrap();
        assert_eq!(config.admin_ids, [12, 7]);
        assert_eq!((config.log_app_max_bytes, config.log_error_max_bytes), (1000, 0));
        for bad in [
            "ADMIN_ID=1,",
            "FASTAPI_PORT=abc",
            "LOG_APP_MAX_BYTES=1__0",
            "SEND_QUEUE_ENABLED=maybe",
            "SEND_QUEUE_DELAY_SEC=inf",
            "FASTAPI_PORT=6160 # port",
        ] {
            assert!(load(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_environment_wins_even_when_blank() {
        let env = [("BOT_TAG", ""), ("FASTAPI_PORT", "7000"), ("webapp_url", "x")];
        let config = load_with("BOT_TAG=file\nFASTAPI_PORT=6160\n", &env).unwrap();
        assert_eq!(config.bot_tag, "");
        assert_eq!(config.fastapi_port, Some(7000));
        assert_eq!(config.webapp_url, "");
    }

    #[test]
    fn the_session_never_meets_the_telethon_file() {
        let config = load("TELETHON_SESSION_PATH=sessions/pasarguardbot-77").unwrap();
        let path = &config.tg_session;
        assert_eq!(path.file_name().unwrap(), "pasarguardbot-77.json");
        assert_eq!(path.parent().unwrap(), config.project_root.join("sessions"));
    }

    #[test]
    fn folders_are_created() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), MINIMAL).unwrap();
        let config = Config::load_from(dir.path(), []).unwrap();
        config.create_folders().unwrap();
        config.create_folders().unwrap();
        for folder in ["logs", "sessions", "data/pwa_icons"] {
            assert!(dir.path().join(folder).is_dir(), "{folder}");
        }
    }

    #[test]
    fn debug_hides_secrets() {
        let text = format!("{:?}", load("").unwrap());
        assert!(!text.contains("77:token") && !text.contains("u:p@h"));
    }
}
