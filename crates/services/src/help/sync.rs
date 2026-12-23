use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, anyhow};
use pgb_core::i18n::{fa, tr};
use pgb_domain::models::AppFile;
use pgb_domain::pyfmt::fmt_fixed;
use pgb_domain::repo::{app_files, help_buttons, log_channels};
use pgb_telegram::{FileMessage, FileSource, ParseMode, TextMessage};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::github::{ReleaseDownloads, fetch_latest_release_github, fetch_latest_release_github_targets};
use super::targets::{DownloadTarget, get_download_targets};
use crate::Ctx;
use pgb_core::HTTP_USER_AGENT as USER_AGENT;

const APP_FILES_LOG_TYPE: &str = "app_files";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default)]
pub struct CapturedStatus(pub Arc<Mutex<Option<String>>>);

impl CapturedStatus {
    fn set(&self, text: String) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
    }
}

fn url_basename(url: &str) -> String {
    let (scheme, rest) = match url.split_once(':') {
        Some((scheme, rest))
            if !scheme.is_empty()
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) =>
        {
            (scheme.to_ascii_lowercase(), rest)
        }
        _ => (String::new(), url),
    };
    let rest = match rest.strip_prefix("//") {
        Some(after) => &after[after.find(['/', '?', '#']).unwrap_or(after.len())..],
        None => rest,
    };
    let rest = rest.split('#').next().unwrap_or("");
    let mut path = rest.split('?').next().unwrap_or("");
    let uses_params = matches!(
        scheme.as_str(),
        "" | "ftp"
            | "hdl"
            | "prospero"
            | "http"
            | "imap"
            | "https"
            | "shttp"
            | "rtsp"
            | "rtsps"
            | "rtspu"
            | "sip"
            | "sips"
            | "mms"
            | "sftp"
            | "tel"
    );
    if uses_params {
        let last_slash = path.rfind('/').unwrap_or(0);
        if let Some(index) = path[last_slash..].find(';') {
            path = &path[..last_slash + index];
        }
    }
    path.rsplit('/').next().unwrap_or("").to_string()
}

async fn remove_if_exists(path: &Path) {
    if tokio::fs::try_exists(path).await.unwrap_or(false) {
        let _ = tokio::fs::remove_file(path).await;
    }
}

async fn stream_to_file(url: &str, path: &Path) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(DOWNLOAD_TIMEOUT)
        .read_timeout(DOWNLOAD_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(20))
        .build()?;
    let mut response = client.get(url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!(
            "HTTP {} {} for url '{url}'",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        ));
    }
    let mut file = tokio::fs::File::create(path).await?;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

async fn download_and_upload_to_channel(
    ctx: &Ctx,
    file_url: &str,
    chat_id: i64,
    caption: Option<&str>,
    reply_to: Option<i64>,
) -> anyhow::Result<i32> {
    let file_name = url_basename(file_url);
    let result = async {
        if file_name.is_empty() {
            return Err(anyhow!("No such file or directory: ''"));
        }
        let path: PathBuf = ctx.app.config.project_root.join(&file_name);
        stream_to_file(file_url, &path).await?;
        let mut message = FileMessage::new(
            FileSource::Path(path.clone()),
            caption.unwrap_or_default(),
            ParseMode::CustomMarkdown,
        );
        message.reply_to = reply_to.filter(|topic| *topic != 0).map(|topic| topic as i32);
        let sent = ctx
            .tg
            .send_file(chat_id, &message)
            .await?
            .ok_or_else(|| anyhow!("Telegram returned no message for the uploaded file"))?;
        tokio::fs::remove_file(&path).await?;
        Ok(sent)
    }
    .await;
    if let Err(err) = &result {
        tracing::error!("Error downloading/uploading file to channel: {err}");
        if !file_name.is_empty() {
            remove_if_exists(&ctx.app.config.project_root.join(&file_name)).await;
        }
    }
    result
}

struct AppSpec {
    key: String,
    repo_owner: String,
    repo_name: String,
    categories: Value,
    targets: Vec<DownloadTarget>,
    display_name: String,
}

#[derive(Default)]
struct SyncStats {
    total_files: usize,
    success: usize,
    errors: usize,
    skipped: usize,
    messages: Vec<String>,
}

