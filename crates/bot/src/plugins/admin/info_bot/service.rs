use pgb_core::i18n::tr;
use std::sync::LazyLock;
use std::time::Instant;

use chrono::{DateTime, SecondsFormat, Utc};
use grammers_tl_types as tl;
use pgb_core::encoding::py_json_dumps;
use pgb_domain::format::dates::{DateInput, parse_iso, time_date};
use pgb_domain::format::periods::{period_bounds, tehran_day_start};
use pgb_domain::pyfmt::{float_repr, fmt_fixed, fmt_fixed_commas, fmt_int_commas};
use pgb_domain::repo::{cryptopayments, referral, services, settings as settings_repo};
use pgb_domain::repo::{transactions, user as user_repo};
use pgb_services::Ctx;
use pgb_services::billing::user_state::{get_app_cache, set_app_cache};
use pgb_services::payments::stats::{self as payment_stats, PaidWindow, gateway_emoji};
use pgb_services::payments::stats::{IR_GATEWAYS, Totals, gateway_label};
use serde_json::{Map, Value, json};

use super::rich::{
    Style, button_row, callback_button, cell, divider, footer, header, kv_table, page_button, paragraph, rt,
    rt_bold, rt_concat, span, table,
};
use super::states::{HIDDEN_LINK, STATS_CACHE_TTL, period_label};
use super::system_metrics::{collect_system_metrics, runtime_version};

type Block = tl::enums::PageBlock;

const SYSTEM_RATE_ROWS: [(&str, &str); 3] = [("USDT", "arz_usd"), ("TRX", "arz_trx"), ("GRAM", "arz_ton")];

const CREDIT_LINE: &str = "Coded By @AmirKenzoo";

static NULL: Value = Value::Null;
static ONLINE_GATEWAYS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut keys = vec!["stars", "tonpays"];
    keys.extend(IR_GATEWAYS);
    keys
});

pub fn bold(text: &str) -> String {
    format!("**{text}**")
}

pub fn code(text: &str) -> String {
    format!("`{text}`")
}

fn quote(text: &str) -> String {
    format!("^q^{text}^q^")
}

fn as_int(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|f| f as i64))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(0)
}

fn num(value: &Value, key: &str) -> i64 {
    value.get(key).map(as_int).unwrap_or(0)
}

fn float(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn obj<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&NULL)
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

fn str_or(value: &Value, key: &str, default: &str) -> String {
    match value.get(key) {
        Some(Value::Null) | None => default.to_string(),
        Some(other) => text_of(other),
    }
}

fn c(value: i64) -> String {
    fmt_int_commas(value)
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false)
}

fn to_datetime(value: Option<&Value>) -> DateTime<Utc> {
    let Some(text) = value.and_then(Value::as_str).filter(|t| !t.is_empty()) else {
        return Utc::now();
    };
    match parse_iso(text) {
        Some(Ok(dt)) => dt.with_timezone(&Utc),
        Some(Err(naive)) => naive.and_utc(),
        None => Utc::now(),
    }
}

fn relative_precise(updated_at: DateTime<Utc>) -> String {
    let sec = (Utc::now() - updated_at).num_seconds().max(0);
    if sec < 60 {
        return tr("admin_stats.seconds_ago", &[("count", &sec)]);
    }
    if sec < 3600 {
        return tr("admin_stats.minutes_ago", &[("count", &(sec / 60))]);
    }
    if sec < 86400 {
        return tr("admin_stats.hours_ago", &[("count", &(sec / 3600))]);
    }
    tr("admin_stats.days_ago", &[("count", &(sec / 86400))])
}

fn fmt_updated(updated_at: DateTime<Utc>) -> String {
    match time_date(Some(DateInput::Aware(updated_at.fixed_offset()))) {
        Ok(td) => format!("{} · {}", td.jf, relative_precise(updated_at)),
        Err(_) => format!(
            "{} · {}",
            updated_at.format("%Y-%m-%d %H:%M:%S"),
            relative_precise(updated_at)
        ),
    }
}

fn updated_footer(updated_at: DateTime<Utc>) -> Block {
    footer(rt_concat(vec![
        rt_bold(&tr("admin_stats.updated_at_label", &[])),
        rt(&fmt_updated(updated_at)),
        rt(&format!("  ·  {CREDIT_LINE}")),
    ]))
}

fn action_button_row(refresh_data: &str) -> Block {
    button_row(vec![
        callback_button(
            &tr("admin_stats.refresh_button", &[]),
            refresh_data,
            Style::Success,
        ),
        callback_button(&tr("common.back", &[]), "stats:main", Style::Plain),
    ])
}

