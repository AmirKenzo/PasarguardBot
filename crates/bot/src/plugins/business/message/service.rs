use chrono::TimeZone;
use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{services as services_repo, user as user_repo};
use pgb_services::business::ip_info::{get_ip_info, is_valid_domain, is_valid_ip, ping_ip};
use pgb_services::payments::stats::{GATEWAYS, PaidWindow, gateway_label, gateway_totals};
use pgb_services::payments::support::{py_str, truthy};
use pgb_telegram::format::pystr::py_int_str;
use serde_json::{Map, Value};

use super::texts;
use crate::keyboards::registry::static_text;
use crate::plugins::business::bot::{BusinessMessage, peer_user_id};
use crate::plugins::user::services::helpers::find_user;

fn after(msg: &str, prefixes: &[&str]) -> String {
    let mut text = msg.to_string();
    for prefix in prefixes {
        text = text.replace(prefix, "");
    }
    text.trim().to_string()
}

pub async fn handle_admin_commands(
    bm: &BusinessMessage,
    update: &tl::types::UpdateBotNewBusinessMessage,
    msg: &str,
) -> anyhow::Result<bool> {
    if msg == "id" {
        bm.edit_message(&texts::user_id_text(peer_user_id(&update.message)?))
            .await?;
        return Ok(true);
    }
    if msg == "admin" {
        bm.edit_message(static_text(texts::ADMIN_HELP_TEXT)).await?;
        return Ok(true);
    }
    if msg.starts_with("add ") || msg.starts_with("+ ") {
        handle_balance_change(bm, update, msg, true).await?;
        return Ok(true);
    }
    if msg.starts_with("remove ") || msg.starts_with("- ") {
        handle_balance_change(bm, update, msg, false).await?;
        return Ok(true);
    }
    if msg.starts_with("info ") || msg == "info" {
        handle_info_command(bm, update, msg).await?;
        return Ok(true);
    }
    if msg.starts_with("ip ") || msg.starts_with("ping ") {
        handle_ip_command(bm, msg).await?;
        return Ok(true);
    }
    Ok(false)
}

enum Parsed {
    Ok(i64, i64),
    Format,
    Numeric,
}

fn parse_user_amount(
    msg: &str,
    update: &tl::types::UpdateBotNewBusinessMessage,
    prefix: &str,
    alt_prefix: &str,
) -> anyhow::Result<Parsed> {
    let rest = if msg.starts_with(prefix) {
        msg.replace(prefix, "")
    } else if msg.starts_with(alt_prefix) {
        msg.replace(alt_prefix, "")
    } else {
        String::new()
    };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    let parse = |raw: &str| py_int_str(raw);
    Ok(match parts.as_slice() {
        [amount] => match parse(amount) {
            Some(amount) => Parsed::Ok(peer_user_id(&update.message)?, amount),
            None => Parsed::Numeric,
        },
        [user, amount] => match (parse(user), parse(amount)) {
            (Some(user), Some(amount)) => Parsed::Ok(user, amount),
            _ => Parsed::Numeric,
        },
        _ => Parsed::Format,
    })
}

async fn handle_balance_change(
    bm: &BusinessMessage,
    update: &tl::types::UpdateBotNewBusinessMessage,
    msg: &str,
    positive: bool,
) -> anyhow::Result<()> {
    let ctx = bm.ctx();
    let (parsed, format_error, numeric_error) = if positive {
        (
            parse_user_amount(msg, update, "add ", "+ "),
            static_text(texts::ADD_FORMAT_ERROR),
            static_text(texts::ADD_NUMERIC_ERROR),
        )
    } else {
        (
            parse_user_amount(msg, update, "remove ", "- "),
            static_text(texts::REMOVE_FORMAT_ERROR),
            static_text(texts::REMOVE_NUMERIC_ERROR),
        )
    };
    let (user_id, amount) = match parsed {
        Ok(Parsed::Ok(user_id, amount)) => (user_id, amount),
        Ok(Parsed::Format) => {
            bm.edit_message(format_error).await?;
            return Ok(());
        }
        Ok(Parsed::Numeric) => {
            bm.edit_message(numeric_error).await?;
            return Ok(());
        }
        Err(err) => {
            bm.edit_message(&texts::generic_error_text(&err.to_string()))
                .await?;
            return Ok(());
        }
    };
    let outcome = async {
        let db = &ctx.app.db;
        let Some(user) = find_user(ctx, user_id).await else {
            bm.edit_message(&texts::user_not_found_error(user_id)).await?;
            return anyhow::Ok(());
        };
        let old_balance = user.amount.unwrap_or(0);
        let change = Change::new(Reason::AdminAdjust);
        let new_balance = if positive {
            user_repo::add_money(db, user_id, amount, &change).await?
        } else {
            user_repo::debit_money_if_sufficient(db, user_id, amount, &change).await?
        };
        let Some(new_balance) = new_balance else {
            bm.edit_message(&texts::insufficient_balance_text(old_balance, amount))
                .await?;
            return Ok(());
        };
        let text = if positive {
            texts::balance_added_text(user_id, old_balance, amount, new_balance)
        } else {
            texts::balance_removed_text(user_id, old_balance, amount, new_balance)
        };
        bm.edit_message(&text).await?;
        Ok(())
    };
    if let Err(err) = outcome.await {
        bm.edit_message(&texts::generic_error_text(&err.to_string()))
            .await?;
    }
    Ok(())
}