fn summary(stats: &SyncStats) -> String {
    let mut text = tr(
        "app_files.summary",
        &[
            ("total", &stats.total_files),
            ("downloaded", &stats.success),
            ("skipped", &stats.skipped),
            ("errors", &stats.errors),
        ],
    );
    if !stats.messages.is_empty() {
        text.push_str(fa("app_files.errors_title"));
        for err in stats.messages.iter().take(10) {
            text.push_str(err);
            text.push('\n');
        }
        if stats.messages.len() > 10 {
            text.push_str(&tr(
                "app_files.more_errors",
                &[("count", &(stats.messages.len() - 10))],
            ));
        }
    }
    text
}

async fn delete_status(ctx: &Ctx, chat_id: i64, message_id: i32) {
    let _ = ctx.tg.delete_messages(chat_id, &[message_id], true).await;
}

pub async fn run_admin_app_files_sync(ctx: &Ctx, status: &CapturedStatus) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(destination) = log_channels::get_log_channel_destination(db, APP_FILES_LOG_TYPE)
        .await
        .context("reading the app files log channel")?
    else {
        status.set(tr("app_files.channel_missing", &[]));
        return Ok(());
    };
    let log_chat_id = destination.chat_id;
    let log_topic_id = destination.topic_id.filter(|topic| *topic != 0);

    let mut apps: Vec<AppSpec> = Vec::new();
    for app in help_buttons::download_app_get_all(db, true).await {
        let Some(key) = app.callback_key.clone() else {
            continue;
        };
        let spec = AppSpec {
            key: key.clone(),
            repo_owner: app.repo_owner.clone().unwrap_or_else(|| "None".into()),
            repo_name: app.repo_name.clone().unwrap_or_else(|| "None".into()),
            categories: app
                .categories
                .clone()
                .filter(pgb_domain::db::json_truthy)
                .unwrap_or_else(|| Value::Object(Default::default())),
            targets: get_download_targets(&app)?,
            display_name: app.button_text.clone().unwrap_or_else(|| "None".into()),
        };
        match apps.iter_mut().find(|existing| existing.key == key) {
            Some(existing) => *existing = spec,
            None => apps.push(spec),
        }
    }
    if apps.is_empty() {
        status.set(tr("app_files.no_apps", &[]));
        return Ok(());
    }

    let token = ctx.app.config.github_token.expose().to_string();
    let mut stats = SyncStats::default();
    let mut last_status_message: Option<i32> = None;
    let total_apps = apps.len();
    for (index, app) in apps.iter().enumerate() {
        let outcome = sync_app(
            ctx,
            app,
            index + 1,
            total_apps,
            status,
            &token,
            (log_chat_id, log_topic_id),
            &mut stats,
            &mut last_status_message,
        )
        .await;
        if let Err(err) = outcome {
            stats.errors += 1;
            stats.messages.push(format!("❌ {}: {err}", app.display_name));
            tracing::error!("Error updating app {}: {err}", app.key);
        }
    }
    status.set(summary(&stats));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn sync_app(
    ctx: &Ctx,
    app: &AppSpec,
    position: usize,
    total_apps: usize,
    status: &CapturedStatus,
    token: &str,
    (log_chat_id, log_topic_id): (i64, Option<i64>),
    stats: &mut SyncStats,
    last_status_message: &mut Option<i32>,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let display_name = &app.display_name;
    status.set(tr(
        "app_files.progress",
        &[
            ("app", display_name),
            ("position", &position),
            ("total", &total_apps),
        ],
    ));

    let result: Option<(String, ReleaseDownloads)> = if app.targets.is_empty() {
        fetch_latest_release_github(&app.repo_owner, &app.repo_name, Some(&app.categories), token).await?
    } else {
        fetch_latest_release_github_targets(&app.repo_owner, &app.repo_name, &app.targets, token).await?
    };
    let Some((tag_name, downloads)) = result else {
        stats
            .messages
            .push(tr("app_files.github_failed", &[("app", display_name)]));
        stats.errors += 1;
        return Ok(());
    };
    if downloads.is_empty() {
        stats
            .messages
            .push(tr("app_files.no_files", &[("app", display_name)]));
        stats.errors += 1;
        return Ok(());
    }

    let existing_files = app_files::get_app_files_by_key(db, &app.key).await?;
    let existing_by_name =
        |name: &str| -> Option<&AppFile> { existing_files.iter().rev().find(|file| file.file_name == name) };
    let mut touched = 0usize;
    for (_, files) in &downloads {
        for (file_name, url, size_mb) in files {
            stats.total_files += 1;
            let existing = existing_by_name(file_name);
            if existing.is_some_and(|file| file.tag_name.as_deref() == Some(tag_name.as_str())) {
                stats.skipped += 1;
                touched += 1;
                continue;
            }
            let outcome = upload_one(
                ctx,
                app,
                (file_name, url, *size_mb),
                &tag_name,
                existing,
                (log_chat_id, log_topic_id),
                last_status_message,
            )
            .await;
            match outcome {
                Ok(()) => {
                    stats.success += 1;
                    touched += 1;
                }
                Err(err) => {
                    stats.errors += 1;
                    stats
                        .messages
                        .push(format!("❌ {display_name} - {file_name}: {err}"));
                    tracing::error!("Error updating app file {}/{file_name}: {err}", app.key);
                    if let Some(message_id) = *last_status_message {
                        delete_status(ctx, log_chat_id, message_id).await;
                    }
                }
            }
        }
    }

    if touched > 0 {
        let removed = app_files::delete_app_files_by_key_except_tag(db, &app.key, &tag_name).await?;
        if removed > 0 {
            tracing::info!(
                "Removed {removed} old app file record(s) for {} (kept {tag_name})",
                app.key
            );
        }
    }
    Ok(())
}

