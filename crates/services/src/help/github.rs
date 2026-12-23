use std::time::Duration;

use pgb_core::i18n::fa;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;

use super::targets::{DownloadTarget, TargetError, find_target_for_file};
use pgb_core::HTTP_USER_AGENT as USER_AGENT;

const API_TIMEOUT: Duration = Duration::from_secs(10);

pub type ReleaseFile = (String, String, f64);
pub type ReleaseDownloads = Vec<(String, Vec<ReleaseFile>)>;

#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    #[error("unexpected GitHub release payload: {0}")]
    Payload(String),
    #[error(transparent)]
    Target(#[from] TargetError),
}

fn api_headers(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/vnd.github.v3+json"));
    if !token.is_empty()
        && let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {token}"))
    {
        value.set_sensitive(true);
        headers.insert(AUTHORIZATION, value);
    }
    headers
}

fn status_error(status: reqwest::StatusCode, url: &str) -> String {
    let kind = match status.as_u16() {
        100..=199 => "Informational response",
        300..=399 => "Redirect response",
        400..=499 => "Client error",
        _ => "Server error",
    };
    let reason = status.canonical_reason().unwrap_or("");
    format!("{kind} '{} {reason}' for url '{url}'", status.as_u16())
}

async fn fetch_latest_release(repo_owner: &str, repo_name: &str, token: &str) -> Option<Value> {
    let url = format!("https://api.github.com/repos/{repo_owner}/{repo_name}/releases/latest");
    let result: Result<Value, String> = async {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(API_TIMEOUT)
            .read_timeout(API_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| err.to_string())?;
        let response = client
            .get(&url)
            .headers(api_headers(token))
            .send()
            .await
            .map_err(|err| err.to_string())?;
        if !response.status().is_success() {
            return Err(status_error(response.status(), &url));
        }
        response.json::<Value>().await.map_err(|err| err.to_string())
    }
    .await;
    match result {
        Ok(release) => Some(release),
        Err(err) => {
            tracing::error!("GitHub latest release request failed for {repo_owner}/{repo_name}: {err}");
            None
        }
    }
}

fn as_str<'a>(value: &'a Value, key: &str) -> Result<&'a Value, GithubError> {
    value
        .get(key)
        .ok_or_else(|| GithubError::Payload(format!("missing {key:?}")))
}

fn size_mb(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0) / (1024.0 * 1024.0)
}

fn lower(text: &str) -> String {
    text.to_lowercase()
}

