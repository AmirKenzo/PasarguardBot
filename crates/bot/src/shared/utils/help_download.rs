use pgb_core::i18n::tr;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, anyhow};
use grammers_tl_types as tl;
use pgb_domain::db::json_truthy;
use pgb_domain::models::AppFile;
use pgb_domain::pyfmt::{fmt_fixed, py_strip};
use pgb_domain::repo::{app_files, help_buttons};
use pgb_services::Ctx;
use pgb_services::help::{
    DownloadTarget, ReleaseFile, categories_to_targets, download_and_upload, fetch_latest_release_github,
    fetch_latest_release_github_targets, get_download_targets, matches_file_pattern, target_by_id,
};
use pgb_services::theme::catalog::{LegacyApp, legacy_apps};
use pgb_telegram::{ParseMode, TextMessage};
use regex::Regex;
use serde_json::{Map, Value};

use crate::keyboards::common::{help_button_style, styled_callback_button};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::registry::static_text;

pub const BACK_TO_HELP_DATA: &[u8] = b"backTOhelp";

pub const APP_NOT_FOUND: &str = "help.app_not_found";
pub const CUSTOM_MESSAGE_ERROR: &str = "help.custom_text_error";
pub const DOWNLOAD_UNAVAILABLE: &str = "help.download_unavailable";
pub const APP_LIST_ERROR: &str = "help.app_list_error";
const NO_DEFAULT_FILE: &str = "help.no_default_file";
const GITHUB_ERROR: &str = "help.github_error";
const FILE_NOT_FOUND: &str = "help.file_not_found";
const DOWNLOAD_ERROR: &str = "help.download_error";
const NO_STORED_FILES: &str = "help.no_stored_files";
const SEND_FILES_ERROR: &str = "help.send_files_error";
const INVALID_CATEGORY: &str = "help.invalid_category";
const SENDING_FILES: &str = "help.sending_file";
const TARGET_NOT_FOUND: &str = "help.target_not_found";
const NOT_STORED_YET: &str = "help.not_stored_yet";
const STORAGE_FORWARD_FAILED: &str = "help.storage_failed";
const STORED_TAG_FALLBACK: &str = "help.stored_tag";
const FORWARD_PAUSE: Duration = Duration::from_millis(500);

pub const IOS_APP_URLS: [(&str, &str); 2] = [
    (
        "streisand",
        "https://apps.apple.com/us/app/streisand/id6450534064",
    ),
    ("fairvpn", "https://apps.apple.com/us/app/fair-vpn/id1533873488"),
];

pub fn ios_app_url(app_key: &str) -> Option<&'static str> {
    IOS_APP_URLS
        .iter()
        .find(|(key, _)| *key == app_key)
        .map(|(_, url)| *url)
}

pub fn legacy_app(app_key: &str) -> Option<&'static LegacyApp> {
    legacy_apps().iter().find(|app| app.key == app_key)
}

pub fn processing_callbacks() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(Debug, Clone)]
pub struct HelpAppConfig {
    pub repo_owner: Option<String>,
    pub repo_name: Option<String>,
    pub categories: Value,
    pub download_targets: Option<Vec<DownloadTarget>>,
    pub display_name: Option<String>,
    pub default_file: Option<String>,
    pub ios_url: Option<String>,
}

impl HelpAppConfig {
    fn from_legacy(app: &LegacyApp) -> Self {
        Self {
            repo_owner: Some(app.repo_owner.clone()),
            repo_name: Some(app.repo_name.clone()),
            categories: app.categories.clone(),
            download_targets: None,
            display_name: app.display_name.clone(),
            default_file: app.default_file.clone(),
            ios_url: None,
        }
    }

    fn owner(&self) -> &str {
        self.repo_owner.as_deref().unwrap_or("None")
    }

    fn name(&self) -> &str {
        self.repo_name.as_deref().unwrap_or("None")
    }

    fn display_name(&self, app_key: &str) -> String {
        self.display_name
            .clone()
            .unwrap_or_else(|| py_title(&app_key.replace('_', " ")))
    }

    fn categories_or_none(&self) -> Option<&Value> {
        Some(&self.categories).filter(|categories| json_truthy(categories))
    }

    pub fn targets(&self) -> anyhow::Result<Vec<DownloadTarget>> {
        match &self.download_targets {
            Some(targets) if !targets.is_empty() => Ok(targets.clone()),
            _ => Ok(categories_to_targets(&self.categories)?),
        }
    }
}