async fn upload_one(
    ctx: &Ctx,
    app: &AppSpec,
    (file_name, url, size_mb): (&str, &str, f64),
    tag_name: &str,
    existing: Option<&AppFile>,
    (log_chat_id, log_topic_id): (i64, Option<i64>),
    last_status_message: &mut Option<i32>,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let mut notice = TextMessage::new(
        tr("app_files.downloading", &[("file", &file_name)]),
        ParseMode::CustomMarkdown,
    );
    notice.reply_to = log_topic_id.map(|topic| topic as i32);
    let notice_id = ctx
        .tg
        .send_message(log_chat_id, &notice)
        .await?
        .ok_or_else(|| anyhow!("Telegram returned no message for the download notice"))?;
    *last_status_message = Some(notice_id);

    let caption = format!(
        "📦 {} - {file_name}\n🏷️ Tag: {tag_name}\n💾 Size: {} MB",
        app.display_name,
        fmt_fixed(size_mb, 2)
    );
    let sent = download_and_upload_to_channel(ctx, url, log_chat_id, Some(&caption), log_topic_id).await;
    delete_status(ctx, log_chat_id, notice_id).await;
    let sent = i64::from(sent?);

    match existing {
        Some(file) => {
            app_files::update_app_file(db, file.id, Some(sent), None, None, Some(tag_name), Some(size_mb))
                .await?;
        }
        None => {
            app_files::create_app_file(
                db,
                &app.key,
                file_name,
                url,
                sent,
                log_chat_id,
                log_topic_id,
                Some(tag_name),
                Some(size_mb),
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn download_and_upload(ctx: &Ctx, file_location: &str, chat_id: i64) -> anyhow::Result<()> {
    let file_name = url_basename(file_location);
    let result = async {
        if file_name.is_empty() {
            return Err(anyhow!("No such file or directory: ''"));
        }
        let path: PathBuf = ctx.app.config.project_root.join(&file_name);
        stream_to_file(file_location, &path).await?;
        let message = FileMessage::new(
            FileSource::Path(path.clone()),
            "@BuyV2rayBot",
            ParseMode::CustomMarkdown,
        );
        ctx.tg.send_file(chat_id, &message).await?;
        tokio::fs::remove_file(&path).await?;
        Ok(())
    }
    .await;
    if let Err(err) = &result {
        tracing::error!("Error downloading/uploading file: {err}");
        if !file_name.is_empty() {
            remove_if_exists(&ctx.app.config.project_root.join(&file_name)).await;
        }
    }
    result
}
