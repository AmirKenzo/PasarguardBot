use std::collections::HashMap;

use chrono::{DateTime, Timelike, Utc};
use chrono_tz::Asia::Tehran;
use pgb_core::time::now_secs;
use pgb_domain::language::user_language;
use pgb_domain::models::consts::bot_reseller::RESELLER_ACTIVE;
use pgb_domain::models::{BotReseller, BotResellerUser};
use pgb_domain::repo::bot_reseller::{self as repo, GB};
use pgb_panel::models::{UserResponse, UserStatus};

use super::users::expire_timestamp;
use super::{notify, panel as panel_api};
use crate::Ctx;
use crate::panels::load_panel;

const TEXT_KEY: &str = "bot_reseller_renewals_due";
const FROM_HOUR: u32 = 10;
const UNTIL_HOUR: u32 = 21;
const WAIT_FOR_PANEL_HOUR: u32 = 13;
const DAY: i64 = 86_400;
const LOW_DAYS: i64 = 3;
const LOW_PERCENT: i64 = 85;
const MAX_NAMES: usize = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Low,
    Ended,
}

struct Due {
    stage: Stage,
    expire: i64,
    limit: i64,
    seconds_left: Option<i64>,
    bytes_left: Option<i64>,
}

impl Due {
    fn mark(&self) -> String {
        let stage = match self.stage {
            Stage::Low => "low",
            Stage::Ended => "ended",
        };
        format!("{stage}:{}:{}", self.expire, self.limit)
    }
}

fn due(user: &BotResellerUser, panel_user: &UserResponse, now: i64) -> Option<Due> {
    if user.disabled_by.is_some() {
        return None;
    }
    let expire = expire_timestamp(panel_user);
    let limit = panel_user.data_limit.unwrap_or(0);
    let ended = |seconds_left, bytes_left| {
        Some(Due {
            stage: Stage::Ended,
            expire: expire.unwrap_or(0),
            limit,
            seconds_left,
            bytes_left,
        })
    };
    match panel_user.status {
        UserStatus::Expired => return ended(Some(0), None),
        UserStatus::Limited => return ended(None, Some(0)),
        UserStatus::Active => {}
        _ => return None,
    }
    let seconds_left = expire
        .map(|expire| (expire - now).max(0))
        .filter(|left| *left <= LOW_DAYS * DAY);
    let used = panel_user.used_traffic;
    let bytes_left = (limit > 0 && i128::from(used) * 100 >= i128::from(limit) * i128::from(LOW_PERCENT))
        .then(|| (limit - used).max(0));
    if seconds_left.is_none() && bytes_left.is_none() {
        return None;
    }
    Some(Due {
        stage: Stage::Low,
        expire: expire.unwrap_or(0),
        limit,
        seconds_left,
        bytes_left,
    })
}

