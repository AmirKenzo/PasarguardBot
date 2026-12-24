use chrono::Local;
use pgb_core::i18n::tr;
use pgb_core::time::{local_now, local_time};
use pgb_domain::format::dates::{DateInput, time_date};
use pgb_domain::models::DiscountCode;
use pgb_domain::pyfmt::{float_repr, py_round, py_round_ndigits};
use pgb_domain::repo::discount_codes::{
    DiscountStatistics, discount_get_by_code, get_all_discount_codes, get_discount_statistics,
};
use pgb_services::Ctx;
use pgb_services::billing::sticky_discount::{
    count_sticky_assigned_users, count_sticky_users_for_code, format_discount_deep_links_text,
    get_sticky_assignment_stats,
};
use rand::Rng;

use super::keyboards::{self, BACK_TO_DISCOUNT_LIST, BACK_TO_DISCOUNT_MENU};
use super::states::DISCOUNT_CREATION_KEYS;
use crate::framework::{CallbackEvent, EventCommon, MessageEvent, SendBuilder};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::admin::admin_home::get_bot_username;
use crate::state;

#[derive(Clone, Copy)]
pub enum Target<'a> {
    Edit(&'a CallbackEvent),
    Respond(&'a MessageEvent),
}

impl Target<'_> {
    pub fn ctx(&self) -> &Ctx {
        match self {
            Self::Edit(event) => event.ctx(),
            Self::Respond(event) => event.ctx(),
        }
    }

    pub async fn send(&self, text: String, buttons: InlineRows) -> anyhow::Result<()> {
        match self {
            Self::Edit(event) => event.edit(text).buttons(buttons).await?,
            Self::Respond(event) => {
                event.respond(text).buttons(buttons).await?;
            }
        }
        Ok(())
    }
}

pub fn generate_discount_code(length: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::rng();
    (0..length)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

pub async fn clear_discount_creation_data(ctx: &Ctx, user_id: i64) {
    for key in DISCOUNT_CREATION_KEYS {
        state::delete_data(ctx, user_id, key).await;
    }
}

pub fn format_duration(seconds: i64) -> String {
    if seconds < 3600 {
        return tr("format.minutes", &[("count", &seconds.div_euclid(60))]);
    }
    if seconds < 86400 {
        return tr("format.hours", &[("count", &(seconds / 3600))]);
    }
    let days = seconds / 86400;
    let rem_hours = (seconds % 86400) / 3600;
    if rem_hours != 0 {
        tr(
            "admin_discounts.days_and_hours",
            &[("days", &days), ("hours", &rem_hours)],
        )
    } else {
        tr("format.days", &[("count", &days)])
    }
}

pub fn parse_duration_input(text: &str) -> Option<i64> {
    let raw = pgb_domain::pyfmt::py_strip(text).to_lowercase();
    if raw.is_empty() {
        return None;
    }
    if let Some(part) = raw.strip_suffix('h') {
        return crate::shared::utils::pytext::digits_to_i64(pgb_domain::pyfmt::py_strip(part))
            .map(|hours| hours * 3600);
    }
    crate::shared::utils::pytext::digits_to_i64(&raw).map(|days| days * 86400)
}

pub fn local_datetime(ts: i64, format: &str) -> String {
    match local_time(ts) {
        Some(dt) => dt.format(format).to_string(),
        None => ts.to_string(),
    }
}

fn fromtimestamp(ts: Option<i64>) -> String {
    match ts {
        Some(ts) => local_datetime(ts, "%Y-%m-%d %H:%M:%S"),
        None => "None".to_string(),
    }
}

pub fn remaining_days_label(ts: Option<i64>) -> String {
    ts.and_then(|ts| time_date(Some(DateInput::Timestamp(ts as f64))).ok())
        .map(|value| value.remaining_days)
        .unwrap_or_default()
}

pub struct CreatedSuccess<'a> {
    pub code: &'a str,
    pub is_public: Option<&'a str>,
    pub target_id: Option<&'a str>,
    pub expiration_seconds: i64,
    pub limit: i64,
    pub per_user_limit: Option<i64>,
    pub percent: i64,
}

