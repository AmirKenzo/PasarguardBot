use chrono::DateTime;
use chrono_tz::Asia::Tehran;
use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_domain::format::periods::day_start_ts;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::services::{self as services_repo, TodayConfigStats};
use pgb_services::Ctx;
use pgb_services::payments::stats::{self as payment_stats, PaidWindow};

use super::rich::{
    Cell, Style, button_row, callback_button, cell, divider, footer, header, paragraph, rt, rt_bold, span,
    table,
};
use super::service::{bold, code};

type Block = tl::enums::PageBlock;

const DIVIDER: &str = "─────────────────";

const TOP_VIEWS: [(&str, &str); 4] = [
    ("today", "admin_stats.tab_today"),
    ("spend", "admin_stats.tab_spend"),
    ("recharge", "admin_stats.tab_recharge"),
    ("config", "admin_stats.tab_config"),
];

fn medal(rank: usize) -> String {
    match rank {
        1 => "🥇".into(),
        2 => "🥈".into(),
        3 => "🥉".into(),
        _ => format!("{rank}."),
    }
}

fn fmt_ts(ts: i64) -> String {
    match DateTime::from_timestamp(ts, 0) {
        Some(dt) => dt.with_timezone(&Tehran).format("%Y-%m-%d %H:%M").to_string(),
        None => ts.to_string(),
    }
}

fn uid_text(uid: Option<i64>) -> String {
    uid.map_or_else(|| "?".to_string(), |uid| uid.to_string())
}

async fn top_by_amount(ctx: &Ctx, limit: i64, start_ts: Option<i64>) -> anyhow::Result<Vec<(i64, i64, i64)>> {
    let window = PaidWindow {
        start_ts,
        ..PaidWindow::default()
    };
    Ok(payment_stats::top_users(&ctx.app.db, window, limit, false).await?)
}

async fn top_by_count(ctx: &Ctx, limit: i64, start_ts: Option<i64>) -> anyhow::Result<Vec<(i64, i64, i64)>> {
    let window = PaidWindow {
        start_ts,
        ..PaidWindow::default()
    };
    let rows = payment_stats::top_users(&ctx.app.db, window, limit, true).await?;
    Ok(rows
        .into_iter()
        .map(|(uid, total, count)| (uid, count, total))
        .collect())
}

struct TodayData {
    top_spenders: Vec<(i64, i64, i64)>,
    top_recharge: Vec<(i64, i64, i64)>,
    config_stats: TodayConfigStats,
    most_today: Option<(i64, i64)>,
    oldest: Option<(i64, i64)>,
    newest: Option<(i64, i64)>,
}

async fn today_data(ctx: &Ctx) -> anyhow::Result<TodayData> {
    let today_ts = day_start_ts(0);
    let db = &ctx.app.db;
    let (top_spenders, top_recharge, config_stats, oldest, newest) = tokio::join!(
        top_by_amount(ctx, 5, Some(today_ts)),
        top_by_count(ctx, 5, Some(today_ts)),
        services_repo::get_today_config_stats(db, today_ts, 5),
        payment_stats::payment_edge(db, false),
        payment_stats::payment_edge(db, true),
    );
    let top_spenders = top_spenders?;
    let most_today = top_spenders.first().map(|row| (row.0, row.1));
    Ok(TodayData {
        top_spenders,
        top_recharge: top_recharge?,
        config_stats,
        most_today,
        oldest: oldest?,
        newest: newest?,
    })
}

fn rank_line(rank: usize, uid: Option<i64>, detail: &str) -> String {
    format!("  {} {} — {detail}", medal(rank), code(&uid_text(uid)))
}

fn section(lines: &mut Vec<String>, emoji: &str, title: &str) {
    lines.push(String::new());
    lines.push(format!("{emoji} {}", bold(title)));
}

