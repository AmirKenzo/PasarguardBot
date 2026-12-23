use pgb_core::i18n::fa;
use pgb_core::send_queue::{Button, Outgoing, Target};
use pgb_domain::format::time_date;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{bot_texts, log_channels};
use tokio::sync::OnceCell;

use super::direct_pay::default_text;
use crate::Ctx;
use crate::payments::support::log_type;

const TEXT_KEY: &str = "purchase_report_message";
const VISIBLE_ID_DIGITS: usize = 5;

pub fn mask_user_id(user_id: i64) -> String {
    let digits = user_id.to_string();
    let len = digits.chars().count();
    let visible = VISIBLE_ID_DIGITS.min(len.saturating_sub(1));
    let shown: String = digits.chars().take(visible).collect();
    format!("{shown}{}", "*".repeat(len - visible))
}

async fn buy_button(ctx: &Ctx) -> Option<Vec<Vec<Button>>> {
    static USERNAME: OnceCell<Option<String>> = OnceCell::const_new();
    let username = USERNAME
        .get_or_init(|| async {
            match ctx.tg.get_me().await {
                Ok(me) => me.username.filter(|name| !name.is_empty()),
                Err(err) => {
                    tracing::warn!("Could not resolve the bot username for the purchase report: {err}");
                    None
                }
            }
        })
        .await
        .clone()?;
    Some(vec![vec![Button::url(
        fa("purchase.report_button"),
        format!("https://t.me/{username}"),
    )]])
}

async fn post_report(ctx: &Ctx, values: Vec<(&str, String)>) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    if log_channels::get_log_channel_destination(db, log_type::PURCHASE)
        .await?
        .is_none()
    {
        return Ok(());
    }
    let stamp = time_date(None)?;
    let template = match bot_texts::get_text(db, TEXT_KEY, None).await {
        Some(text) if !text.is_empty() => text,
        _ => default_text(ctx, TEXT_KEY),
    };
    if template.is_empty() {
        return Ok(());
    }
    let time = stamp
        .jf
        .split_once(' ')
        .map_or(stamp.jf.as_str(), |(_, rest)| rest)
        .to_string();
    let mut message = template;
    for (key, value) in values
        .into_iter()
        .chain([("date", stamp.j.clone()), ("time", time)])
    {
        message = message.replace(&format!("{{{key}}}"), &value);
    }
    let mut outgoing = Outgoing::text(message);
    if let Some(rows) = buy_button(ctx).await {
        outgoing = outgoing.with_buttons(rows);
    }
    ctx.enqueue(Target::LogType(log_type::PURCHASE.to_string()), outgoing)
        .await;
    Ok(())
}

fn or_dash(value: &str) -> String {
    if value.is_empty() {
        "—".to_string()
    } else {
        value.to_string()
    }
}

pub async fn send_purchase_report(
    ctx: &Ctx,
    user_id: i64,
    panel_name: Option<&str>,
    plan_label: &str,
    service_label: &str,
    price: i64,
) {
    let values = vec![
        ("user", mask_user_id(user_id)),
        ("panel", or_dash(panel_name.unwrap_or(""))),
        ("plan", or_dash(plan_label)),
        ("service", or_dash(service_label)),
        ("price", fmt_int_commas(price)),
    ];
    if let Err(err) = post_report(ctx, values).await {
        // A missing sales post must never cost the customer their purchase.
        tracing::error!("Failed to send the purchase report: {err:#}");
    }
}