pub fn format_created_success_message(info: &CreatedSuccess<'_>) -> String {
    let exp_ts = Local::now().timestamp() + info.expiration_seconds;
    let type_label = if info.is_public == Some("True") {
        tr("admin_discounts.public", &[])
    } else {
        tr("admin_discounts.private", &[])
    };
    let user_label = match info.target_id {
        Some(target) if info.is_public == Some("False") => target.to_string(),
        _ => tr("admin_discounts.everyone", &[]),
    };
    let duration_label = format_duration(info.expiration_seconds);
    tr(
        "admin_discounts.created",
        &[
            ("code", &info.code.to_uppercase()),
            ("type_label", &type_label),
            ("user_label", &user_label),
            ("percent", &info.percent),
            ("limit", &info.limit),
            ("user_limit", &user_limit_label(info.per_user_limit)),
            ("duration_label", &duration_label),
            ("expires_at", &local_datetime(exp_ts, "%Y-%m-%d %H:%M")),
        ],
    )
}

pub fn created_success_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_discounts.view_list_button", &[]),
            BACK_TO_DISCOUNT_LIST,
        )],
        vec![InlineButton::inline(
            tr("admin_discounts.menu_button", &[]),
            BACK_TO_DISCOUNT_MENU,
        )],
    ]
}

pub fn discount_user_label(discount: &DiscountCode) -> String {
    match discount.user_id {
        Some(user_id) if user_id != 0 => user_id.to_string(),
        _ => tr("admin_discounts.all_users", &[]),
    }
}

pub fn opt_text(value: Option<i64>) -> String {
    value.map_or_else(|| "None".to_string(), |value| value.to_string())
}

fn user_limit_label(limit: Option<i64>) -> String {
    limit.map_or_else(
        || tr("admin_discounts.no_user_limit", &[]),
        |limit| limit.to_string(),
    )
}

pub fn format_discount_info(discount: &DiscountCode) -> String {
    let kind = if discount.is_public.unwrap_or(false) {
        tr("admin_discounts.info_public", &[])
    } else {
        tr("admin_discounts.info_private", &[])
    };
    tr(
        "admin_discounts.info",
        &[
            ("code", &discount.code.to_uppercase()),
            ("user", &discount_user_label(discount)),
            ("percent", &discount.discount_percentage),
            ("used", &opt_text(discount.times_used)),
            ("limit", &opt_text(discount.usage_limit)),
            ("user_limit", &user_limit_label(discount.per_user_limit)),
            ("kind", &kind),
            ("expires_at", &fromtimestamp(discount.expiration_date)),
            ("remaining", &remaining_days_label(discount.expiration_date)),
            ("created_at", &fromtimestamp(discount.created_at)),
        ],
    )
}

pub fn format_deleted_discount(discount: &DiscountCode) -> String {
    let kind = if discount.is_public.unwrap_or(false) {
        tr("admin_discounts.expired_public", &[])
    } else {
        tr("admin_discounts.expired_private", &[])
    };
    tr(
        "admin_discounts.info_expired",
        &[
            ("code", &discount.code.to_uppercase()),
            ("user", &discount_user_label(discount)),
            ("percent", &discount.discount_percentage),
            ("used", &opt_text(discount.times_used)),
            ("limit", &opt_text(discount.usage_limit)),
            ("kind", &kind),
            ("expires_at", &fromtimestamp(discount.expiration_date)),
            ("remaining", &remaining_days_label(discount.expiration_date)),
            ("created_at", &fromtimestamp(discount.created_at)),
        ],
    )
}

pub fn not_found_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_discounts.not_found_button", &[]),
            "none",
        )],
        vec![InlineButton::inline(
            tr("admin_discounts.back_to_list_plain", &[]),
            BACK_TO_DISCOUNT_LIST,
        )],
    ]
}