fn say(ctx: &Ctx, lang: &str, entry: &str, values: &[pgb_core::i18n::Placeholder<'_>]) -> String {
    ctx.app
        .i18n
        .t(&format!("bot_reseller_renewals.{entry}"), Some(lang), values)
}

fn describe(ctx: &Ctx, lang: &str, item: &Due) -> String {
    if item.stage == Stage::Ended {
        let entry = if item.seconds_left.is_some() {
            "time_ended"
        } else {
            "volume_ended"
        };
        return say(ctx, lang, entry, &[]);
    }
    let mut parts = Vec::new();
    if let Some(seconds) = item.seconds_left {
        let days = seconds / DAY;
        parts.push(match days {
            0 => say(ctx, lang, "last_day", &[]),
            1 => say(ctx, lang, "one_day", &[]),
            _ => say(ctx, lang, "days_left", &[("days", &days)]),
        });
    }
    if let Some(bytes) = item.bytes_left {
        let gb = format!("{:.1}", bytes as f64 / GB as f64);
        parts.push(say(
            ctx,
            lang,
            "volume_left",
            &[("gb", &gb.trim_end_matches(".0"))],
        ));
    }
    parts.join(&say(ctx, lang, "separator", &[]))
}

fn alert_lines(ctx: &Ctx, lang: &str, items: &[(&BotResellerUser, Due)]) -> String {
    let mut lines: Vec<String> = items
        .iter()
        .take(MAX_NAMES)
        .map(|(user, item)| {
            let entry = match item.stage {
                Stage::Low => "low",
                Stage::Ended => "ended",
            };
            say(
                ctx,
                lang,
                entry,
                &[("name", &user.display_name), ("left", &describe(ctx, lang, item))],
            )
        })
        .collect();
    if items.len() > MAX_NAMES {
        lines.push(say(ctx, lang, "more", &[("count", &(items.len() - MAX_NAMES))]));
    }
    lines.join("\n")
}

async fn read_live(
    ctx: &Ctx,
    users: &[BotResellerUser],
) -> anyhow::Result<(HashMap<i64, UserResponse>, bool)> {
    let mut by_panel: HashMap<i64, Vec<&BotResellerUser>> = HashMap::new();
    for user in users {
        by_panel.entry(user.panel_code).or_default().push(user);
    }
    let mut live = HashMap::new();
    let mut complete = true;
    for (code, panel_users) in by_panel {
        let Some(mut panel) = load_panel(ctx, code).await? else {
            complete = false;
            continue;
        };
        let ids: Vec<i64> = panel_users.iter().map(|user| user.panel_user_id).collect();
        let (mut found, failed) = panel_api::fetch_users(ctx, &mut panel, &ids, false).await;
        complete &= failed.is_empty();
        for user in panel_users {
            if let Some(panel_user) = found
                .remove(&user.panel_user_id)
                .filter(|panel_user| panel_api::is_same_user(user, panel_user))
            {
                live.insert(user.id, panel_user);
            }
        }
    }
    Ok((live, complete))
}

async fn check(ctx: &Ctx, reseller: &BotReseller, today: &str, hour: u32, now: i64) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let users = repo::list_users(db, reseller.id, None).await?;
    let (live, complete) = read_live(ctx, &users).await?;
    if !complete && hour < WAIT_FOR_PANEL_HOUR {
        return Ok(false);
    }

    let mut fresh: Vec<(&BotResellerUser, Due)> = Vec::new();
    let mut renewed: Vec<i64> = Vec::new();
    for user in &users {
        let Some(panel_user) = live.get(&user.id) else {
            continue;
        };
        match due(user, panel_user, now) {
            Some(item) if user.renew_alerted.as_deref() != Some(item.mark().as_str()) => {
                fresh.push((user, item));
            }
            Some(_) => {}
            // Someone switched off keeps their mark: they were not renewed.
            None if user.renew_alerted.is_some() && user.disabled_by.is_none() => {
                renewed.push(user.id);
            }
            None => {}
        }
    }
    repo::set_renew_alerted(db, &renewed, None).await?;
    // Saved before sending: a crash in between loses one message instead of repeating it.
    let saved = repo::update_reseller(db, reseller.id, vec![("renew_checked_day", today.into())]).await;
    if !saved || fresh.is_empty() {
        return Ok(false);
    }
    fresh.sort_by_key(|(_, item)| item.stage);
    let lang = user_language(&ctx.app, reseller.telegram_id).await;
    let sent = notify::notify_reseller(
        ctx,
        reseller.telegram_id,
        TEXT_KEY,
        true,
        &[
            ("count", fresh.len().to_string()),
            ("list", alert_lines(ctx, lang, &fresh)),
        ],
    )
    .await;
    if sent {
        // Users behind "and N more" were not named, so they stay new for the next day.
        for (user, item) in fresh.iter().take(MAX_NAMES) {
            repo::set_renew_alerted(db, &[user.id], Some(&item.mark())).await?;
        }
    }
    Ok(sent)
}

pub async fn run_bot_reseller_renewal_alert(ctx: &Ctx) -> anyhow::Result<()> {
    let now = now_secs();
    let Some(local) = DateTime::<Utc>::from_timestamp(now, 0).map(|at| at.with_timezone(&Tehran)) else {
        return Ok(());
    };
    let hour = local.hour();
    if !(FROM_HOUR..UNTIL_HOUR).contains(&hour) {
        return Ok(());
    }
    let today = local.format("%Y-%m-%d").to_string();
    let (mut sent, mut errors) = (0, 0);
    for reseller in repo::list_resellers(&ctx.app.db, None).await? {
        if reseller.status != RESELLER_ACTIVE
            || !reseller.renew_alerts
            || reseller.renew_checked_day.as_deref() == Some(today.as_str())
        {
            continue;
        }
        match check(ctx, &reseller, &today, hour, now).await {
            Ok(done) => sent += i64::from(done),
            Err(err) => {
                errors += 1;
                tracing::error!(
                    "bot reseller renewal alert failed reseller={}: {err:#}",
                    reseller.id
                );
            }
        }
    }
    if sent > 0 || errors > 0 {
        tracing::info!("[JOB] bot_reseller_renewal_alert | sent={sent}, errors={errors}");
    }
    Ok(())
}