async fn handle_info_command(
    bm: &BusinessMessage,
    update: &tl::types::UpdateBotNewBusinessMessage,
    msg: &str,
) -> anyhow::Result<()> {
    let ctx = bm.ctx();
    let user_id = if msg == "info" {
        peer_user_id(&update.message)?
    } else {
        let raw = msg.replace("info ", "");
        let raw = raw.trim();
        if raw.is_empty() {
            peer_user_id(&update.message)?
        } else {
            match py_int_str(raw) {
                Some(id) => id,
                None => {
                    bm.edit_message(static_text(texts::INFO_ID_ERROR)).await?;
                    return Ok(());
                }
            }
        }
    };
    let outcome = async {
        let db = &ctx.app.db;
        let Some(user) = find_user(ctx, user_id).await else {
            bm.edit_message(&texts::user_not_found_error(user_id)).await?;
            return anyhow::Ok(());
        };
        let payments = gateway_totals(
            db,
            PaidWindow {
                user_id: Some(user_id),
                ..PaidWindow::default()
            },
        )
        .await?;
        let total_purchases = payments.get("total").count;
        let total_amount_spent = payments.get("total").total_amount;
        let user_services = services_repo::get_services_reverse(db, user_id).await;
        let active_services = user_services.iter().filter(|s| s.enable).count();
        let total_volume: i64 = user_services.iter().map(|s| s.package_size.unwrap_or(0)).sum();
        let total_volume_gb = if total_volume != 0 {
            total_volume as f64 / 1024f64.powi(3)
        } else {
            0.0
        };
        let ref_user = match user.r#ref.filter(|id| *id != 0) {
            Some(ref_id) => find_user(ctx, ref_id).await,
            None => None,
        };
        let join_date = user
            .time_s
            .filter(|ts| *ts != 0)
            .and_then(|ts| chrono::Local.timestamp_opt(ts, 0).single())
            .map_or(tr("format.unknown", &[]), |dt| {
                dt.format("%Y/%m/%d %H:%M").to_string()
            });
        let mut transaction_details = String::new();
        for method in GATEWAYS {
            let item = payments.get(method);
            if item.count > 0 {
                transaction_details.push_str(&tr(
                    "business.gateway_line",
                    &[
                        ("gateway", &gateway_label(method)),
                        ("count", &item.count),
                        ("amount", &fmt_int_commas(item.total_amount)),
                    ],
                ));
            }
        }
        let number = user
            .number
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| tr("business.number_missing", &[]));
        let language = if user.language == "fa" {
            tr("business.language_fa", &[])
        } else {
            tr("business.language_en", &[])
        };
        let trial = if user.tested == Some(true) {
            tr("business.trial_used", &[])
        } else {
            tr("business.trial_unused", &[])
        };
        let info_text = tr(
            "business.user_info",
            &[
                ("id", &user.id),
                ("joined", &join_date),
                ("number", &number),
                ("balance", &fmt_int_commas(user.amount.unwrap_or(0))),
                ("invited", &user.invite.unwrap_or(0)),
                ("gateways", &transaction_details),
                ("purchases", &total_purchases),
                ("spent", &fmt_int_commas(total_amount_spent)),
                ("services", &user_services.len()),
                ("active", &active_services),
                ("volume", &format!("{:.2}", total_volume_gb)),
                (
                    "referrer",
                    &ref_user.map_or(tr("common.none", &[]), |r| format!("`{}`", r.id)),
                ),
                ("language", &language),
                ("trial", &trial),
            ],
        );
        bm.edit_message(&info_text).await?;
        Ok(())
    };
    if let Err(err) = outcome.await {
        bm.edit_message(&texts::generic_error_text(&err.to_string()))
            .await?;
    }
    Ok(())
}

fn field(data: &Map<String, Value>, key: &str, default: &str) -> String {
    match data.get(key) {
        None => default.to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_str(other),
    }
}