pub async fn build_top_customers_message(ctx: &Ctx, view: &str) -> anyhow::Result<String> {
    let mut lines: Vec<String>;
    match view {
        "spend" => {
            let top = top_by_amount(ctx, 10, None).await?;
            lines = vec![tr("admin_stats.top_spend_title", &[]), code(DIVIDER)];
            if top.is_empty() {
                lines.push(tr("admin_stats.no_data_line", &[]));
            }
            for (i, (uid, total, count)) in top.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    Some(*uid),
                    &tr(
                        "admin_stats.spend_detail",
                        &[("amount", &fmt_int_commas(*total)), ("count", &count)],
                    ),
                ));
            }
        }
        "recharge" => {
            let top = top_by_count(ctx, 10, None).await?;
            lines = vec![tr("admin_stats.top_recharge_title", &[]), code(DIVIDER)];
            if top.is_empty() {
                lines.push(tr("admin_stats.no_data_line", &[]));
            }
            for (i, (uid, count, total)) in top.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    Some(*uid),
                    &tr(
                        "admin_stats.recharge_detail",
                        &[("count", &count), ("amount", &fmt_int_commas(*total))],
                    ),
                ));
            }
        }
        "config" => {
            let top = services_repo::get_top_customers_by_config_count(&ctx.app.db, 10).await;
            lines = vec![tr("admin_stats.top_config_title", &[]), code(DIVIDER)];
            if top.is_empty() {
                lines.push(tr("admin_stats.no_data_line", &[]));
            }
            for (i, (uid, count)) in top.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    *uid,
                    &tr("admin_stats.config_detail", &[("count", &count)]),
                ));
            }
        }
        _ => {
            let data = today_data(ctx).await?;
            lines = vec![tr("admin_stats.today_title", &[]), code(DIVIDER)];

            section(&mut lines, "👑", &tr("admin_stats.today_best_title", &[]));
            match data.most_today {
                Some((uid, amount)) => lines.push(tr(
                    "admin_stats.today_best",
                    &[("user_id", &uid.to_string()), ("amount", &fmt_int_commas(amount))],
                )),
                None => lines.push(tr("admin_stats.no_purchase_line", &[])),
            }

            section(&mut lines, "💰", &tr("admin_stats.today_spenders_title", &[]));
            if data.top_spenders.is_empty() {
                lines.push("  • —".into());
            }
            for (i, (uid, total, count)) in data.top_spenders.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    Some(*uid),
                    &tr(
                        "admin_stats.spender_detail",
                        &[("amount", &fmt_int_commas(*total)), ("count", &count)],
                    ),
                ));
            }

            section(&mut lines, "🔢", &tr("admin_stats.today_recharge_title", &[]));
            if data.top_recharge.is_empty() {
                lines.push("  • —".into());
            }
            for (i, (uid, count, total)) in data.top_recharge.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    Some(*uid),
                    &tr(
                        "admin_stats.recharge_detail",
                        &[("count", &count), ("amount", &fmt_int_commas(*total))],
                    ),
                ));
            }

            section(
                &mut lines,
                "📦",
                &tr(
                    "admin_stats.today_configs_section",
                    &[("count", &fmt_int_commas(data.config_stats.total_today))],
                ),
            );
            if data.config_stats.top_buyers.is_empty() {
                lines.push(tr("admin_stats.no_config_sold_line", &[]));
            }
            for (i, (uid, count)) in data.config_stats.top_buyers.iter().enumerate() {
                lines.push(rank_line(
                    i + 1,
                    *uid,
                    &tr("admin_stats.config_detail", &[("count", &count)]),
                ));
            }

            section(&mut lines, "📌", &tr("admin_stats.records_title", &[]));
            match data.oldest {
                Some((uid, ts)) => lines.push(tr(
                    "admin_stats.oldest",
                    &[("user_id", &uid.to_string()), ("time", &fmt_ts(ts))],
                )),
                None => lines.push(tr("admin_stats.oldest_none", &[])),
            }
            match data.newest {
                Some((uid, ts)) => lines.push(tr(
                    "admin_stats.newest",
                    &[("user_id", &uid.to_string()), ("time", &fmt_ts(ts))],
                )),
                None => lines.push(tr("admin_stats.newest_none", &[])),
            }
        }
    }
    Ok(lines.join("\n"))
}

fn ranked_table(title: &str, headers: &[&str], rows: Vec<Vec<String>>, empty_text: &str) -> Block {
    let mut out: Vec<Vec<Cell>> = vec![headers.iter().map(|h| header(*h)).collect()];
    if rows.is_empty() {
        out.push(vec![span(empty_text, headers.len() as i32)]);
    } else {
        out.extend(rows.into_iter().map(|row| row.into_iter().map(cell).collect()));
    }
    table(title, out)
}

fn spend_table(top: &[(i64, i64, i64)], title: &str) -> Block {
    let rows = top
        .iter()
        .enumerate()
        .map(|(i, (uid, total, count))| {
            vec![
                medal(i + 1),
                uid.to_string(),
                tr("plan_buttons.price_toman", &[("price", &fmt_int_commas(*total))]),
                count.to_string(),
            ]
        })
        .collect();
    ranked_table(
        title,
        &[
            "#",
            &tr("admin_stats.user_header", &[]),
            &tr("admin_stats.spend_header", &[]),
            &tr("admin_stats.recharge_header", &[]),
        ],
        rows,
        &tr("admin_stats.no_data", &[]),
    )
}

fn recharge_table(top: &[(i64, i64, i64)], title: &str) -> Block {
    let rows = top
        .iter()
        .enumerate()
        .map(|(i, (uid, count, total))| {
            vec![
                medal(i + 1),
                uid.to_string(),
                count.to_string(),
                tr("plan_buttons.price_toman", &[("price", &fmt_int_commas(*total))]),
            ]
        })
        .collect();
    ranked_table(
        title,
        &[
            "#",
            &tr("admin_stats.user_header", &[]),
            &tr("admin_stats.recharge_header", &[]),
            &tr("admin_stats.spend_header", &[]),
        ],
        rows,
        &tr("admin_stats.no_data", &[]),
    )
}

