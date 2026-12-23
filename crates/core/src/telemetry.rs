use std::fmt;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use chrono::Local;
use tokio_util::sync::CancellationToken;
use tracing::level_filters::LevelFilter;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

use crate::config::Config;
use crate::logfile::RotatingFile;

const OWN_TARGETS: [&str; 3] = ["pgb_", "pasarguardbot", "middleware.logging"];
const REDACTED: &str = "***";
const MIN_SECRET_LEN: usize = 8;

static SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub type Shutdown = CancellationToken;

pub fn init_logging(config: &Config) {
    redact(config.api_hash.expose());
    redact(config.github_token.expose());
    // The part before the colon is the public bot id. Without it the URL-encoded token matches too.
    redact(config.bot_token.expose().rsplit(':').next().unwrap_or_default());

    let format: Arc<str> = config.log_format.as_str().into();
    let mut layers = vec![line_layer(io::stderr, LevelFilter::TRACE, &format)];
    if config.log_to_file {
        let dir = config.project_root.join(&config.log_dir);
        let files = [
            (
                "app.log",
                config.log_app_max_bytes,
                config.log_app_backup_count,
                LevelFilter::INFO,
            ),
            (
                "error.log",
                config.log_error_max_bytes,
                config.log_error_backup_count,
                LevelFilter::ERROR,
            ),
        ];
        for (name, max_bytes, backups, level) in files {
            match RotatingFile::open(dir.join(name), max_bytes, backups) {
                Ok(file) => layers.push(line_layer(Mutex::new(file), level, &format)),
                Err(err) => eprintln!("cannot open {name} in {}: {err}", dir.display()),
            }
        }
    }
    let _ = tracing_subscriber::registry()
        .with(layers)
        .with(targets(&config.log_level))
        .try_init();
}

fn redact(secret: &str) {
    if secret.len() >= MIN_SECRET_LEN {
        SECRETS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(secret.to_owned());
    }
}

fn scrub(line: &str) -> String {
    SECRETS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .fold(line.to_owned(), |line, secret| line.replace(secret, REDACTED))
}

fn targets(level: &str) -> Targets {
    let level = parse_level(level);
    Targets::new()
        .with_default(level.min(LevelFilter::WARN))
        .with_targets(OWN_TARGETS.map(|target| (target, level)))
}

fn parse_level(name: &str) -> LevelFilter {
    match name.trim().to_ascii_uppercase().as_str() {
        "DEBUG" | "NOTSET" => LevelFilter::DEBUG,
        "WARNING" | "WARN" => LevelFilter::WARN,
        "ERROR" | "CRITICAL" | "FATAL" => LevelFilter::ERROR,
        _ => LevelFilter::INFO,
    }
}

fn line_layer<S, W>(writer: W, level: LevelFilter, format: &Arc<str>) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .event_format(LineFormat(Arc::clone(format)))
        .with_writer(Redacting(writer))
        .with_filter(level)
        .boxed()
}

struct LineFormat(Arc<str>);

impl<S, N> FormatEvent<S, N> for LineFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut message = String::new();
        context.format_fields(Writer::new(&mut message), event)?;
        let metadata = event.metadata();
        writeln!(writer, "{}", render(&self.0, metadata, &message))
    }
}

fn render(format: &str, metadata: &Metadata<'_>, message: &str) -> String {
    let mut rest = if format.is_empty() { "%(message)s" } else { format };
    let mut line = String::new();
    while let Some((before, field)) = rest.split_once("%(") {
        line.push_str(before);
        let Some((name, after)) = field.split_once(')') else {
            line.push_str("%(");
            rest = field;
            continue;
        };
        let width_len = after
            .find(|c: char| c.is_ascii_alphabetic())
            .unwrap_or(after.len());
        let (width, after) = after.split_at(width_len);
        let value = record_value(name, metadata, message);
        let columns: i32 = width.parse().unwrap_or(0);
        let size = columns.unsigned_abs() as usize;
        line.push_str(&if columns < 0 {
            format!("{value:<size$}")
        } else {
            format!("{value:>size$}")
        });
        rest = after.get(1..).unwrap_or_default();
    }
    line + rest
}

fn record_value(name: &str, metadata: &Metadata<'_>, message: &str) -> String {
    match name {
        "message" => message.to_owned(),
        "asctime" => Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "levelname" => match *metadata.level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARNING",
            Level::INFO => "INFO",
            Level::DEBUG | Level::TRACE => "DEBUG",
        }
        .to_owned(),
        "name" => metadata.target().to_owned(),
        "filename" => metadata
            .file()
            .and_then(|path| path.rsplit(['/', '\\']).next())
            .unwrap_or_default()
            .to_owned(),
        "lineno" => metadata.line().unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

struct Redacting<W>(W);

impl<'a, W: MakeWriter<'a>> MakeWriter<'a> for Redacting<W> {
    type Writer = Redacting<W::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        Redacting(self.0.make_writer())
    }
}

// Safe only because the formatter writes each line in one call; a split secret would get through.
impl<W: Write> Write for Redacting<W> {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        self.0
            .write_all(scrub(&String::from_utf8_lossy(line)).as_bytes())?;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_get_their_levels_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let env = [
            ("API_ID", "1"),
            ("API_HASH", "0123456789abcdef"),
            ("BOT_TOKEN", "77:SECRET-token"),
            ("ADMIN_ID", "5"),
            ("SQLALCHEMY_DATABASE_URL", "mysql://a/b"),
        ];
        let config = Config::load_from(dir.path(), env.map(|(k, v)| (k.to_string(), v.to_string()))).unwrap();
        config.create_folders().unwrap();
        init_logging(&config);
        tracing::debug!("debug line");
        tracing::info!(user_id = 5, "calling /bot77%3ASECRET-token/getMe");
        tracing::error!("bad hash 0123456789abcdef");
        tracing::info!(target: "sqlx::query", "library info");
        tracing::warn!(target: "grammers_mtsender", "library warning");
        tracing::info!(target: "middleware.logging", "one update");

        let app = std::fs::read_to_string(dir.path().join("logs/app.log")).unwrap();
        let errors = std::fs::read_to_string(dir.path().join("logs/error.log")).unwrap();
        assert!(app.contains("| INFO     | calling /bot77%3A***/getMe user_id=5\n"));
        assert!(app.contains("| WARNING  | library warning\n"));
        assert!(app.contains("| INFO     | one update\n"));
        assert!(!app.contains("library info") && !app.contains("debug line"));
        assert_eq!(errors.lines().count(), 1);
        assert!(errors.ends_with("| ERROR    | bad hash ***\n"));
    }

    #[test]
    fn follows_the_configured_format() {
        use tracing::Callsite as _;

        let callsite = tracing::callsite! {
            name: "test",
            kind: tracing::metadata::Kind::EVENT,
            level: Level::WARN,
            fields: message
        };
        let line = |format| render(format, callsite.metadata(), "hi %(name)s");
        assert_eq!(line("[%(levelname)-8s] %(message)s!"), "[WARNING ] hi %(name)s!");
        assert_eq!(
            line("%(filename)s %(name)s"),
            "telemetry.rs pgb_core::telemetry::tests"
        );
        assert!(!line("%(lineno)d").contains('%'));
        assert_eq!(line("100% %(levelname)8s"), "100%  WARNING");
        assert_eq!(line(""), "hi %(name)s");
    }

    #[test]
    fn unknown_level_means_info() {
        assert_eq!(parse_level("warning"), LevelFilter::WARN);
        assert_eq!(parse_level("loud"), LevelFilter::INFO);
    }
}