fn py_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_cased = false;
    for ch in text.chars() {
        if previous_cased {
            out.extend(ch.to_lowercase());
        } else {
            out.extend(ch.to_uppercase());
        }
        previous_cased = ch.is_alphabetic();
    }
    out
}

fn truthy(text: Option<&str>) -> bool {
    text.is_some_and(|text| !text.is_empty())
}

fn stored_categories(categories: Option<&Value>) -> Value {
    categories
        .filter(|categories| json_truthy(categories))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

pub enum ResolvedHelpApp {
    CustomMessage(String),
    App { config: HelpAppConfig, from_db: bool },
    NotFound,
}

pub async fn resolve_help_app(ctx: &Ctx, app_key: &str) -> anyhow::Result<ResolvedHelpApp> {
    if let Some(app) = help_buttons::download_app_get_by_callback_key(&ctx.app.db, app_key).await {
        let custom = app.custom_message.clone().filter(|text| !text.is_empty());
        if let Some(custom) = custom
            && !(truthy(app.repo_owner.as_deref()) && truthy(app.repo_name.as_deref()))
        {
            return Ok(ResolvedHelpApp::CustomMessage(custom));
        }
        let config = HelpAppConfig {
            download_targets: Some(get_download_targets(&app)?),
            repo_owner: app.repo_owner,
            repo_name: app.repo_name,
            categories: stored_categories(app.categories.as_ref()),
            display_name: Some(app.button_text.unwrap_or_else(|| "None".into())),
            default_file: app.default_file,
            ios_url: app.ios_url.filter(|url| !url.is_empty()),
        };
        return Ok(ResolvedHelpApp::App {
            config,
            from_db: true,
        });
    }
    Ok(match legacy_app(app_key) {
        Some(app) => ResolvedHelpApp::App {
            config: HelpAppConfig::from_legacy(app),
            from_db: false,
        },
        None => ResolvedHelpApp::NotFound,
    })
}

fn first_category_pattern(categories: &Value) -> anyhow::Result<Option<String>> {
    if !json_truthy(categories) {
        return Ok(None);
    }
    let first = match categories {
        Value::Object(map) => map.values().next(),
        _ => None,
    }
    .ok_or_else(|| anyhow!("categories is not a mapping"))?;
    let pattern = match first {
        Value::Array(items) => items.first().ok_or_else(|| anyhow!("StopIteration"))?,
        Value::String(text) => {
            let ch = text.chars().next().ok_or_else(|| anyhow!("StopIteration"))?;
            return Ok(Some(ch.to_string()));
        }
        Value::Object(map) => {
            let key = map.keys().next().ok_or_else(|| anyhow!("StopIteration"))?;
            return Ok(Some(key.clone()));
        }
        other => return Err(anyhow!("'{other}' object is not iterable")),
    };
    match pattern {
        Value::String(text) => Ok(Some(text.clone())),
        other => Err(anyhow!(
            "'in <string>' requires string as left operand, not {other}"
        )),
    }
}

pub async fn get_app_config(ctx: &Ctx, app_key: &str) -> anyhow::Result<Option<HelpAppConfig>> {
    if let Some(app) = help_buttons::download_app_get_by_callback_key(&ctx.app.db, app_key).await {
        let categories = stored_categories(app.categories.as_ref());
        let default_file = match app.default_file.clone().filter(|file| !file.is_empty()) {
            Some(file) => Some(file),
            None => first_category_pattern(&categories)?,
        };
        return Ok(Some(HelpAppConfig {
            download_targets: Some(get_download_targets(&app)?),
            repo_owner: app.repo_owner,
            repo_name: app.repo_name,
            categories,
            display_name: Some(app.button_text.unwrap_or_else(|| "None".into())),
            default_file,
            ios_url: None,
        }));
    }
    Ok(legacy_app(app_key).map(HelpAppConfig::from_legacy))
}

fn version_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\d+").expect("valid regex"))
}

fn normalize_release_tag(tag: Option<&str>) -> Vec<u128> {
    let Some(tag) = tag.filter(|tag| !tag.is_empty()) else {
        return vec![0];
    };
    let cleaned = py_strip(tag).trim_start_matches(['v', 'V']);
    let parts: Vec<u128> = version_regex()
        .find_iter(cleaned)
        .map(|part| part.as_str().parse().unwrap_or(u128::MAX))
        .collect();
    if parts.is_empty() { vec![0] } else { parts }
}