fn field_truthy(data: &Map<String, Value>, key: &str) -> bool {
    data.get(key).is_some_and(truthy)
}

async fn handle_ip_command(bm: &BusinessMessage, msg: &str) -> anyhow::Result<()> {
    let outcome = async {
        let ip_or_domain = after(msg, &["ip ", "ping "]);
        if ip_or_domain.is_empty() {
            bm.edit_message(static_text(texts::IP_EMPTY_ERROR)).await?;
            return anyhow::Ok(());
        }
        bm.edit_message(&tr("business.ip_checking", &[("target", &ip_or_domain)]))
            .await?;
        if !(is_valid_ip(&ip_or_domain) || is_valid_domain(&ip_or_domain)) {
            bm.edit_message(static_text(texts::IP_INVALID_ERROR)).await?;
            return Ok(());
        }
        let (ip_data, error) = get_ip_info(&ip_or_domain).await;
        if let Some(error) = error.filter(|e| !e.is_empty()) {
            bm.edit_message(&texts::generic_error_text(&error)).await?;
            return Ok(());
        }
        let Some(ip_data) = ip_data.filter(|data| !data.is_empty()) else {
            bm.edit_message(static_text(texts::IP_NOT_FOUND)).await?;
            return Ok(());
        };
        let unknown = static_text("format.unknown");
        let query_ip = field(&ip_data, "query", &ip_or_domain);
        let country = field(&ip_data, "country", unknown);
        let country_code = field(&ip_data, "countryCode", "N/A");
        let region = field(&ip_data, "regionName", unknown);
        let city = field(&ip_data, "city", unknown);
        let isp = field(&ip_data, "isp", unknown);
        let org = field(&ip_data, "org", unknown);
        let asn = field(&ip_data, "as", unknown);
        let asname = field(&ip_data, "asname", unknown);
        let timezone = field(&ip_data, "timezone", unknown);
        let lat = field(&ip_data, "lat", "0");
        let lon = field(&ip_data, "lon", "0");
        let has_coords = field_truthy(&ip_data, "lat") && field_truthy(&ip_data, "lon");
        let reverse = field(&ip_data, "reverse", unknown);
        let reverse_truthy = ip_data.get("reverse").is_none_or(truthy);

        bm.edit_message(&tr("business.ip_pinging", &[("target", &ip_or_domain)]))
            .await?;
        let (ping_success, ping_result) = ping_ip(&query_ip).await;
        let ping_status = if ping_success {
            tr("business.online", &[])
        } else {
            tr("business.offline", &[])
        };
        let yes_no = |key: &str| {
            if field_truthy(&ip_data, key) {
                tr("common.yes", &[])
            } else {
                tr("common.no", &[])
            }
        };

        let mut info_text = tr("business.ip_title", &[]);
        info_text += &format!("`{msg}`\n");
        info_text += &format!("📍 **IP:** `{query_ip}`\n");
        if reverse_truthy && reverse != unknown {
            info_text += &format!("🔗 **Reverse DNS:** `{reverse}`\n");
        }
        info_text += &tr("business.location_title", &[]);
        info_text += &tr(
            "business.country",
            &[("country", &country), ("code", &country_code)],
        );
        info_text += &tr("business.region", &[("region", &region)]);
        info_text += &tr("business.city", &[("city", &city)]);
        info_text += &tr("business.timezone", &[("timezone", &timezone)]);
        if has_coords {
            info_text += &tr("business.coordinates", &[("lat", &lat), ("lon", &lon)]);
        }
        info_text += &tr("business.network_title", &[]);
        info_text += &format!("• ISP: `{isp}`\n");
        if ip_data.get("org").is_none_or(truthy) && org != isp {
            info_text += &tr("business.organization", &[("name", &org)]);
        }
        if asn != unknown {
            info_text += &format!("• ASN: `{asn}`\n");
        }
        if ip_data.get("asname").is_none_or(truthy) && asname != unknown {
            info_text += &format!("• AS Name: `{asname}`\n");
        }
        info_text += &tr("business.status_title", &[]);
        info_text += &tr("business.ping", &[("status", &ping_status)]);
        if ping_success {
            info_text += &tr("business.ping_details", &[("details", &ping_result)]);
        }
        info_text += &tr("business.mobile", &[("state", &yes_no("mobile"))]);
        info_text += &tr("business.proxy", &[("state", &yes_no("proxy"))]);
        info_text += &tr("business.hosting", &[("state", &yes_no("hosting"))]);
        bm.edit_message(&info_text).await?;
        Ok(())
    };
    if let Err(err) = outcome.await {
        bm.edit_message(&texts::generic_error_text(&err.to_string()))
            .await?;
    }
    Ok(())
}
