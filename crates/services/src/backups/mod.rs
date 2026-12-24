use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, bail};
use pgb_core::i18n::{fa, tr};
use pgb_domain::repo::{log_channels, settings as settings_repo};
use pgb_telegram::{FileMessage, FileSource, ParseMode};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::Ctx;
use crate::log_language::LogText;

const BACKUP_LOG_TYPE: &str = "backup";
const DEFAULT_INTERVAL_HOURS: i64 = 24;
const DUMP_BINARIES: [&str; 2] = ["mariadb-dump", "mysqldump"];

pub fn channel_not_set() -> &'static str {
    fa("backup.channel_not_set")
}

pub struct BackupResult {
    pub ok: bool,
    pub message: String,
}

pub async fn interval_hours(ctx: &Ctx) -> i64 {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .and_then(|settings| settings.get_i64("backup_interval_hours"))
        .unwrap_or(DEFAULT_INTERVAL_HOURS)
        .max(0)
}

pub async fn channel_configured(ctx: &Ctx) -> anyhow::Result<bool> {
    Ok(
        log_channels::get_log_channel_destination(&ctx.app.db, BACKUP_LOG_TYPE)
            .await?
            .is_some(),
    )
}

struct MysqlConnection {
    host: String,
    port: u16,
    user: String,
    password: String,
    database: String,
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        out.push(escaped.unwrap_or(bytes[i]));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mysql_url(database_url: &str) -> anyhow::Result<MysqlConnection> {
    // The URL itself must stay out of the errors: it carries the database password.
    let url =
        reqwest::Url::parse(database_url).map_err(|err| anyhow::anyhow!("invalid database URL: {err}"))?;
    let scheme = url.scheme().split('+').next().unwrap_or_default();
    if !matches!(scheme, "mysql" | "mariadb") {
        bail!("Backup is only supported for MariaDB/MySQL.");
    }
    let database = percent_decode(url.path().trim_start_matches('/'));
    let host = url.host_str().unwrap_or_default().to_string();
    if host.is_empty() || database.is_empty() {
        bail!("Invalid database URL.");
    }
    Ok(MysqlConnection {
        host,
        port: url.port().unwrap_or(3306),
        user: percent_decode(url.username()),
        password: percent_decode(url.password().unwrap_or_default()),
        database,
    })
}

fn config_dir() -> PathBuf {
    std::env::var_os("PASARGUARDBOT_CONFIG_DIR")
        .map_or_else(|| PathBuf::from("/opt/pasarguardbot"), PathBuf::from)
}

fn native_socket(host: &str) -> Option<PathBuf> {
    if !matches!(host, "127.0.0.1" | "localhost") {
        return None;
    }
    let socket = config_dir().join("data/mariadb/pasarguardbot.sock");
    socket.exists().then_some(socket)
}

fn dump_command(binary: &str, connection: &MysqlConnection) -> Command {
    let mut command = Command::new(binary);
    command.arg(format!("--user={}", connection.user)).args([
        "--single-transaction",
        "--routines",
        "--triggers",
        "--hex-blob",
        "--databases",
        &connection.database,
    ]);
    match native_socket(&connection.host) {
        Some(socket) => {
            command.arg(format!("--socket={}", socket.display()));
        }
        None => {
            command.args([
                format!("--host={}", connection.host),
                format!("--port={}", connection.port),
            ]);
        }
    }
    if !connection.password.is_empty() {
        command.env("MYSQL_PWD", &connection.password);
    }
    command
}

fn dump_database(connection: &MysqlConnection, sql_path: &Path) -> anyhow::Result<()> {
    for binary in DUMP_BINARIES {
        let child = dump_command(binary, connection)
            .stdin(Stdio::null())
            .stdout(File::create(sql_path)?)
            .stderr(Stdio::piped())
            .spawn();
        let output = match child {
            Ok(child) => child.wait_with_output()?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err).context("cannot start the database dump"),
        };
        if !output.status.success() {
            bail!(
                "Database dump failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        if std::fs::metadata(sql_path)?.len() == 0 {
            bail!("Database dump file is empty.");
        }
        return Ok(());
    }
    bail!("mariadb-dump/mysqldump not found. On native installs, install the mariadb-client package.")
}

fn env_file(project_root: &Path) -> Option<PathBuf> {
    [
        PathBuf::from(".env"),
        project_root.join(".env"),
        config_dir().join(".env"),
        PathBuf::from("/app/.env"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

fn build_zip(sql_path: &Path, env_path: Option<&Path>, zip_path: &Path) -> anyhow::Result<()> {
    let options = SimpleFileOptions::default().large_file(true);
    let mut zip = ZipWriter::new(File::create(zip_path)?);
    zip.start_file("database.sql", options)?;
    std::io::copy(&mut File::open(sql_path)?, &mut zip)?;
    match env_path {
        Some(path) => {
            zip.start_file(".env", options)?;
            std::io::copy(&mut File::open(path)?, &mut zip)?;
        }
        None => tracing::warn!("[JOB] .env not found, the backup holds the database only"),
    }
    zip.finish()?.flush()?;
    Ok(())
}

fn create_backup_zip(database_url: &str, project_root: &Path, work_dir: &Path) -> anyhow::Result<PathBuf> {
    let connection = parse_mysql_url(database_url)?;
    let sql_path = work_dir.join("database.sql");
    let stamp = pgb_core::time::local_now().format("%Y%m%d-%H%M%S");
    let zip_path = work_dir.join(format!("pasarguardbot-backup-{stamp}.zip"));
    dump_database(&connection, &sql_path)?;
    build_zip(&sql_path, env_file(project_root).as_deref(), &zip_path)?;
    Ok(zip_path)
}

struct BuiltBackup {
    path: PathBuf,
    name: String,
    _work_dir: tempfile::TempDir,
}

async fn build_backup(ctx: &Ctx) -> anyhow::Result<BuiltBackup> {
    let work_dir = tempfile::Builder::new()
        .prefix("pasarguardbot-backup-")
        .tempdir()?;
    let config = ctx.app.config.clone();
    let dir = work_dir.path().to_path_buf();
    let path = tokio::task::spawn_blocking(move || {
        create_backup_zip(config.database_url.expose(), &config.project_root, &dir)
    })
    .await??;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(BuiltBackup {
        path,
        name,
        _work_dir: work_dir,
    })
}

pub async fn send_backup_to(ctx: &Ctx, chat_id: i64) -> anyhow::Result<String> {
    let backup = build_backup(ctx).await?;
    let mut message = FileMessage::new(
        FileSource::Path(backup.path.clone()),
        String::new(),
        ParseMode::Plain,
    );
    message.force_document = true;
    ctx.tg.send_file(chat_id, &message).await?;
    Ok(backup.name)
}

async fn send_backup(
    ctx: &Ctx,
    trigger: &str,
    chat_id: i64,
    topic_id: Option<i64>,
) -> anyhow::Result<Option<f64>> {
    let backup = build_backup(ctx).await?;
    let size_mb = std::fs::metadata(&backup.path)?.len() as f64 / (1024.0 * 1024.0);
    let name = &backup.name;
    let caption = LogText::t(
        "admin_logs.backup",
        &[
            ("trigger", &trigger),
            ("name", name),
            ("size", &format!("{size_mb:.2}")),
        ],
    );
    let mut message = FileMessage::new(
        FileSource::Path(backup.path.clone()),
        ctx.render_log_caption(caption).await,
        ParseMode::CustomMarkdown,
    );
    message.force_document = true;
    message.reply_to = topic_id
        .filter(|topic| *topic != 0)
        .and_then(|topic| i32::try_from(topic).ok());
    let Err(err) = ctx.tg.send_file(chat_id, &message).await else {
        return Ok(Some(size_mb));
    };
    tracing::error!("Error sending log message for {BACKUP_LOG_TYPE}: {err}");
    let Some(log_channel) = ctx.app.config.log_channel else {
        return Ok(None);
    };
    if let Err(err) = ctx.tg.send_file(log_channel, &message).await {
        tracing::error!("Error in fallback log sending: {err}");
        return Ok(None);
    }
    Ok(Some(size_mb))
}

pub async fn run_backup_and_send(ctx: &Ctx, trigger: &str) -> anyhow::Result<BackupResult> {
    let Some(destination) = log_channels::get_log_channel_destination(&ctx.app.db, BACKUP_LOG_TYPE).await?
    else {
        return Ok(BackupResult {
            ok: false,
            message: channel_not_set().to_string(),
        });
    };
    let sent = send_backup(ctx, trigger, destination.chat_id, destination.topic_id).await;
    let ok = matches!(sent, Ok(Some(_)));
    let message = match sent {
        Ok(Some(size_mb)) => tr("backup.sent", &[("size", &format!("{size_mb:.2}"))]),
        Ok(None) => tr("backup.not_sent", &[]),
        Err(err) => {
            tracing::error!("[JOB] Backup failed: {err:#}");
            format!("❌ Backup failed: {err:#}")
        }
    };
    Ok(BackupResult { ok, message })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_url_is_split_and_decoded() {
        let parsed =
            parse_mysql_url("mysql+asyncmy://bot:p%40ss%2F1@db.local:3307/pasar?x=1").expect("valid url");
        assert_eq!(parsed.host, "db.local");
        assert_eq!(parsed.port, 3307);
        assert_eq!(parsed.user, "bot");
        assert_eq!(parsed.password, "p@ss/1");
        assert_eq!(parsed.database, "pasar");
        assert!(parse_mysql_url("sqlite:///bot.db").is_err());
    }

    #[test]
    fn zip_holds_the_dump_and_the_env_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let sql = dir.path().join("dump.sql");
        let env = dir.path().join("env");
        std::fs::write(&sql, "SELECT 1;").expect("write dump");
        std::fs::write(&env, "A=1").expect("write env");
        let target = dir.path().join("out.zip");
        build_zip(&sql, Some(&env), &target).expect("build zip");
        let mut archive = zip::ZipArchive::new(File::open(&target).expect("open zip")).expect("read zip");
        assert_eq!(archive.len(), 2);
        for (name, content) in [("database.sql", "SELECT 1;"), (".env", "A=1")] {
            let entry = archive.by_name(name).expect("zip entry");
            assert_eq!(std::io::read_to_string(entry).expect("entry text"), content);
        }
    }
}