pub fn compare_release_tags(left: Option<&str>, right: Option<&str>) -> i32 {
    let (left, right) = (normalize_release_tag(left), normalize_release_tag(right));
    match left.cmp(&right) {
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Less => -1,
    }
}

fn tag_of(file: &AppFile) -> Option<&str> {
    file.tag_name.as_deref().filter(|tag| !tag.is_empty())
}

pub fn resolve_latest_stored_tag(files: &[AppFile]) -> Option<String> {
    let mut tagged = files.iter().filter_map(tag_of);
    let mut latest = tagged.next()?;
    for tag in tagged {
        if compare_release_tags(Some(tag), Some(latest)) > 0 {
            latest = tag;
        }
    }
    Some(latest.to_string())
}

pub fn filter_latest_version_files(files: &[AppFile]) -> Vec<AppFile> {
    let Some(first) = files.first() else {
        return Vec::new();
    };
    if let Some(latest) = resolve_latest_stored_tag(files) {
        let latest_only: Vec<AppFile> = files
            .iter()
            .filter(|file| file.tag_name.as_deref() == Some(latest.as_str()))
            .cloned()
            .collect();
        if !latest_only.is_empty() {
            return latest_only;
        }
    }
    vec![first.clone()]
}

pub fn prefer_default_files(records: Vec<AppFile>, default_file: Option<&str>) -> Vec<AppFile> {
    let Some(default_file) = default_file.filter(|file| !file.is_empty()) else {
        return records;
    };
    if records.len() <= 1 {
        return records;
    }
    let matched: Vec<AppFile> = records
        .iter()
        .filter(|file| file.file_name.contains(default_file))
        .cloned()
        .collect();
    if matched.len() <= 1 {
        return if matched.is_empty() { records } else { matched };
    }
    let non_fdroid: Vec<AppFile> = matched
        .iter()
        .filter(|file| !file.file_name.to_lowercase().contains("fdroid"))
        .cloned()
        .collect();
    if non_fdroid.is_empty() {
        matched
    } else {
        non_fdroid
    }
}

pub fn target_download_button(app_key: &str, target: &DownloadTarget) -> InlineButton {
    let text = if target.button_text.is_empty() {
        static_text("help.get_button")
    } else {
        target.button_text.as_str()
    };
    let text = py_strip(text);
    let data = format!("Download_{app_key}_t_{}", target.id);
    match help_button_style(target.button_style.as_deref(), target.button_icon) {
        Some(style) => styled_callback_button(text, data, Some(style)),
        None => InlineButton::inline(text, data),
    }
}

pub fn build_downloads_from_db(
    files: &[AppFile],
    targets: &[DownloadTarget],
) -> (Option<String>, Vec<(String, Vec<ReleaseFile>)>) {
    let files = filter_latest_version_files(files);
    if files.is_empty() || targets.is_empty() {
        return (None, Vec::new());
    }
    let record = |file: &AppFile| {
        (
            file.file_name.clone(),
            file.file_url.clone(),
            file.file_size_mb.unwrap_or(0.0),
        )
    };

    let mut tag_name = resolve_latest_stored_tag(&files);
    let mut downloads: Vec<(String, Vec<ReleaseFile>)> = Vec::new();
    let mut assigned: HashSet<&str> = HashSet::new();
    for target in targets {
        let mut matched = Vec::new();
        for file in &files {
            if assigned.contains(file.file_name.as_str()) {
                continue;
            }
            if target
                .patterns
                .iter()
                .any(|pattern| matches_file_pattern(&file.file_name, pattern))
            {
                matched.push(record(file));
                assigned.insert(file.file_name.as_str());
            }
        }
        if !matched.is_empty() {
            match downloads.iter_mut().find(|(id, _)| *id == target.id) {
                Some(entry) => entry.1 = matched,
                None => downloads.push((target.id.clone(), matched)),
            }
        }
    }

    if downloads.is_empty() {
        downloads.push((targets[0].id.clone(), files.iter().map(record).collect()));
        if tag_name.is_none() {
            tag_name = files[0].tag_name.clone();
        }
    }
    (tag_name, downloads)
}