pub async fn show_discount_info(target: Target<'_>, code: &str) -> anyhow::Result<bool> {
    let ctx = target.ctx();
    let Some(discount) = discount_get_by_code(&ctx.app.db, code).await else {
        target
            .send(tr("admin_discounts.not_found", &[]), not_found_buttons())
            .await?;
        return Ok(false);
    };
    let mut message_text = format_discount_info(&discount);
    let bot_username = get_bot_username(ctx).await;
    let assigned = count_sticky_users_for_code(ctx, &discount.code).await;
    message_text.push_str(&tr(
        "admin_discounts.assigned_users",
        &[
            ("count", &assigned),
            (
                "links",
                &format_discount_deep_links_text(&bot_username, &discount.code),
            ),
        ],
    ));
    target
        .send(message_text, keyboards::discount_info_buttons(&discount.code))
        .await?;
    Ok(true)
}

fn remaining_text(expiration: Option<i64>) -> String {
    let now = Local::now();
    let now_secs = now.timestamp() as f64 + f64::from(now.timestamp_subsec_micros()) / 1e6;
    let diff = expiration.unwrap_or(0) as f64 - now_secs;
    let remaining_days = (diff / 86400.0).floor() as i64;
    if remaining_days < 0 {
        "Expired ❌".to_string()
    } else if remaining_days == 0 {
        "Expires Today ⏳".to_string()
    } else {
        format!("{remaining_days}d")
    }
}

pub async fn show_discount_codes(
    ctx: &Ctx,
    admin_id: i64,
    page: i64,
    per_page: i64,
    origin_event: Option<&CallbackEvent>,
) -> anyhow::Result<()> {
    let per_page = per_page.max(1);
    let page = page.max(1);
    let discount_codes = get_all_discount_codes(&ctx.app.db).await;
    if discount_codes.is_empty() {
        let text = tr("admin_discounts.list_empty", &[]);
        let buttons = vec![vec![InlineButton::inline(
            tr("common.back", &[]),
            BACK_TO_DISCOUNT_MENU,
        )]];
        match origin_event {
            Some(event) => event.edit(text).buttons(buttons).await?,
            None => {
                SendBuilder::new(ctx.tg.clone(), admin_id, text)
                    .buttons(buttons)
                    .await?;
            }
        }
        return Ok(());
    }
    let total = discount_codes.len() as i64;
    let total_pages = (total + per_page - 1) / per_page;
    let page = page.min(total_pages);
    let start = ((page - 1) * per_page) as usize;
    let end = (start + per_page as usize).min(discount_codes.len());

    let mut rows: InlineRows = discount_codes[start..end]
        .iter()
        .map(|code| {
            let status = if code.is_public.unwrap_or(false) {
                "🌍"
            } else {
                "🔒"
            };
            let txt = format!(
                "{} • {}% • {} • {status}",
                code.code.to_uppercase(),
                code.discount_percentage,
                remaining_text(code.expiration_date)
            );
            vec![InlineButton::inline(
                txt,
                format!("discount_info:{}:{page}", code.code),
            )]
        })
        .collect();
    let mut nav = Vec::new();
    if page > 1 {
        nav.push(InlineButton::inline(
            tr("admin_discounts.previous_page_button", &[]),
            format!("PrevDiscount:{page}"),
        ));
    }
    if page < total_pages {
        nav.push(InlineButton::inline(
            tr("admin_discounts.next_page_button", &[]),
            format!("NextDiscount:{page}"),
        ));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        BACK_TO_DISCOUNT_MENU,
    )]);
    let header = tr(
        "admin_discounts.list_header",
        &[("total", &total), ("page", &page), ("total_pages", &total_pages)],
    );
    if let Some(event) = origin_event {
        match event.edit(header.clone()).buttons(rows.clone()).await {
            Ok(()) => return Ok(()),
            Err(err) => tracing::error!("Error editing discount codes message: {err}"),
        }
    }
    SendBuilder::new(ctx.tg.clone(), admin_id, header)
        .buttons(rows)
        .await?;
    Ok(())
}

pub async fn show_main_menu(target: Target<'_>) -> anyhow::Result<()> {
    target
        .send(tr("admin_discounts.menu", &[]), keyboards::main_menu_buttons())
        .await
}

fn usage_bar(used: i64, total: i64) -> String {
    const WIDTH: i64 = 12;
    if total <= 0 {
        return "░".repeat(WIDTH as usize);
    }
    let filled = WIDTH.min(py_round((used as f64 / total as f64) * WIDTH as f64));
    let filled = filled.max(0);
    format!(
        "{}{}",
        "█".repeat(filled as usize),
        "░".repeat((WIDTH - filled) as usize)
    )
}