fn platform_extra() -> [(&'static str, &'static [&'static str]); 10] {
    [
        ("linux", &["linux", "deb", "rpm", "AppImage"]),
        (fa("app_files.linux"), &["linux", "deb", "rpm", "AppImage"]),
        ("mac", &["macos", "mac", "dmg", "pkg"]),
        (fa("app_files.mac"), &["macos", "mac", "dmg", "pkg"]),
        ("windows", &["windows", "exe", "msix"]),
        (fa("app_files.windows"), &["windows", "exe", "msix"]),
        ("android", &["android", "apk"]),
        (fa("app_files.android"), &["android", "apk"]),
        ("ios", &["ios", "ipa"]),
        ("universal", &["universal"]),
    ]
}

fn category_order() -> [&'static str; 10] {
    [
        "windows",
        fa("app_files.windows"),
        "linux",
        fa("app_files.linux"),
        "mac",
        fa("app_files.mac"),
        "android",
        fa("app_files.android"),
        "ios",
        "universal",
    ]
}

fn default_categories() -> Vec<(String, Vec<String>)> {
    [
        ("Android", &["arm64", "arm7", "x86_64", "apk"][..]),
        ("Windows", &["zip", "exe", "msix"][..]),
        ("Linux", &["AppImage", "deb", "rpm"][..]),
        ("Mac", &["dmg", "pkg"][..]),
        ("iOS", &["ipa"][..]),
        ("Universal", &["universal"][..]),
    ]
    .iter()
    .map(|(name, keywords)| (name.to_string(), keywords.iter().map(|k| k.to_string()).collect()))
    .collect()
}

fn expand_keywords(category: &str, mut keywords: Vec<String>) -> Vec<String> {
    let lowered = lower(category);
    if let Some((_, extra)) = platform_extra().iter().find(|(key, _)| lowered.contains(key)) {
        keywords.extend(extra.iter().map(|k| k.to_string()));
    }
    let mut unique: Vec<String> = Vec::new();
    for keyword in keywords {
        if !unique.contains(&keyword) {
            unique.push(keyword);
        }
    }
    unique
}

fn keyword_list(value: &Value) -> Result<Vec<String>, GithubError> {
    let items: Vec<Value> = match value {
        Value::Array(items) => items.clone(),
        Value::Object(map) => map.keys().cloned().map(Value::String).collect(),
        Value::String(text) => text.chars().map(|c| Value::String(c.into())).collect(),
        _ => {
            return Err(GithubError::Payload("category keywords are not iterable".into()));
        }
    };
    items
        .into_iter()
        .map(|item| match item {
            Value::String(text) => Ok(text),
            _ => Err(GithubError::Payload("category keyword is not a string".into())),
        })
        .collect()
}

pub async fn fetch_latest_release_github(
    repo_owner: &str,
    repo_name: &str,
    custom_categories: Option<&Value>,
    token: &str,
) -> Result<Option<(String, ReleaseDownloads)>, GithubError> {
    let categories: Vec<(String, Vec<String>)> = match custom_categories {
        None => default_categories(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, keywords)| Ok((name.clone(), keyword_list(keywords)?)))
            .collect::<Result<_, GithubError>>()?,
        Some(_) => return Err(GithubError::Payload("categories is not a mapping".into())),
    };
    let categories: Vec<(String, Vec<String>)> = categories
        .into_iter()
        .map(|(name, keywords)| {
            let expanded = expand_keywords(&name, keywords);
            (name, expanded)
        })
        .collect();

    let Some(release) = fetch_latest_release(repo_owner, repo_name, token).await else {
        return Ok(None);
    };

    let sort_key = |name: &str| {
        let lowered = lower(name);
        category_order()
            .iter()
            .position(|marker| lowered.contains(marker))
            .unwrap_or(999)
    };
    let mut sorted: Vec<usize> = (0..categories.len()).collect();
    sorted.sort_by_key(|index| sort_key(&categories[*index].0));

    let mut downloads: Vec<(String, Vec<ReleaseFile>)> = categories
        .iter()
        .map(|(name, _)| (name.clone(), Vec::new()))
        .collect();
    let assets = as_str(&release, "assets")?
        .as_array()
        .ok_or_else(|| GithubError::Payload("assets is not a list".into()))?;
    for asset in assets {
        let file_name = as_str(asset, "name")?
            .as_str()
            .ok_or_else(|| GithubError::Payload("asset name is not a string".into()))?
            .to_string();
        let url = as_str(asset, "browser_download_url")?
            .as_str()
            .unwrap_or_default()
            .to_string();
        let size = size_mb(Some(as_str(asset, "size")?));
        let lowered = lower(&file_name);
        for index in &sorted {
            let (_, keywords) = &categories[*index];
            if keywords.iter().any(|keyword| lowered.contains(&lower(keyword))) {
                downloads[*index].1.push((file_name.clone(), url.clone(), size));
                break;
            }
        }
    }
    downloads.retain(|(_, files)| !files.is_empty());
    let tag = tag_name(&release)?;
    Ok(Some((tag, downloads)))
}

fn tag_name(release: &Value) -> Result<String, GithubError> {
    match as_str(release, "tag_name")? {
        Value::String(tag) => Ok(tag.clone()),
        other => Ok(crate::pyval::py_str(other)),
    }
}

pub fn build_github_downloads_by_targets(
    assets: &[Value],
    targets: &[DownloadTarget],
) -> Vec<(String, Vec<ReleaseFile>)> {
    let mut downloads: Vec<(String, Vec<ReleaseFile>)> = Vec::new();
    for target in targets {
        if !downloads.iter().any(|(id, _)| *id == target.id) {
            downloads.push((target.id.clone(), Vec::new()));
        }
    }
    let mut assigned: Vec<String> = Vec::new();
    for asset in assets {
        let file_name = asset
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if file_name.is_empty() || assigned.contains(&file_name) {
            continue;
        }
        let Some(target) = find_target_for_file(&file_name, targets) else {
            continue;
        };
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let size = size_mb(asset.get("size"));
        if let Some((_, files)) = downloads.iter_mut().find(|(id, _)| *id == target.id) {
            files.push((file_name.clone(), url, size));
        }
        assigned.push(file_name);
    }
    downloads.retain(|(_, files)| !files.is_empty());
    downloads
}

pub async fn fetch_latest_release_github_targets(
    repo_owner: &str,
    repo_name: &str,
    targets: &[DownloadTarget],
    token: &str,
) -> Result<Option<(String, ReleaseDownloads)>, GithubError> {
    if targets.is_empty() {
        return Ok(None);
    }
    let Some(release) = fetch_latest_release(repo_owner, repo_name, token).await else {
        return Ok(None);
    };
    let assets: &[Value] = release
        .get("assets")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let by_id = build_github_downloads_by_targets(assets, targets);
    if by_id.is_empty() {
        return Ok(None);
    }
    let mut display: Vec<(String, Vec<ReleaseFile>)> = Vec::new();
    for target in targets {
        let Some((_, files)) = by_id.iter().find(|(id, _)| *id == target.id) else {
            continue;
        };
        let label = if target.button_text.is_empty() {
            target.id.clone()
        } else {
            target.button_text.clone()
        };
        match display.iter_mut().find(|(existing, _)| *existing == label) {
            Some(entry) => entry.1 = files.clone(),
            None => display.push((label, files.clone())),
        }
    }
    if display.is_empty() {
        return Ok(None);
    }
    Ok(Some((tag_name(&release)?, display)))
}

pub async fn fetch_latest_release_assets(
    repo_owner: &str,
    repo_name: &str,
    token: &str,
) -> Option<(String, Vec<Value>)> {
    let release = fetch_latest_release(repo_owner, repo_name, token).await?;
    let tag = release
        .get("tag_name")
        .filter(|tag| pgb_domain::db::json_truthy(tag))
        .map(crate::pyval::py_str)
        .unwrap_or_default();
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some((tag, assets))
}