fn files_for<'a>(downloads: &'a [(String, Vec<ReleaseFile>)], key: &str) -> Option<&'a [ReleaseFile]> {
    downloads
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, files)| files.as_slice())
}

async fn prune_outdated_stored_files(ctx: &Ctx, app_key: &str) -> anyhow::Result<Vec<AppFile>> {
    let db = &ctx.app.db;
    let mut stored = app_files::get_app_files_by_key(db, app_key).await?;
    let tags: HashSet<&str> = stored.iter().filter_map(tag_of).collect();
    if tags.len() > 1
        && let Some(latest) = resolve_latest_stored_tag(&stored)
    {
        let removed = app_files::delete_app_files_by_key_except_tag(db, app_key, &latest).await?;
        if removed != 0 {
            tracing::info!(
                "Auto-removed {removed} outdated app file record(s) for {app_key} (kept {latest})"
            );
            stored = app_files::get_app_files_by_key(db, app_key).await?;
        }
    }
    Ok(stored)
}

fn github_token(ctx: &Ctx) -> &str {
    ctx.app.config.github_token.expose()
}

async fn github_newer_than_stored(
    ctx: &Ctx,
    app: &HelpAppConfig,
    stored_tag: Option<&str>,
) -> anyhow::Result<Option<String>> {
    if !truthy(stored_tag) || !truthy(app.repo_owner.as_deref()) || !truthy(app.repo_name.as_deref()) {
        return Ok(None);
    }
    let release = fetch_latest_release_github(
        app.owner(),
        app.name(),
        app.categories_or_none(),
        github_token(ctx),
    )
    .await?;
    Ok(release
        .map(|(tag, _)| tag)
        .filter(|tag| compare_release_tags(Some(tag), stored_tag) > 0))
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppListView {
    CustomMessage { text: String, buttons: InlineRows },
    NotFound,
    Unavailable,
    List { text: String, buttons: InlineRows },
    Failed,
}

fn back_to_help_rows() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back_plain", &[]),
        BACK_TO_HELP_DATA,
    )]]
}

pub async fn app_list_view(ctx: &Ctx, app_key: &str) -> anyhow::Result<AppListView> {
    let (app, from_db) = match resolve_help_app(ctx, app_key).await? {
        ResolvedHelpApp::CustomMessage(text) => {
            return Ok(AppListView::CustomMessage {
                text,
                buttons: back_to_help_rows(),
            });
        }
        ResolvedHelpApp::NotFound => return Ok(AppListView::NotFound),
        ResolvedHelpApp::App { config, from_db } => (config, from_db),
    };
    match build_app_list(ctx, app_key, &app, from_db).await {
        Ok(view) => Ok(view),
        Err(err) => {
            tracing::error!("Error in send_app_list: {err}");
            Ok(AppListView::Failed)
        }
    }
}