fn active_ratio(active: i64, total: i64) -> String {
    if total <= 0 {
        return "0%".to_string();
    }
    format!(
        "{}%",
        float_repr(py_round_ndigits((active as f64 / total as f64) * 100.0, 1))
    )
}

fn upper(code: &DiscountCode) -> String {
    code.code.to_uppercase()
}

pub fn format_discount_stats(
    stats: &DiscountStatistics,
    sticky_assigned_users: i64,
    sticky_by_code: &[(String, i64)],
) -> String {
    let now_label = local_now().format("%Y-%m-%d %H:%M").to_string();
    let total = stats.total;
    if total == 0 {
        return tr("admin_discounts.stats_empty", &[("now", &now_label)]);
    }
    let mut lines: Vec<String> = vec![tr(
        "admin_discounts.stats",
        &[
            ("now", &now_label),
            ("total", &total),
            ("active", &stats.active),
            ("ratio", &active_ratio(stats.active, total)),
            ("inactive", &stats.inactive),
            ("expired", &stats.expired),
            ("exhausted", &stats.exhausted),
            ("expiring_soon", &stats.expiring_soon),
            ("public", &stats.public),
            ("private", &stats.private),
            ("total_uses", &stats.total_uses),
            ("total_capacity", &stats.total_capacity),
            ("remaining_uses", &stats.remaining_uses),
            ("usage_rate", &float_repr(stats.usage_rate)),
            ("usage_bar", &usage_bar(stats.total_uses, stats.total_capacity)),
            ("never_used", &stats.never_used),
            ("with_usage", &stats.with_usage),
            ("avg_percent", &float_repr(stats.avg_percent)),
            ("assigned_users", &sticky_assigned_users),
        ],
    )];

    if let Some(most) = &stats.most_used {
        let used = most.times_used.unwrap_or(0);
        let limit = most.usage_limit.unwrap_or(0);
        let kind = if most.is_public.unwrap_or(false) {
            tr("admin_discounts.public", &[])
        } else {
            tr("admin_discounts.private", &[])
        };
        lines.extend([
            String::new(),
            tr(
                "admin_discounts.stats_most_used",
                &[
                    ("code", &upper(most)),
                    ("used", &used),
                    ("limit", &limit),
                    ("usage_bar", &usage_bar(used, limit)),
                    ("percent", &most.discount_percentage),
                    ("kind", &kind),
                ],
            ),
        ]);
    }

    if stats.top_used.len() > 1 {
        lines.push(String::new());
        lines.push(tr("admin_discounts.stats_top", &[]));
        let medals = ["🥇", "🥈", "🥉", "4️⃣", "5️⃣"];
        for (idx, item) in stats.top_used.iter().take(5).enumerate() {
            lines.push(format!(
                "{} `{}` — `{}/{}` — `{}%`",
                medals[idx],
                upper(item),
                opt_text(item.times_used),
                opt_text(item.usage_limit),
                item.discount_percentage
            ));
        }
    }

    if let Some(highest) = &stats.highest_percent {
        lines.extend([
            String::new(),
            tr(
                "admin_discounts.stats_highest",
                &[
                    ("code", &upper(highest)),
                    ("percent", &highest.discount_percentage),
                ],
            ),
        ]);
    }

    if let (Some(newest), Some(oldest)) = (&stats.newest_code, &stats.oldest_code) {
        lines.extend([
            String::new(),
            tr(
                "admin_discounts.stats_newest_oldest",
                &[("newest", &upper(newest)), ("oldest", &upper(oldest))],
            ),
        ]);
    }

    if !sticky_by_code.is_empty() {
        lines.push(String::new());
        lines.push(tr("admin_discounts.stats_assigned_header", &[]));
        let mut sorted = sticky_by_code.to_vec();
        sorted.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        for (code, count) in sorted.iter().take(10) {
            lines.push(tr(
                "admin_discounts.stats_assigned_line",
                &[("code", &code), ("count", &count)],
            ));
        }
    }

    lines.push(String::new());
    lines.push(tr("admin_discounts.stats_note", &[]));
    lines.join("\n")
}