fn fmt_bytes(num: i64) -> String {
    if num <= 0 {
        return "0 B".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut size = num as f64;
    for (index, unit) in units.iter().enumerate() {
        if size < 1024.0 || index == units.len() - 1 {
            return format!("{size:.1} {unit}");
        }
        size /= 1024.0;
    }
    format!("{num} B")
}

fn irt_to_usd(amount_irt: i64, arz_usd: i64) -> f64 {
    if amount_irt == 0 || arz_usd == 0 {
        return 0.0;
    }
    amount_irt as f64 / arz_usd as f64
}

fn bar(percent: f64) -> String {
    let width = 10;
    let pct = percent.clamp(0.0, 100.0);
    let filled = ((pct / 100.0) * width as f64).round_ties_even() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn vol_str(volume: f64) -> String {
    fmt_fixed_commas(volume, 4)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

async fn cached_json<F, Fut>(ctx: &Ctx, key: &str, producer: F, force: bool) -> anyhow::Result<Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Value>>,
{
    if !force && let Some(raw) = get_app_cache(ctx, key).await.filter(|raw| !raw.is_empty()) {
        match serde_json::from_str::<Value>(&raw) {
            Ok(mut data) => {
                tracing::info!("[REDIS] stats cache HIT key={key} bytes={}", raw.chars().count());
                if let Some(map) = data.as_object_mut() {
                    map.insert("_cache_meta".into(), json!({"source": "hit", "key": key}));
                }
                return Ok(data);
            }
            Err(_) => tracing::warn!("[REDIS] stats cache corrupt key={key}"),
        }
    }
    let mut data = producer().await?;
    let store: Map<String, Value> = data
        .as_object()
        .map(|map| {
            map.iter()
                .filter(|(k, _)| !k.starts_with('_'))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    set_app_cache(ctx, key, &py_json_dumps(&Value::Object(store)), STATS_CACHE_TTL).await;
    tracing::info!("[REDIS] stats cache MISS key={key} ttl={STATS_CACHE_TTL}s");
    if let Some(map) = data.as_object_mut() {
        map.insert(
            "_cache_meta".into(),
            json!({"source": "miss", "key": key, "ttl": STATS_CACHE_TTL}),
        );
    }
    Ok(data)
}

pub async fn measure_ping(ctx: &Ctx) -> anyhow::Result<f64> {
    let started = Instant::now();
    ctx.tg.invoke(tl::functions::help::GetConfig {}).await?;
    Ok(started.elapsed().as_secs_f64())
}

async fn sales_summary(ctx: &Ctx) -> anyhow::Result<Value> {
    let days = payment_stats::daily_totals(&ctx.app.db, 7).await?;
    let at = |back: usize| {
        days.len()
            .checked_sub(back)
            .and_then(|index| days.get(index))
            .map(|day| day.total_amount)
            .unwrap_or(0)
    };
    Ok(json!({
        "sales_today": at(1),
        "sales_yesterday": at(2),
        "sales_2d_ago": at(3),
        "sales_3d_ago": at(4),
        "sales_7d": days.iter().map(|day| day.total_amount).sum::<i64>(),
    }))
}

pub async fn main_payload(ctx: &Ctx, force: bool) -> anyhow::Result<Value> {
    cached_json(
        ctx,
        "stats:main",
        || async {
            let db = &ctx.app.db;
            let today = tehran_day_start(Utc::now());
            let now = Utc::now().timestamp();
            let (users, sales, pending, referral) = tokio::join!(
                user_repo::get_user_stats(
                    db,
                    today - 30 * 86400,
                    today - 7 * 86400,
                    now - 86400,
                    Some(now - 2 * 86400),
                    Some(now - 3 * 86400),
                    Some(now - 4 * 86400),
                    Some(today),
                ),
                sales_summary(ctx),
                transactions::get_pending_manual_summary(db),
                referral::get_dashboard_stats(db, today, today - 86400),
            );
            Ok(json!({
                "updated_at": now_iso(),
                "users": serde_json::to_value(users?)?,
                "sales": sales?,
                "pending": serde_json::to_value(pending?)?,
                "referral": serde_json::to_value(referral)?,
            }))
        },
        force,
    )
    .await
}

pub fn main_text(payload: &Value) -> String {
    let u = obj(payload, "users");
    let s = obj(payload, "sales");
    let p = obj(payload, "pending");
    let r = obj(payload, "referral");
    let inactive = num(u, "banned") + num(u, "blocked") + num(u, "deleted");
    let updated_at = to_datetime(payload.get("updated_at"));
    let cn = |v: &Value, k: &str| code(&c(num(v, k)));

    let mut lines = vec![tr(
        "admin_stats.main",
        &[
            ("link", &HIDDEN_LINK.to_string()),
            ("total", &cn(u, "total")),
            ("active", &cn(u, "active")),
            ("members_today", &cn(u, "members_today")),
            ("members_1d_ago", &cn(u, "members_1d_ago")),
            ("members_2d_ago", &cn(u, "members_2d_ago")),
            ("members_3d_ago", &cn(u, "members_3d_ago")),
            ("members_week", &cn(u, "members_week")),
            ("members_month", &cn(u, "members_month")),
            ("inactive", &c(inactive)),
            ("banned", &cn(u, "banned")),
            ("blocked", &cn(u, "blocked")),
            ("deleted", &cn(u, "deleted")),
            ("count", &cn(p, "count")),
            ("amount", &cn(p, "amount")),
            ("sales_today", &cn(s, "sales_today")),
            ("sales_yesterday", &cn(s, "sales_yesterday")),
            ("sales_2d_ago", &cn(s, "sales_2d_ago")),
            ("sales_3d_ago", &cn(s, "sales_3d_ago")),
            ("sales_7d", &cn(s, "sales_7d")),
            ("today", &cn(r, "today")),
            ("count_today", &num(r, "count_today").to_string()),
            ("yesterday", &cn(r, "yesterday")),
            ("count_yesterday", &num(r, "count_yesterday").to_string()),
            ("all_time", &cn(r, "all_time")),
            ("count_all", &num(r, "count_all").to_string()),
        ],
    )];
    let cache_line = format_cache_meta(payload);
    if !cache_line.is_empty() {
        lines.push(cache_line);
        lines.push(String::new());
    }
    lines.push(tr(
        "admin_stats.updated_at",
        &[("time", &fmt_updated(updated_at))],
    ));
    lines.push(quote(CREDIT_LINE));
    lines.join("\n")
}

fn main_section(heading: &str, rows: Vec<(&str, String)>) -> Block {
    let body = rows
        .iter()
        .map(|(label, value)| format!("{label}: {value}"))
        .collect::<Vec<_>>()
        .join("\n");
    paragraph(rt_concat(vec![rt_bold(&format!("{heading}\n")), rt(&body)]))
}

const MAIN_NAV_BUTTONS: [(&str, &str); 4] = [
    ("admin_stats.revenue_button", "revenue:1d"),
    ("admin_stats.top_button", "top:today"),
    ("admin_stats.services_button", "services:1d"),
    ("admin_stats.system_button", "system"),
];

fn main_nav_button_rows() -> Vec<Block> {
    let mut rows: Vec<Block> = MAIN_NAV_BUTTONS
        .chunks(2)
        .map(|pair| {
            button_row(
                pair.iter()
                    .map(|(label_key, action)| {
                        callback_button(&tr(label_key, &[]), format!("stats:{action}"), Style::Primary)
                    })
                    .collect(),
            )
        })
        .collect();
    rows.push(divider());
    rows.push(button_row(vec![callback_button(
        &tr("admin_stats.refresh_button", &[]),
        "stats:refresh",
        Style::Success,
    )]));
    rows
}

pub fn main_rich_blocks(payload: &Value) -> Vec<Block> {
    let u = obj(payload, "users");
    let s = obj(payload, "sales");
    let p = obj(payload, "pending");
    let r = obj(payload, "referral");
    let inactive = num(u, "banned") + num(u, "blocked") + num(u, "deleted");
    let updated_at = to_datetime(payload.get("updated_at"));
    let cn = |v: &Value, k: &str| c(num(v, k));
    let toman = |v: &Value, k: &str| tr("plan_buttons.price_toman", &[("price", &c(num(v, k)))]);
    let referral_line = |amount: &str, count: &str| {
        tr(
            "admin_stats.referral_value",
            &[("amount", &c(num(r, amount))), ("count", &num(r, count))],
        )
    };

    let mut blocks = vec![
        paragraph(rt_bold(&tr("admin_stats.dashboard_title", &[]))),
        divider(),
        main_section(
            &tr("admin_stats.users_title", &[]),
            vec![
                (&tr("admin_stats.total_users", &[]), cn(u, "total")),
                (&tr("admin_stats.active_users", &[]), cn(u, "active")),
            ],
        ),
        divider(),
        main_section(
            &tr("admin_stats.new_members_title", &[]),
            vec![
                (&tr("admin_stats.members_today", &[]), cn(u, "members_today")),
                (&tr("admin_stats.members_yesterday", &[]), cn(u, "members_1d_ago")),
                (&tr("admin_stats.members_2d_ago", &[]), cn(u, "members_2d_ago")),
                (&tr("admin_stats.members_3d_ago", &[]), cn(u, "members_3d_ago")),
                (&tr("admin_stats.members_week", &[]), cn(u, "members_week")),
                (&tr("admin_stats.members_month", &[]), cn(u, "members_month")),
            ],
        ),
        divider(),
        main_section(
            &tr("admin_stats.inactive_title", &[("count", &c(inactive))]),
            vec![
                (&tr("admin_stats.banned", &[]), cn(u, "banned")),
                (&tr("admin_stats.blocked", &[]), cn(u, "blocked")),
                (&tr("admin_stats.deleted", &[]), cn(u, "deleted")),
            ],
        ),
        divider(),
        main_section(
            &tr("admin_stats.pending_cards_title", &[]),
            vec![
                (&tr("admin_stats.pending_count", &[]), cn(p, "count")),
                (&tr("admin_stats.pending_amount", &[]), toman(p, "amount")),
            ],
        ),
        divider(),
        main_section(
            &tr("admin_stats.sales_title", &[]),
            vec![
                (&tr("admin_stats.period_1d", &[]), toman(s, "sales_today")),
                (
                    &tr("admin_stats.period_yesterday", &[]),
                    toman(s, "sales_yesterday"),
                ),
                (&tr("admin_stats.sales_2d_ago", &[]), toman(s, "sales_2d_ago")),
                (&tr("admin_stats.sales_3d_ago", &[]), toman(s, "sales_3d_ago")),
                (&tr("admin_stats.sales_7d", &[]), toman(s, "sales_7d")),
            ],
        ),
        divider(),
        main_section(
            &tr("admin_stats.referral_title", &[]),
            vec![
                (
                    &tr("admin_stats.period_1d", &[]),
                    referral_line("today", "count_today"),
                ),
                (
                    &tr("admin_stats.period_yesterday", &[]),
                    referral_line("yesterday", "count_yesterday"),
                ),
                (
                    &tr("admin_stats.period_all", &[]),
                    referral_line("all_time", "count_all"),
                ),
            ],
        ),
        divider(),
        paragraph(rt_bold(&tr("admin_stats.sections_title", &[]))),
    ];
    blocks.extend(main_nav_button_rows());
    blocks.push(divider());
    blocks.push(updated_footer(updated_at));
    blocks
}

fn period_range(period: &str) -> Value {
    let (start, end) = period_bounds(period);
    json!({"period": period, "start_ts": start.unwrap_or(0), "end_ts": end})
}

fn breakdown_json(rows: Vec<(String, i64)>) -> Value {
    Value::Object(rows.into_iter().map(|(k, v)| (k, json!(v))).collect())
}

pub async fn revenue_payload(ctx: &Ctx, period: &str, force: bool) -> anyhow::Result<Value> {
    let key = format!("stats:revenue:{period}");
    cached_json(
        ctx,
        &key,
        || async {
            let db = &ctx.app.db;
            let range = period_range(period);
            let start = num(&range, "start_ts");
            let end = range.get("end_ts").and_then(Value::as_i64);
            let arz_usd = settings_repo::get_settings(db)
                .await
                .and_then(|settings| settings.get_i64("arz_usd"))
                .unwrap_or(0);
            let window = PaidWindow {
                start_ts: (start != 0).then_some(start),
                end_ts: end,
                user_id: None,
            };
            let all = period == "all";
            let (breakdown, gateways, crypto, referral) = tokio::join!(
                transactions::get_breakdown(db, start, end),
                payment_stats::gateway_totals(db, window),
                async {
                    if all {
                        cryptopayments::get_global_crypto_breakdown(db).await
                    } else {
                        cryptopayments::get_crypto_period_breakdown(db, start, end).await
                    }
                },
                async {
                    if all {
                        referral::get_period_stats(db, 0, None).await
                    } else {
                        referral::get_period_stats(db, start, end).await
                    }
                },
            );
            Ok(json!({
                "updated_at": now_iso(),
                "period": period,
                "range": range,
                "arz_usd": arz_usd,
                "breakdown": breakdown_json(breakdown?),
                "methods": gateways?.to_json(),
                "crypto": serde_json::to_value(crypto)?,
                "referral": serde_json::to_value(referral)?,
            }))
        },
        force,
    )
    .await
}

fn gateways_of(payload: &Value) -> Value {
    match payload.get("methods") {
        Some(value) if value.as_object().is_some_and(|m| !m.is_empty()) => value.clone(),
        _ => Totals::empty().to_json(),
    }
}

fn gw(g: &Value, key: &str) -> (i64, i64) {
    let entry = obj(g, key);
    (num(entry, "count"), num(entry, "total_amount"))
}

fn active_currencies(payload: &Value) -> Vec<Value> {
    obj(obj(payload, "crypto"), "currencies")
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| num(item, "count") > 0)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn payload_period(payload: &Value) -> String {
    payload
        .get("period")
        .and_then(Value::as_str)
        .unwrap_or("1d")
        .to_string()
}

pub fn revenue_text(payload: &Value) -> String {
    let b = obj(payload, "breakdown");
    let g = gateways_of(payload);
    let r = obj(payload, "referral");
    let period = payload_period(payload);
    let updated_at = to_datetime(payload.get("updated_at"));
    let label = period_label(&period);
    let arz_usd = num(payload, "arz_usd");
    let currencies = active_currencies(payload);

    let line = |emoji: &str, title: &str, count: i64, amount: i64| {
        if count == 0 {
            return format!("{emoji} {}: —", bold(title));
        }
        tr(
            "admin_stats.revenue_line",
            &[
                ("emoji", &emoji),
                ("title", &title),
                ("count", &c(count)),
                ("amount", &c(amount)),
            ],
        )
    };
    let (total_tx, total_sales) = gw(&g, "total");
    let (manual_count, manual_amount) = gw(&g, "manual");
    let (auto_count, auto_amount) = gw(&g, "auto");

    let mut lines = vec![tr(
        "admin_stats.revenue",
        &[
            ("label", &label),
            ("total_sales", &c(total_sales)),
            ("total_count", &c(total_tx)),
            (
                "manual_approved",
                &line(
                    "✅",
                    &tr("admin_stats.approved", &[]),
                    manual_count,
                    manual_amount,
                ),
            ),
            (
                "manual_rejected",
                &line(
                    "❌",
                    &tr("admin_stats.rejected", &[]),
                    num(b, "manual_rejected_count"),
                    num(b, "manual_rejected_sum"),
                ),
            ),
            ("pending_count", &c(num(b, "manual_pending_total_count"))),
            ("pending_amount", &c(num(b, "manual_pending_total_sum"))),
            (
                "auto_approved",
                &line("✅", &tr("admin_stats.approved", &[]), auto_count, auto_amount),
            ),
        ],
    )];

    if !currencies.is_empty() {
        let mut crypto_usd_total = 0.0;
        lines.push(String::new());
        lines.push(tr("admin_stats.revenue_crypto", &[]));
        for item in &currencies {
            let arz = str_or(item, "arz", "");
            let irt = num(item, "amount_irt");
            let usd = irt_to_usd(irt, arz_usd);
            crypto_usd_total += usd;
            lines.push(format!(
                "🔹 {}: {} {arz} · {} TOMAN · ${}",
                bold(&arz),
                code(&vol_str(float(item, "crypto_sum"))),
                code(&c(irt)),
                code(&fmt_fixed_commas(usd, 2))
            ));
        }
        lines.push(tr(
            "admin_stats.revenue_crypto_total",
            &[("total", &fmt_fixed_commas(crypto_usd_total, 2))],
        ));
    }

    lines.push(String::new());
    lines.push(tr("admin_stats.revenue_online", &[]));
    for key in ONLINE_GATEWAYS.iter() {
        let (count, amount) = gw(&g, key);
        let title = format!("{} {}", gateway_emoji(key), gateway_label(key));
        lines.push(line("", &title, count, amount).trim_start().to_string());
    }

    let ref_count = num(r, "count");
    let ref_sum = num(r, "reward_sum");
    if ref_count != 0 {
        lines.push(String::new());
        lines.push(tr("admin_stats.revenue_referral_title", &[]));
        lines.push(tr(
            "admin_stats.revenue_referral",
            &[("count", &c(ref_count)), ("amount", &c(ref_sum))],
        ));
    }
    lines.push(String::new());
    lines.push(tr(
        "admin_stats.updated_at",
        &[("time", &fmt_updated(updated_at))],
    ));
    lines.join("\n")
}

fn amount_table(title: &str, first: &str, rows: Vec<(String, i64, i64)>) -> Block {
    let mut out = vec![vec![
        header(first),
        header(tr("admin_stats.count_header", &[])),
        header(tr("admin_stats.amount_header", &[])),
    ]];
    for (label, count, amount) in rows {
        out.push(vec![cell(label), cell(c(count)), cell(c(amount))]);
    }
    table(title, out)
}

fn revenue_crypto_table(payload: &Value) -> Option<Block> {
    let arz_usd = num(payload, "arz_usd");
    let currencies = active_currencies(payload);
    if currencies.is_empty() {
        return None;
    }
    let mut rows = vec![vec![
        header(tr("admin_stats.currency_header", &[])),
        header(tr("admin_stats.volume_header", &[])),
        header(tr("admin_stats.toman_header", &[])),
        header(tr("admin_stats.dollar_header", &[])),
    ]];
    let mut crypto_usd_total = 0.0;
    for item in &currencies {
        let irt = num(item, "amount_irt");
        let usd = irt_to_usd(irt, arz_usd);
        crypto_usd_total += usd;
        rows.push(vec![
            cell(str_or(item, "arz", "")),
            cell(vol_str(float(item, "crypto_sum"))),
            cell(c(irt)),
            cell(format!("${}", fmt_fixed_commas(usd, 2))),
        ]);
    }
    rows.push(vec![
        span(tr("admin_stats.crypto_usd_total", &[]), 3),
        cell(format!("${}", fmt_fixed_commas(crypto_usd_total, 2))),
    ]);
    Some(table(&tr("admin_stats.crypto_title", &[]), rows))
}

const PERIOD_BUTTON_ROWS: [&[&str]; 3] = [
    &["1d", "2d", "3d", "4d"],
    &["5d", "6d", "7d"],
    &["1m", "2m", "3m", "all"],
];

fn period_button_rows(section: &str, active: &str) -> Vec<Block> {
    PERIOD_BUTTON_ROWS
        .iter()
        .map(|keys| {
            button_row(
                keys.iter()
                    .map(|key| {
                        let label = period_label(key);
                        let (text, style) = if *key == active {
                            (format!("• {label}"), Style::Primary)
                        } else {
                            (label, Style::Plain)
                        };
                        callback_button(&text, format!("stats:{section}:{key}"), style)
                    })
                    .collect(),
            )
        })
        .collect()
}

pub fn revenue_rich_blocks(payload: &Value) -> Vec<Block> {
    let period = payload_period(payload);
    let label = period_label(&period);
    let updated_at = to_datetime(payload.get("updated_at"));
    let g = gateways_of(payload);
    let b = obj(payload, "breakdown");
    let (total_tx, total_sales) = gw(&g, "total");
    let (manual_count, manual_amount) = gw(&g, "manual");
    let (auto_count, auto_amount) = gw(&g, "auto");

    let mut online: Vec<(String, i64, i64)> = Vec::new();
    for key in ONLINE_GATEWAYS.iter() {
        let (count, amount) = gw(&g, key);
        online.push((
            format!("{} {}", gateway_emoji(key), gateway_label(key)),
            count,
            amount,
        ));
    }

    let mut blocks = vec![
        paragraph(rt_bold(&tr("admin_stats.revenue_heading", &[("label", &label)]))),
        kv_table(
            &tr("admin_stats.sales_summary_title", &[]),
            vec![
                (
                    tr("admin_stats.period_total_sales", &[]),
                    tr("plan_buttons.price_toman", &[("price", &c(total_sales))]),
                ),
                (tr("admin_stats.transaction_count", &[]), c(total_tx)),
            ],
        ),
        divider(),
        amount_table(
            &tr("admin_stats.card_title", &[]),
            &tr("admin_stats.type_header", &[]),
            vec![
                (
                    tr("admin_stats.manual_approved", &[]),
                    manual_count,
                    manual_amount,
                ),
                (
                    tr("admin_stats.manual_rejected", &[]),
                    num(b, "manual_rejected_count"),
                    num(b, "manual_rejected_sum"),
                ),
                (
                    tr("admin_stats.manual_pending", &[]),
                    num(b, "manual_pending_total_count"),
                    num(b, "manual_pending_total_sum"),
                ),
                (tr("admin_stats.auto_approved", &[]), auto_count, auto_amount),
            ],
        ),
    ];
    if let Some(crypto) = revenue_crypto_table(payload) {
        blocks.push(divider());
        blocks.push(crypto);
    }
    blocks.push(divider());
    blocks.push(amount_table(
        &tr("admin_stats.online_title", &[]),
        &tr("admin_stats.gateway_header", &[]),
        online,
    ));
    let r = obj(payload, "referral");
    let ref_count = num(r, "count");
    if ref_count != 0 {
        blocks.push(divider());
        blocks.push(kv_table(
            &tr("admin_stats.referral_title", &[]),
            vec![
                (tr("admin_stats.referral_count", &[]), c(ref_count)),
                (
                    tr("admin_stats.inviter_reward", &[]),
                    tr("plan_buttons.price_toman", &[("price", &c(num(r, "reward_sum")))]),
                ),
            ],
        ));
    }
    blocks.push(divider());
    blocks.push(paragraph(rt_bold(&tr("admin_stats.choose_period", &[]))));
    blocks.extend(period_button_rows("revenue", &period));
    blocks.push(divider());
    blocks.push(action_button_row(&format!("stats:revenue:{period}:refresh")));
    blocks.push(divider());
    blocks.push(updated_footer(updated_at));
    blocks
}

pub async fn services_payload(ctx: &Ctx, period: &str, force: bool) -> anyhow::Result<Value> {
    let key = format!("stats:services:{period}");
    cached_json(
        ctx,
        &key,
        || async {
            let range = period_range(period);
            let stats = services::get_period_stats(
                &ctx.app.db,
                num(&range, "start_ts"),
                range.get("end_ts").and_then(Value::as_i64),
            )
            .await;
            Ok(json!({
                "updated_at": now_iso(),
                "period": period,
                "range": range,
                "stats": serde_json::to_value(stats)?,
            }))
        },
        force,
    )
    .await
}

fn pairs(value: &Value) -> Vec<(String, i64)> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        item.get(0).map(text_of).unwrap_or_default(),
                        item.get(1).map(as_int).unwrap_or(0),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn services_text(payload: &Value) -> String {
    let s = obj(payload, "stats");
    let period = payload_period(payload);
    let updated_at = to_datetime(payload.get("updated_at"));
    let label = period_label(&period);
    let cn = |k: &str| code(&c(num(s, k)));

    let mut lines = vec![tr(
        "admin_stats.services",
        &[
            ("label", &label),
            ("total", &cn("total")),
            ("active", &cn("active")),
            ("disabled", &cn("disabled")),
            ("paid_period", &cn("paid_period")),
            ("test_period", &cn("test_period")),
            ("paid_total", &cn("paid_total")),
            ("test_total", &cn("test_total")),
            ("total_volume_bytes", &fmt_bytes(num(s, "total_volume_bytes"))),
            ("expiring_3d", &cn("expiring_3d")),
            ("expiring_7d", &cn("expiring_7d")),
            ("expired", &cn("expired")),
        ],
    )];
    for (title, key) in [
        (tr("admin_stats.top_panels_title", &[]), "top_panels"),
        (tr("admin_stats.top_volumes_title", &[]), "top_volumes"),
    ] {
        let rows = pairs(obj(s, key));
        if rows.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(title.to_string());
        for (name, count) in rows {
            lines.push(format!("• {}: {}", bold(&name), code(&c(count))));
        }
    }
    let cache_line = format_cache_meta(payload);
    if !cache_line.is_empty() {
        lines.push(String::new());
        lines.push(cache_line);
    }
    lines.push(String::new());
    lines.push(tr(
        "admin_stats.updated_at",
        &[("time", &fmt_updated(updated_at))],
    ));
    lines.join("\n")
}

pub fn services_rich_blocks(payload: &Value) -> Vec<Block> {
    let s = obj(payload, "stats");
    let period = payload_period(payload);
    let label = period_label(&period);
    let updated_at = to_datetime(payload.get("updated_at"));
    let cn = |k: &str| c(num(s, k));

    let mut blocks = vec![
        paragraph(rt_bold(&tr("admin_stats.services_heading", &[("label", &label)]))),
        kv_table(
            &tr("admin_stats.all_services_title", &[]),
            vec![
                (tr("admin_stats.services_total", &[]), cn("total")),
                (tr("admin_stats.services_active", &[]), cn("active")),
                (tr("admin_stats.services_disabled", &[]), cn("disabled")),
            ],
        ),
        divider(),
        kv_table(
            &tr("admin_stats.created_title", &[]),
            vec![
                (tr("admin_stats.paid", &[]), cn("paid_period")),
                (tr("admin_stats.trial", &[]), cn("test_period")),
            ],
        ),
        divider(),
        kv_table(
            &tr("admin_stats.service_types_title", &[]),
            vec![
                (tr("admin_stats.paid", &[]), cn("paid_total")),
                (tr("admin_stats.trial", &[]), cn("test_total")),
                (
                    tr("admin_stats.total_volume", &[]),
                    fmt_bytes(num(s, "total_volume_bytes")),
                ),
            ],
        ),
        divider(),
        kv_table(
            &tr("admin_stats.expiry_title", &[]),
            vec![
                (tr("admin_stats.expiring_3d", &[]), cn("expiring_3d")),
                (tr("admin_stats.expiring_7d", &[]), cn("expiring_7d")),
                (tr("admin_stats.expired", &[]), cn("expired")),
            ],
        ),
    ];
    let top_panels = pairs(obj(s, "top_panels"));
    if !top_panels.is_empty() {
        blocks.push(divider());
        blocks.push(kv_table(
            &tr("admin_stats.top_panels_table", &[]),
            top_panels.into_iter().map(|(n, v)| (n, c(v))).collect(),
        ));
    }
    let top_volumes = pairs(obj(s, "top_volumes"));
    if !top_volumes.is_empty() {
        blocks.push(divider());
        blocks.push(kv_table(
            &tr("admin_stats.top_volumes_table", &[]),
            top_volumes.into_iter().map(|(n, v)| (n, c(v))).collect(),
        ));
    }
    blocks.push(divider());
    blocks.push(paragraph(rt_bold(&tr("admin_stats.choose_period", &[]))));
    blocks.extend(period_button_rows("services", &period));
    blocks.push(divider());
    blocks.push(action_button_row(&format!("stats:services:{period}:refresh")));
    blocks.push(divider());
    blocks.push(updated_footer(updated_at));
    blocks
}

pub async fn system_payload(ctx: &Ctx, force: bool) -> anyhow::Result<Value> {
    cached_json(
        ctx,
        "stats:system",
        || async {
            let settings = settings_repo::get_settings(&ctx.app.db).await;
            let flag = |key: &str| settings.as_deref().is_none_or(|s| s.flag(key));
            let rate = |key: &str| settings.as_deref().and_then(|s| s.get_i64(key)).unwrap_or(0);
            let mut out = Map::new();
            out.insert("updated_at".into(), json!(now_iso()));
            out.insert("bot_mode".into(), json!(flag("bot_mode")));
            out.insert("sale_mode".into(), json!(flag("sale_mode")));
            for key in ["arz_usd", "arz_trx", "arz_ton"] {
                out.insert(key.into(), json!(rate(key)));
            }
            out.extend(collect_system_metrics().await);
            Ok(Value::Object(out))
        },
        force,
    )
    .await
}

fn format_cache_meta(payload: &Value) -> String {
    let meta = obj(payload, "_cache_meta");
    match meta.get("source").and_then(Value::as_str) {
        Some("hit") => tr("admin_stats.cache_hit", &[("key", &str_or(meta, "key", "—"))]),
        Some("miss") => tr(
            "admin_stats.cache_miss",
            &[
                ("key", &str_or(meta, "key", "—")),
                ("ttl", &str_or(meta, "ttl", &STATS_CACHE_TTL.to_string())),
            ],
        ),
        _ => String::new(),
    }
}

pub fn app_version(_ctx: &Ctx) -> String {
    pgb_core::APP_VERSION.into()
}

fn version_rows(ctx: &Ctx, runtime: String) -> Vec<(String, String)> {
    vec![
        ("Bot".into(), app_version(ctx)),
        ("Grammers".into(), format!("0.11.0 (Layer {})", tl::LAYER)),
        ("Rust".into(), runtime),
    ]
}

fn system_versions_block(ctx: &Ctx, payload: &Value) -> String {
    let mut lines = vec![
        tr("admin_stats.versions_heading", &[]),
        String::new(),
        "| Component | Version |".to_string(),
        "|:---|---:|".to_string(),
    ];
    for (name, value) in version_rows(ctx, str_or(payload, "python", "-")) {
        lines.push(format!("| {name} | `{value}` |"));
    }
    lines.join("\n")
}

fn system_rate_button_rows(payload: &Value) -> Vec<Block> {
    let buttons: Vec<_> = SYSTEM_RATE_ROWS
        .iter()
        .map(|(symbol, key)| {
            page_button(
                rt(&format!("{symbol} · {}", c(num(payload, key)))),
                None,
                Style::Primary,
            )
        })
        .collect();
    buttons
        .chunks(2)
        .map(|chunk| button_row(chunk.to_vec()))
        .collect()
}

fn percent_text(payload: &Value, key: &str) -> String {
    match payload.get(key) {
        Some(Value::Number(n)) if n.is_f64() => float_repr(n.as_f64().unwrap_or(0.0)),
        Some(other) => text_of(other),
        None => "0".into(),
    }
}

pub fn system_rich_blocks(ctx: &Ctx, payload: &Value, ping_sec: f64) -> Vec<Block> {
    let updated_at = to_datetime(payload.get("updated_at"));
    let cpu = float(payload, "cpu_percent");
    let ram = float(payload, "ram_percent");
    let disk = float(payload, "disk_percent");
    let status = vec![
        (
            "🚀 Ping".into(),
            format!("{} ms", fmt_fixed(ping_sec * 1000.0, 0)),
        ),
        (
            "🤖 Bot".into(),
            if payload.get("bot_mode").and_then(Value::as_bool).unwrap_or(false) {
                "🟢 Online".into()
            } else {
                "🔴 Offline".into()
            },
        ),
        (
            "🛒 Sales".into(),
            if payload.get("sale_mode").and_then(Value::as_bool).unwrap_or(false) {
                "🟢 Active".into()
            } else {
                "🔴 Paused".into()
            },
        ),
        (
            format!("🖥 CPU · {} cores", num(payload, "cpu_cores")),
            format!("{}  {}%", bar(cpu), percent_text(payload, "cpu_percent")),
        ),
        (
            "🧠 RAM".into(),
            format!(
                "{}  {}% · {}/{}",
                bar(ram),
                percent_text(payload, "ram_percent"),
                fmt_bytes(num(payload, "ram_used")),
                fmt_bytes(num(payload, "ram_total"))
            ),
        ),
        (
            "💽 Disk".into(),
            format!(
                "{}  {}% · {}/{}",
                bar(disk),
                percent_text(payload, "disk_percent"),
                fmt_bytes(num(payload, "disk_used")),
                fmt_bytes(num(payload, "disk_total"))
            ),
        ),
    ];
    let mut versions = vec![vec![header("Component"), header("Version")]];
    for (name, value) in version_rows(ctx, runtime_version()) {
        versions.push(vec![cell(name), cell(value)]);
    }
    let mut blocks = vec![
        kv_table("🧪 System Status", status),
        divider(),
        table(&tr("admin_stats.versions_title", &[]), versions),
        divider(),
        paragraph(rt_bold(&tr("admin_stats.rates_title", &[]))),
    ];
    blocks.extend(system_rate_button_rows(payload));
    blocks.push(divider());
    blocks.push(action_button_row("stats:system:refresh"));
    blocks.push(divider());
    blocks.push(updated_footer(updated_at));
    blocks
}

pub fn system_text(ctx: &Ctx, payload: &Value, ping_sec: f64) -> String {
    let updated_at = to_datetime(payload.get("updated_at"));
    let cpu = float(payload, "cpu_percent");
    let ram = float(payload, "ram_percent");
    let disk = float(payload, "disk_percent");
    let on = |key: &str| payload.get(key).and_then(Value::as_bool).unwrap_or(false);
    let mut lines = vec![tr(
        "admin_stats.system",
        &[
            ("ping", &fmt_fixed(ping_sec, 3)),
            (
                "bot",
                &(if on("bot_mode") {
                    tr("admin_stats.bot_on", &[])
                } else {
                    tr("admin_stats.bot_off", &[])
                }),
            ),
            ("sales", &(if on("sale_mode") { "🟢" } else { "🔴" })),
            ("cpu_cores", &num(payload, "cpu_cores").to_string()),
            ("cpu_bar", &bar(cpu)),
            ("cpu_percent", &percent_text(payload, "cpu_percent")),
            ("ram_bar", &bar(ram)),
            ("ram_percent", &percent_text(payload, "ram_percent")),
            ("ram_used", &fmt_bytes(num(payload, "ram_used"))),
            ("ram_total", &fmt_bytes(num(payload, "ram_total"))),
            ("disk_bar", &bar(disk)),
            ("disk_percent", &percent_text(payload, "disk_percent")),
            ("disk_used", &fmt_bytes(num(payload, "disk_used"))),
            ("disk_total", &fmt_bytes(num(payload, "disk_total"))),
            ("versions", &system_versions_block(ctx, payload)),
        ],
    )];
    let cache_line = format_cache_meta(payload);
    if !cache_line.is_empty() {
        lines.push(String::new());
        lines.push(cache_line);
    }
    let rates = SYSTEM_RATE_ROWS
        .iter()
        .map(|(symbol, key)| format!("{symbol} {}", code(&c(num(payload, key)))))
        .collect::<Vec<_>>()
        .join(" · ");
    lines.push(String::new());
    lines.push(tr("admin_stats.system_rates", &[("rates", &rates)]));
    lines.push(String::new());
    lines.push(tr(
        "admin_stats.updated_at",
        &[("time", &fmt_updated(updated_at))],
    ));
    lines.join("\n")
}