async fn build_app_list(
    ctx: &Ctx,
    app_key: &str,
    app: &HelpAppConfig,
    from_db: bool,
) -> anyhow::Result<AppListView> {
    let display_name = app.display_name(app_key);
    let targets = app.targets()?;
    let stored_files = prune_outdated_stored_files(ctx, app_key).await?;
    let (stored_tag, mut downloads) = build_downloads_from_db(&stored_files, &targets);
    let from_stored = !downloads.is_empty();
    let mut github_newer_tag: Option<String> = None;

    let tag_name = if downloads.is_empty() {
        let result = if targets.is_empty() {
            fetch_latest_release_github(
                app.owner(),
                app.name(),
                app.categories_or_none(),
                github_token(ctx),
            )
            .await?
        } else {
            fetch_latest_release_github_targets(app.owner(), app.name(), &targets, github_token(ctx)).await?
        };
        let Some((tag, release_downloads)) = result else {
            return Ok(AppListView::Unavailable);
        };
        if release_downloads.is_empty() {
            return Ok(AppListView::Unavailable);
        }
        downloads = release_downloads;
        tag
    } else {
        github_newer_tag = github_newer_than_stored(ctx, app, stored_tag.as_deref()).await?;
        stored_tag
            .clone()
            .filter(|tag| !tag.is_empty())
            .unwrap_or_else(|| tr(STORED_TAG_FALLBACK, &[]))
    };

    let mut message = if from_stored {
        let mut text = tr(
            "help.stored_version",
            &[("app", &display_name), ("tag", &tag_name)],
        );
        if let Some(newer) = &github_newer_tag {
            text.push_str(&tr(
                "help.newer_on_github",
                &[("newer", &newer), ("tag", &tag_name)],
            ));
        }
        text
    } else {
        tr(
            "help.latest_release",
            &[("app", &display_name), ("tag", &tag_name)],
        )
    };

    for target in &targets {
        let key = if from_stored {
            target.id.as_str()
        } else {
            target.button_text.as_str()
        };
        let Some(files) = files_for(&downloads, key).filter(|files| !files.is_empty()) else {
            continue;
        };
        let label = if target.button_text.is_empty() {
            &target.id
        } else {
            &target.button_text
        };
        message.push_str(&format!("**{label}**:\n"));
        for (file_name, url, size) in files {
            let size = fmt_fixed(*size, 2);
            if from_stored {
                message.push_str(&format!("  📄 `{file_name}` - {size}MB\n"));
            } else {
                message.push_str(&tr(
                    "help.file_line",
                    &[("name", &file_name), ("size", &size), ("url", &url)],
                ));
            }
        }
        message.push_str("━━━━━━━━━━━━━\n");
    }

    if from_stored {
        message.push_str(&tr("help.stored_hint", &[]));
    } else {
        message.push_str(&tr("help.ask_admin_hint", &[]));
    }

    if from_db && let Some(ios_url) = &app.ios_url {
        message.push_str(&tr("help.ios_link", &[("url", &ios_url)]));
        message.push_str("━━━━━━━━━━━━━\n");
    }

    message.push_str(&tr(
        "help.github_link",
        &[("owner", &app.owner()), ("repo", &app.name())],
    ));

    let mut buttons = InlineRows::new();
    if from_stored {
        for target in &targets {
            if files_for(&downloads, &target.id).is_some_and(|files| !files.is_empty()) {
                buttons.push(vec![target_download_button(app_key, target)]);
            }
        }
    }
    buttons.extend(back_to_help_rows());

    Ok(AppListView::List {
        text: message,
        buttons,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadEvent {
    pub chat_id: i64,
    pub sender_id: i64,
    pub message_id: i32,
    pub callback_query_id: Option<i64>,
}

impl DownloadEvent {
    fn is_callback(&self) -> bool {
        self.callback_query_id.is_some()
    }

    async fn answer(&self, ctx: &Ctx, text: &str, alert: bool) -> anyhow::Result<()> {
        let query_id = self
            .callback_query_id
            .context("only callback queries can be answered")?;
        ctx.tg
            .invoke(tl::functions::messages::SetBotCallbackAnswer {
                alert,
                query_id,
                message: Some(text.to_string()),
                url: None,
                cache_time: 0,
            })
            .await?;
        Ok(())
    }

    async fn respond(&self, ctx: &Ctx, text: &str) -> anyhow::Result<Option<i32>> {
        let message = TextMessage::new(text, ParseMode::CustomMarkdown);
        Ok(ctx.tg.send_message(self.chat_id, &message).await?)
    }

    async fn delete_origin(&self, ctx: &Ctx) {
        let _ = ctx
            .tg
            .delete_messages(self.chat_id, &[self.message_id], true)
            .await;
    }

    async fn notify(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        if self.is_callback() {
            self.answer(ctx, text, true).await
        } else {
            self.respond(ctx, text).await.map(drop)
        }
    }
}

async fn forward_stored_file(ctx: &Ctx, to_user: i64, file: &AppFile) -> anyhow::Result<()> {
    let to_peer = ctx.tg.resolve_peer(to_user).await?;
    let from_peer = ctx.tg.resolve_peer(file.chat_id).await?;
    let message_id = i32::try_from(file.message_id).context("stored message id out of range")?;
    ctx.tg
        .invoke(tl::functions::messages::ForwardMessages {
            silent: false,
            background: false,
            with_my_score: false,
            drop_author: true,
            drop_media_captions: false,
            noforwards: false,
            allow_paid_floodskip: false,
            from_ephemeral: false,
            from_peer,
            id: vec![message_id],
            random_id: vec![rand::random()],
            to_peer,
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        })
        .await?;
    Ok(())
}

async fn send_stored_files(ctx: &Ctx, event: &DownloadEvent, files: &[AppFile]) -> usize {
    event.delete_origin(ctx).await;
    let mut sent = 0;
    for file in files {
        match forward_stored_file(ctx, event.sender_id, file).await {
            Ok(()) => {
                sent += 1;
                tokio::time::sleep(FORWARD_PAUSE).await;
            }
            Err(err) => tracing::error!("Error sending file {}: {err}", file.file_name),
        }
    }
    sent
}

fn pick_default_file(latest: &[AppFile], default_file: &str) -> Option<AppFile> {
    let preferred = prefer_default_files(latest.to_vec(), Some(default_file));
    preferred
        .iter()
        .find(|file| file.file_name.contains(default_file))
        .or_else(|| preferred.first())
        .or_else(|| latest.first())
        .cloned()
}

pub async fn download_app_file(ctx: &Ctx, event: &DownloadEvent, app_key: &str) -> anyhow::Result<()> {
    let Some(app) = get_app_config(ctx, app_key).await? else {
        return event.notify(ctx, static_text(APP_NOT_FOUND)).await;
    };
    let result = send_default_file(ctx, event, app_key, &app).await;
    if let Err(err) = &result {
        tracing::error!("Error in download_app_file: {err}");
    }
    result
}

async fn send_default_file(
    ctx: &Ctx,
    event: &DownloadEvent,
    app_key: &str,
    app: &HelpAppConfig,
) -> anyhow::Result<()> {
    let display_name = app.display_name(app_key);
    let default_file = match app.default_file.clone().filter(|file| !file.is_empty()) {
        Some(file) => Some(file),
        None => first_category_pattern(&app.categories)?,
    };
    let Some(default_file) = default_file else {
        return event.notify(ctx, static_text(NO_DEFAULT_FILE)).await;
    };

    let all_files = app_files::get_app_files_by_key(&ctx.app.db, app_key).await?;
    let latest = filter_latest_version_files(&all_files);
    let success = tr("help.app_sent", &[("app", &display_name)]);

    if let Some(file) = pick_default_file(&latest, &default_file) {
        let sent = async {
            event.delete_origin(ctx).await;
            forward_stored_file(ctx, event.sender_id, &file).await?;
            event.respond(ctx, &success).await?;
            anyhow::Ok(())
        }
        .await;
        match sent {
            Ok(()) => return Ok(()),
            Err(err) => tracing::error!("Error sending pre-uploaded file: {err}"),
        }
    }

    let Value::Object(categories) = &app.categories else {
        return Err(anyhow!("categories is not a mapping"));
    };
    let (first_name, first_keywords) = categories.iter().next().ok_or_else(|| anyhow!("StopIteration"))?;
    let mut single = Map::new();
    single.insert(first_name.clone(), first_keywords.clone());
    let release = fetch_latest_release_github(
        app.owner(),
        app.name(),
        Some(&Value::Object(single)),
        github_token(ctx),
    )
    .await?;
    let Some((_, downloads)) = release else {
        return event.notify(ctx, static_text(GITHUB_ERROR)).await;
    };
    let download_url = downloads
        .iter()
        .flat_map(|(_, files)| files)
        .find(|(file_name, _, _)| file_name.contains(&default_file))
        .map(|(_, url, _)| url.clone());
    let Some(download_url) = download_url else {
        return event.notify(ctx, static_text(FILE_NOT_FOUND)).await;
    };

    event.delete_origin(ctx).await;
    let progress = event
        .respond(ctx, &tr("help.downloading", &[("app", &display_name)]))
        .await?;
    let delivered = async {
        download_and_upload(ctx, &download_url, event.chat_id).await?;
        if let Some(progress) = progress {
            ctx.tg.delete_messages(event.chat_id, &[progress], true).await?;
        }
        event.respond(ctx, &success).await?;
        anyhow::Ok(())
    }
    .await;
    if let Err(err) = delivered {
        tracing::error!("Error downloading app file: {err}");
        if let Some(progress) = progress {
            let _ = ctx.tg.delete_messages(event.chat_id, &[progress], true).await;
        }
        event.respond(ctx, static_text(DOWNLOAD_ERROR)).await?;
    }
    Ok(())
}

pub async fn download_all_app_files(ctx: &Ctx, event: &DownloadEvent, app_key: &str) -> anyhow::Result<()> {
    let Some(app) = get_app_config(ctx, app_key).await? else {
        return event.notify(ctx, static_text(APP_NOT_FOUND)).await;
    };
    let result = async {
        let display_name = app.display_name(app_key);
        let all_files = app_files::get_app_files_by_key(&ctx.app.db, app_key).await?;
        let latest = filter_latest_version_files(&all_files);
        if latest.is_empty() {
            return event.notify(ctx, static_text(NO_STORED_FILES)).await;
        }
        let sent = send_stored_files(ctx, event, &latest).await;
        if sent > 0 {
            event
                .respond(
                    ctx,
                    &tr("help.versions_sent", &[("count", &sent), ("app", &display_name)]),
                )
                .await?;
        } else {
            event.respond(ctx, static_text(SEND_FILES_ERROR)).await?;
        }
        anyhow::Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Error in download_all_app_files: {err}");
        event.notify(ctx, static_text(SEND_FILES_ERROR)).await?;
    }
    Ok(())
}

pub async fn download_app_files_by_category(
    ctx: &Ctx,
    event: &DownloadEvent,
    app_key: &str,
    category_index: i64,
) -> anyhow::Result<()> {
    let Some(app) = get_app_config(ctx, app_key).await? else {
        return event.notify(ctx, static_text(APP_NOT_FOUND)).await;
    };
    let targets = app.targets()?;
    let target = usize::try_from(category_index)
        .ok()
        .and_then(|index| targets.get(index));
    let Some(target) = target else {
        if event.is_callback() {
            event.answer(ctx, static_text(INVALID_CATEGORY), true).await?;
        }
        return Ok(());
    };
    download_app_files_by_target(ctx, event, app_key, &target.id).await
}

pub async fn download_app_files_by_target(
    ctx: &Ctx,
    event: &DownloadEvent,
    app_key: &str,
    target_id: &str,
) -> anyhow::Result<()> {
    let Some(app) = get_app_config(ctx, app_key).await? else {
        return event.notify(ctx, static_text(APP_NOT_FOUND)).await;
    };
    if event.is_callback() {
        let _ = event.answer(ctx, static_text(SENDING_FILES), false).await;
    }
    let result = send_target_files(ctx, event, app_key, &app, target_id).await;
    if let Err(err) = result {
        tracing::error!("Error in download_app_files_by_target: {err}");
        event.notify(ctx, static_text(SEND_FILES_ERROR)).await?;
    }
    Ok(())
}

async fn send_target_files(
    ctx: &Ctx,
    event: &DownloadEvent,
    app_key: &str,
    app: &HelpAppConfig,
    target_id: &str,
) -> anyhow::Result<()> {
    let display_name = app.display_name(app_key);
    let targets = app.targets()?;
    let Some(target) = target_by_id(&targets, target_id) else {
        if event.is_callback() {
            event.answer(ctx, static_text(TARGET_NOT_FOUND), true).await?;
        }
        return Ok(());
    };

    let all_files = app_files::get_app_files_by_key(&ctx.app.db, app_key).await?;
    let latest = filter_latest_version_files(&all_files);
    if latest.is_empty() {
        return event.notify(ctx, static_text(NOT_STORED_YET)).await;
    }

    let patterns = &target.patterns;
    let mut to_send: Vec<AppFile> = latest
        .iter()
        .filter(|file| {
            patterns
                .iter()
                .any(|pattern| matches_file_pattern(&file.file_name, pattern))
        })
        .cloned()
        .collect();
    if to_send.len() > 1 && patterns.len() == 1 && patterns[0].contains('%') {
        to_send = prefer_default_files(to_send, app.default_file.as_deref());
    }

    let stored_tag = resolve_latest_stored_tag(&latest);
    let sent = send_stored_files(ctx, event, &to_send).await;
    if sent > 0 {
        let label = if target.button_text.is_empty() {
            target_id
        } else {
            target.button_text.as_str()
        };
        let text = match stored_tag {
            Some(version) => tr(
                "help.category_sent_version",
                &[
                    ("count", &sent),
                    ("label", &label),
                    ("version", &version),
                    ("app", &display_name),
                ],
            ),
            None => tr(
                "help.category_sent",
                &[("count", &sent), ("label", &label), ("app", &display_name)],
            ),
        };
        event.respond(ctx, &text).await?;
        return Ok(());
    }
    event.respond(ctx, static_text(STORAGE_FORWARD_FAILED)).await?;
    Ok(())
}