pub async fn show_discount_stats(event: &CallbackEvent) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let stats = get_discount_statistics(&ctx.app.db).await;
    let assigned = count_sticky_assigned_users(ctx).await;
    let by_code = get_sticky_assignment_stats(ctx).await;
    event
        .edit(format_discount_stats(&stats, assigned, &by_code))
        .buttons(keyboards::stats_buttons())
        .await?;
    Ok(())
}

async fn state_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    crate::shared::utils::pytext::state_value_text(&state::get_data(ctx, user_id, key).await)
}

fn int_text(text: &str) -> anyhow::Result<i64> {
    crate::shared::utils::pytext::py_int_text(text)
        .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}"))
}

pub async fn is_public_draft(ctx: &Ctx, user_id: i64) -> bool {
    state_text(ctx, user_id, "discount_is_public").await.as_deref() == Some("True")
}

pub async fn ask_user_limit(target: Target<'_>, user_id: i64) -> anyhow::Result<()> {
    target
        .send(
            tr("admin_discounts.choose_new_user_limit", &[]),
            keyboards::user_limit_buttons(),
        )
        .await?;
    state::set_step(target.ctx(), user_id, "discount_user_limit").await;
    Ok(())
}

pub async fn ask_percent(target: Target<'_>, user_id: i64) -> anyhow::Result<()> {
    target
        .send(
            tr("admin_discounts.choose_percent", &[]),
            keyboards::percent_buttons(),
        )
        .await?;
    state::set_step(target.ctx(), user_id, "discount_percent").await;
    Ok(())
}

pub async fn create_discount_from_state(
    target: Target<'_>,
    user_id: i64,
    percent: i64,
) -> anyhow::Result<()> {
    let ctx = target.ctx();
    let is_public = state_text(ctx, user_id, "discount_is_public").await;
    let target_id = state_text(ctx, user_id, "discount_user_id").await;
    let expiration_seconds = match state_text(ctx, user_id, "discount_expiration_seconds").await {
        Some(seconds) => int_text(&seconds)?,
        None => {
            let days = match state_text(ctx, user_id, "discount_days").await {
                Some(days) => int_text(&days)?,
                None => 30,
            };
            days * 86400
        }
    };
    let limit = match state_text(ctx, user_id, "discount_limit").await {
        Some(limit) => int_text(&limit)?,
        None => anyhow::bail!(
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"
        ),
    };
    let per_user_limit = match state_text(ctx, user_id, "discount_user_limit").await {
        Some(limit) if is_public.as_deref() == Some("True") => {
            Some(int_text(&limit)?).filter(|limit| *limit > 0)
        }
        _ => None,
    };
    let custom_code = state_text(ctx, user_id, "discount_manual_code").await;
    let code = custom_code
        .unwrap_or_else(|| generate_discount_code(8))
        .to_uppercase();
    let private_target = match (&target_id, is_public.as_deref()) {
        (Some(target), Some("False")) => Some(int_text(target)?),
        _ => None,
    };
    let result = pgb_domain::repo::discount_codes::create_discount_code(
        &ctx.app.db,
        &code,
        percent,
        is_public.as_deref(),
        private_target,
        30,
        Some(expiration_seconds),
        Some(limit),
        per_user_limit,
    )
    .await?;
    clear_discount_creation_data(ctx, user_id).await;
    state::set_step(ctx, user_id, "takhfif_select").await;
    if result == Some(true) {
        let mut text = format_created_success_message(&CreatedSuccess {
            code: &code,
            is_public: is_public.as_deref(),
            target_id: target_id.as_deref(),
            expiration_seconds,
            limit,
            per_user_limit,
            percent,
        });
        let bot_username = get_bot_username(ctx).await;
        text.push_str(&format!(
            "\n\n{}",
            format_discount_deep_links_text(&bot_username, &code)
        ));
        target.send(text, created_success_buttons()).await
    } else {
        target
            .send(
                tr("admin_discounts.create_failed", &[]),
                vec![vec![InlineButton::inline(
                    tr("common.back", &[]),
                    BACK_TO_DISCOUNT_MENU,
                )]],
            )
            .await
    }
}
