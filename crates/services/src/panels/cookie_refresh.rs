use std::sync::Arc;
use std::time::Instant;

use pgb_core::i18n::DEFAULT_LANGUAGE;
use pgb_telegram::format::escape_html as html_escape;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::auth::{Panel, load_all_panels, refresh_panel_cookie};
use super::cookies::format_cookie_validity;
use crate::Ctx;
use crate::log_language::LogText;

const REFRESH_CONCURRENCY: usize = 5;
const LOG_TYPE_OTHER: &str = "other";

struct RefreshSummary {
    successful: Vec<(String, String)>,
    failed: Vec<(String, String, String)>,
    skipped: Vec<Panel>,
}

fn build_cookie_update_log(summary: &RefreshSummary, elapsed: f64) -> LogText {
    let success = summary.successful.len();
    let failed = summary.failed.len();
    let skipped = summary.skipped.len();
    let total = success + failed + skipped;

    let mut log = LogText::t("admin_logs.cookies_title", &[]);
    if failed == 0 && success > 0 {
        log.append(&LogText::t(
            "admin_logs.cookies_all_refreshed",
            &[("success", &success), ("total", &total)],
        ));
    } else if failed > 0 {
        log.append(&LogText::t(
            "admin_logs.cookies_result",
            &[
                ("success", &success),
                ("failed", &failed),
                ("skipped", &skipped),
                ("total", &total),
            ],
        ));
    }

    let status_line =
        |name: &str, status: &str| format!("  • {} — <i>{}</i>\n", html_escape(name), html_escape(status));

    if success > 0 {
        log.append(&LogText::t("admin_logs.cookies_refreshed_title", &[]));
        for (name, cookie) in &summary.successful {
            let validity = |lang| status_line(name, &format_cookie_validity(Some(cookie), lang));
            log.push(&validity(DEFAULT_LANGUAGE), &validity("en"));
        }
    }

    if failed > 0 {
        if success > 0 {
            log.push("\n", "\n");
        }
        log.append(&LogText::t("admin_logs.cookies_failed_title", &[]));
        for (name, address, error) in &summary.failed {
            let line = format!(
                "  • {} (<code>{}</code>)\n    └ <i>{}</i>\n",
                html_escape(name),
                html_escape(address),
                html_escape(error)
            );
            log.push(&line, &line);
        }
    }

    if skipped > 0 {
        if success > 0 || failed > 0 {
            log.push("\n", "\n");
        }
        log.append(&LogText::t("admin_logs.cookies_skipped_title", &[]));
        for panel in &summary.skipped {
            let status = |lang| status_line(panel.name(), &panel.refresh_status(lang));
            log.push(&status(DEFAULT_LANGUAGE), &status("en"));
        }
    }

    log.append(&LogText::t(
        "admin_logs.cookies_elapsed",
        &[("seconds", &format!("{elapsed:.1}"))],
    ));
    log
}

pub async fn get_cookies(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] get_cookies started");

    let panels = load_all_panels(ctx).await?;
    if panels.is_empty() {
        tracing::debug!("[JOB] get_cookies completed: 0 panels found");
        return Ok(());
    }
    tracing::debug!("[JOB] get_cookies: Processing {} panels", panels.len());

    let mut summary = RefreshSummary {
        successful: Vec::new(),
        failed: Vec::new(),
        skipped: Vec::new(),
    };
    let mut log_summary: Vec<(i64, String)> = Vec::new();
    let mut to_refresh: Vec<Panel> = Vec::new();
    for panel in panels {
        if !panel.needs_cookie_refresh() {
            let status = panel.refresh_status("en");
            tracing::debug!("[JOB] get_cookies: skipped {} — {status}", panel.code());
            log_summary.push((panel.code(), status));
            summary.skipped.push(panel);
            continue;
        }
        to_refresh.push(panel);
    }

    let semaphore = Arc::new(Semaphore::new(REFRESH_CONCURRENCY));
    let mut tasks = JoinSet::new();
    for (index, mut panel) in to_refresh.into_iter().enumerate() {
        let ctx = ctx.clone();
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let outcome = refresh_panel_cookie(&ctx, &mut panel)
                .await
                .map(|token| token.expose().to_string())
                .map_err(|err| err.to_string());
            (index, panel, outcome)
        });
    }
    let mut results = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(result) => results.push(result),
            Err(err) => tracing::error!("[JOB] get_cookies task failed: {err}"),
        }
    }
    results.sort_by_key(|(index, _, _)| *index);

    for (_, panel, outcome) in results {
        match outcome {
            Ok(token) => {
                let status = format_cookie_validity(Some(&token), "en");
                tracing::debug!("[JOB] get_cookies: refreshed {} — {status}", panel.code());
                summary.successful.push((panel.name().to_string(), token));
                log_summary.push((panel.code(), status));
            }
            Err(error) => {
                tracing::error!("[JOB] get_cookies failed for panel {}: {error}", panel.name());
                summary
                    .failed
                    .push((panel.name().to_string(), panel.base_url().to_string(), error));
            }
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    if !summary.successful.is_empty() || !summary.failed.is_empty() {
        ctx.enqueue_log_text(LOG_TYPE_OTHER, build_cookie_update_log(&summary, elapsed))
            .await;
    }

    let panels_summary = log_summary
        .iter()
        .map(|(code, status)| format!("{code}: {status}"))
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if panels_summary.is_empty() {
        String::new()
    } else {
        format!(" | {panels_summary}")
    };
    tracing::info!(
        "[JOB] get_cookies | duration={elapsed:.2}s, ok={}, fail={}, skip={}{suffix}",
        summary.successful.len(),
        summary.failed.len(),
        summary.skipped.len()
    );
    Ok(())
}