fn config_table(top: &[(Option<i64>, i64)], title: &str, empty_text: &str) -> Block {
    let rows = top
        .iter()
        .enumerate()
        .map(|(i, (uid, count))| vec![medal(i + 1), uid_text(*uid), count.to_string()])
        .collect();
    ranked_table(
        title,
        &[
            "#",
            &tr("admin_stats.user_header", &[]),
            &tr("admin_stats.config_header", &[]),
        ],
        rows,
        empty_text,
    )
}

fn most_today_table(most_today: Option<(i64, i64)>) -> Block {
    let rows = most_today
        .map(|(uid, amount)| {
            vec![vec![
                uid.to_string(),
                tr("plan_buttons.price_toman", &[("price", &fmt_int_commas(amount))]),
            ]]
        })
        .unwrap_or_default();
    ranked_table(
        &tr("admin_stats.today_best_table", &[]),
        &[
            &tr("admin_stats.user_header", &[]),
            &tr("admin_stats.spend_header", &[]),
        ],
        rows,
        &tr("admin_stats.no_purchase", &[]),
    )
}

fn records_table(oldest: Option<(i64, i64)>, newest: Option<(i64, i64)>) -> Block {
    let row = |label: &str, record: Option<(i64, i64)>| match record {
        Some((uid, ts)) => vec![label.to_string(), uid.to_string(), fmt_ts(ts)],
        None => vec![label.to_string(), "—".into(), "—".into()],
    };
    ranked_table(
        &tr("admin_stats.records_table", &[]),
        &[
            &tr("admin_stats.type_header", &[]),
            &tr("admin_stats.user_header", &[]),
            &tr("admin_stats.date_header", &[]),
        ],
        vec![
            row(&tr("admin_stats.oldest_label", &[]), oldest),
            row(&tr("admin_stats.newest_label", &[]), newest),
        ],
        "—",
    )
}

fn top_view_button_rows(active: &str) -> Vec<Block> {
    let tabs = TOP_VIEWS
        .iter()
        .map(|(key, label_key)| {
            let label = tr(label_key, &[]);
            if *key == active {
                callback_button(&format!("• {label}"), format!("stats:top:{key}"), Style::Primary)
            } else {
                callback_button(&label, format!("stats:top:{key}"), Style::Plain)
            }
        })
        .collect();
    vec![
        button_row(tabs),
        divider(),
        button_row(vec![callback_button(
            &tr("common.back", &[]),
            "stats:main",
            Style::Plain,
        )]),
    ]
}

pub async fn top_customers_rich_blocks(ctx: &Ctx, view: &str) -> anyhow::Result<Vec<Block>> {
    let heading = match view {
        "spend" => tr("admin_stats.top_spend_heading", &[]),
        "recharge" => tr("admin_stats.top_recharge_heading", &[]),
        "config" => tr("admin_stats.top_config_heading", &[]),
        _ => tr("admin_stats.today_heading", &[]),
    };
    let mut blocks = vec![paragraph(rt_bold(&heading)), divider()];
    match view {
        "spend" => {
            let top = top_by_amount(ctx, 10, None).await?;
            blocks.push(spend_table(&top, &tr("admin_stats.spend_table", &[])));
        }
        "recharge" => {
            let top = top_by_count(ctx, 10, None).await?;
            blocks.push(recharge_table(&top, &tr("admin_stats.recharge_table", &[])));
        }
        "config" => {
            let top = services_repo::get_top_customers_by_config_count(&ctx.app.db, 10).await;
            blocks.push(config_table(
                &top,
                &tr("admin_stats.config_table", &[]),
                &tr("admin_stats.no_data", &[]),
            ));
        }
        _ => {
            let data = today_data(ctx).await?;
            blocks.push(most_today_table(data.most_today));
            blocks.push(divider());
            blocks.push(spend_table(
                &data.top_spenders,
                &tr("admin_stats.today_spenders_table", &[]),
            ));
            blocks.push(divider());
            blocks.push(recharge_table(
                &data.top_recharge,
                &tr("admin_stats.today_recharge_table", &[]),
            ));
            blocks.push(divider());
            blocks.push(config_table(
                &data.config_stats.top_buyers,
                &tr(
                    "admin_stats.today_configs_table",
                    &[("count", &fmt_int_commas(data.config_stats.total_today))],
                ),
                &tr("admin_stats.no_config_sold", &[]),
            ));
            blocks.push(divider());
            blocks.push(records_table(data.oldest, data.newest));
        }
    }
    blocks.push(divider());
    blocks.extend(top_view_button_rows(view));
    blocks.push(divider());
    blocks.push(footer(rt("Coded By @AmirKenzoo")));
    Ok(blocks)
}
