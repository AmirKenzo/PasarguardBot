use std::str::FromStr;
use std::time::{Duration, Instant};

use pgb_core::Db;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa, fa_with};
use pgb_core::send_queue::Button;
use pgb_domain::db::{DbResult, SqlValue};
use pgb_domain::format::conversions::{
    convert_storage, convert_storage_in, gigabytes_to_bytes, plan_duration_to_expire,
};
use pgb_domain::format::{PyNum, format_ip_limit, format_ip_limit_in, time_date};
use pgb_domain::models::{Plan, Service};
use pgb_domain::pyfmt::{fmt_fixed, fmt_int_commas};
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, panels, plans, services, user as user_repo};
use pgb_panel::models::{DataLimitResetStrategy, UserCreate};
use pgb_telegram::ParseMode;
use rand::Rng;
use serde_json::Value;

use super::direct_pay::bot_text;
use super::home_markup::send_with_home_keyboard;
use super::media::{create_qr_code, send_photo_and_text};
use super::panel_tools::{
    add_panel_user, format_subscription_links_for_message, get_selected_single_config_links_text,
    panel_client,
};
use super::purchase_report::send_purchase_report;
use super::referral_rewards::process_referral_reward_payout;
use super::refund::give_back;
use super::sticky_discount::claim_discount_use;
use super::user_state::{clear_user, get_data_many, set_step};
use crate::panels::custom_buy::panel_custom_buy_settings;
use crate::panels::groups::panel_group_ids;
use crate::payments::support::{log_type, parse_py_float, py_int, py_str, send_text, truthy};
use crate::{Ctx, LogText};

const CUSTOM_PLAN_ID: &str = "custom";
const USERNAME_CONFLICT_CODES: [u16; 3] = [409, 400, 422];

#[derive(Debug, thiserror::Error)]
#[error("could not confirm the service {0}")]
pub struct UnconfirmedService(pub String);

pub struct VpnPurchase {
    pub user_id: i64,
    pub amount: i64,
    pub gig: Value,
    pub panel_code: Value,
    pub selected_plan_id: Value,
    pub username: String,
    pub discount_code: Option<String>,
    pub custom_days: Value,
    pub custom_ip_limit: Value,
    pub custom_price: Value,
}

pub fn is_custom_plan_id(plan_id: &Value) -> bool {
    let text = if truthy(plan_id) {
        py_str(plan_id)
    } else {
        String::new()
    };
    text.trim().to_lowercase() == CUSTOM_PLAN_ID
}

fn value_float(value: &Value) -> anyhow::Result<f64> {
    match value {
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0)),
        Value::Bool(flag) => Ok(f64::from(u8::from(*flag))),
        Value::String(text) => {
            parse_py_float(text).ok_or_else(|| anyhow::anyhow!("could not convert {text:?} to float"))
        }
        other => anyhow::bail!("float() argument must be a number, not {other}"),
    }
}

fn value_int(value: &Value) -> anyhow::Result<i64> {
    py_int(value).ok_or_else(|| anyhow::anyhow!("invalid literal for int(): {value}"))
}

pub fn custom_plan(storage_gb: f64, duration_days: i64, price: i64, ip_limit: i64) -> Plan {
    Plan {
        id: 0,
        price: price as f64,
        storage: storage_gb,
        duration: duration_days,
        panel_code: 0,
        plan_type: "volume".into(),
        data_limit_reset_strategy: "no_reset".into(),
        ip_limit,
        display_button_text: None,
        button_style: None,
        button_icon: None,
    }
}

async fn resolve_plan(ctx: &Ctx, order: &VpnPurchase) -> anyhow::Result<Option<Plan>> {
    if !is_custom_plan_id(&order.selected_plan_id) {
        return Ok(match py_int(&order.selected_plan_id) {
            Some(plan_id) => plans::get_plan(&ctx.app.db, plan_id).await,
            None => None,
        });
    }
    let (mut days, mut price, mut ip_limit) = (
        order.custom_days.clone(),
        order.custom_price.clone(),
        order.custom_ip_limit.clone(),
    );
    if days.is_null() || price.is_null() || ip_limit.is_null() {
        let session = get_data_many(
            ctx,
            order.user_id,
            &["custom_days", "custom_price", "custom_ip_limit"],
        )
        .await;
        let take = |current: Value, key: &str| {
            if current.is_null() {
                session.get(key).cloned().unwrap_or(Value::Null)
            } else {
                current
            }
        };
        days = take(days, "custom_days");
        price = take(price, "custom_price");
        ip_limit = take(ip_limit, "custom_ip_limit");
    }
    if order.gig.is_null() || days.is_null() || price.is_null() {
        return Ok(None);
    }
    let ip_limit = if truthy(&ip_limit) {
        value_int(&ip_limit)?
    } else {
        0
    };
    Ok(Some(custom_plan(
        value_float(&order.gig)?,
        value_int(&days)?,
        value_float(&price)?.trunc() as i64,
        ip_limit,
    )))
}

fn new_service_code() -> i64 {
    rand::rng().random_range(10000..=9_999_999)
}

enum SavedService {
    Saved(i64),
    Absent,
    Unknown,
}

// A failed insert may still have been committed, so the row is looked up before inserting again.
async fn save_new_service<F, Fut>(db: &Db, row: Vec<(&'static str, SqlValue)>, find: F) -> SavedService
where
    F: Fn() -> Fut,
    Fut: Future<Output = DbResult<Option<Service>>>,
{
    let mut absent = true;
    for attempt in 1..=3u64 {
        if absent {
            let code = new_service_code();
            let mut values = row.clone();
            values.push(("code", code.into()));
            match services::create_service(db, values).await {
                Ok((true, _)) => return SavedService::Saved(code),
                Ok((false, message)) => tracing::warn!("saving a purchase failed: {message}"),
                Err(err) => tracing::warn!("saving a purchase failed: {err}"),
            }
        }
        tokio::time::sleep(Duration::from_millis(300 * attempt)).await;
        absent = match find().await {
            Ok(Some(service)) => return SavedService::Saved(service.code),
            Ok(None) => true,
            Err(err) => {
                tracing::warn!("looking up a purchased service failed: {err}");
                false
            }
        };
    }
    if absent {
        SavedService::Absent
    } else {
        SavedService::Unknown
    }
}

async fn refuse(ctx: &Ctx, user_id: i64, reason: &str, text: &str) -> anyhow::Result<(bool, String)> {
    if let Err(err) = send_with_home_keyboard(ctx, user_id, text).await {
        tracing::warn!("purchase refusal {reason} not sent user={user_id}: {err}");
    }
    Ok((false, reason.to_string()))
}

pub async fn create_vpn_purchase_for_user(ctx: &Ctx, order: VpnPurchase) -> anyhow::Result<(bool, String)> {
    let db = &ctx.app.db;
    let user_id = order.user_id;
    let amount = order.amount;
    let custom = is_custom_plan_id(&order.selected_plan_id);
    let plan = resolve_plan(ctx, &order).await?;
    let Some(plan) =
        plan.filter(|_| !order.gig.is_null() && !order.panel_code.is_null() && !order.username.is_empty())
    else {
        return refuse(ctx, user_id, "missing_context", fa("services.details_missing")).await;
    };
    let panel = match py_int(&order.panel_code) {
        Some(code) => panels::get_panel_by_code(db, code).await?,
        None => None,
    };
    let Some(panel) = panel else {
        return refuse(ctx, user_id, "panel_not_found", fa("manage_user.panel_not_found")).await;
    };
    if !custom && plan.panel_code != panel.code {
        return refuse(ctx, user_id, "plan_not_found", fa("services.details_missing")).await;
    }
    if custom {
        // The session keeps the price of the panel it was made for.
        let settings = panel_custom_buy_settings(&panel);
        if !settings.is_ready() {
            return refuse(ctx, user_id, "custom_disabled", fa("shop.custom_disabled")).await;
        }
        if settings.price(plan.storage, plan.duration) != plan.price as i64 {
            let text = fa("shop.custom_price_changed");
            return refuse(ctx, user_id, "custom_price_changed", text).await;
        }
    }

    let client = panel_client(&panel);
    let group_ids = panel_group_ids(ctx, &panel).await?;

    let mut reset = DataLimitResetStrategy::NoReset;
    if (plan.plan_type == "fair_usage" || plan.plan_type == "fair")
        && !plan.data_limit_reset_strategy.is_empty()
    {
        reset = DataLimitResetStrategy::from_str(&plan.data_limit_reset_strategy)
            .map_err(|err| anyhow::anyhow!(err))?;
    }

    let gig = value_float(&order.gig)?;
    let username = order.username.clone();
    let started = Instant::now();
    let mut new_user = UserCreate::new(username.clone());
    new_user.group_ids = Some(group_ids);
    let data_limit = gigabytes_to_bytes(gig);
    new_user.data_limit = Some(data_limit);
    let expire = plan_duration_to_expire(plan.duration);
    new_user.expire = expire.map(Into::into);
    new_user.hwid_limit = (plan.ip_limit > 0).then_some(plan.ip_limit);
    new_user.note = Some(user_id.to_string());
    new_user.data_limit_reset_strategy = Some(reset);

    let stamp = time_date(None)?;

    let discount_code = order.discount_code.clone();
    if let Some(code) = &discount_code
        && !claim_discount_use(ctx, code, user_id).await
    {
        return refuse(
            ctx,
            user_id,
            "discount_unavailable",
            fa("api_services.discount_used_up"),
        )
        .await;
    }
    let change = Change::new(Reason::Purchase).about("service", &new_user.username);
    let debited = user_repo::debit_money_if_sufficient(db, user_id, amount, &change).await;
    let Ok(Some(new_amount)) = debited else {
        if let Some(code) = &discount_code {
            discount_codes::release_discount_use(db, code).await;
        }
        debited?;
        return refuse(ctx, user_id, "insufficient_balance", fa("services.wallet_short")).await;
    };
    let added_user = match add_panel_user(db, &client, panel.code, user_id, &new_user).await {
        Ok(user) => user,
        Err(err) => {
            give_back(ctx, user_id, amount, &change, discount_code.as_deref()).await;
            if err
                .status()
                .is_some_and(|status| USERNAME_CONFLICT_CODES.contains(&status))
            {
                return Ok((false, "username_conflict".into()));
            }
            tracing::error!(
                "panel user {username} was not created for user={user_id}, {amount} given back: {err}"
            );
            return Err(err.into());
        }
    };

    let elapsed = started.elapsed().as_secs_f64();

    // Saved before anything else can fail: the customer has paid and the panel user exists.
    let row = vec![
        ("username", username.clone().into()),
        ("enable", true.into()),
        ("in_panel", panel.code.into()),
        ("panel_userid", added_user.id.into()),
        ("id", user_id.into()),
        ("package_size", data_limit.into()),
        ("createtime", stamp.stamp.into()),
        ("period_start", stamp.stamp.into()),
        ("expiration_time", expire.into()),
        (
            "data_limit_reset_strategy",
            plan.data_limit_reset_strategy.clone().into(),
        ),
        ("ip_limit", plan.ip_limit.into()),
        ("is_test", false.into()),
    ];
    let code_service = match save_new_service(db, row, || {
        services::find_by_panel_user(db, panel.code, added_user.id, &username, user_id)
    })
    .await
    {
        SavedService::Saved(code) => code,
        SavedService::Unknown => {
            // The row may exist, so neither the panel user nor the payment is undone here.
            tracing::error!(
                "service {username} of user={user_id} is on the panel but its database row could not be confirmed; {amount} was charged and not refunded"
            );
            return Err(UnconfirmedService(username).into());
        }
        SavedService::Absent => {
            if let Err(err) = client.remove_user_by_id(added_user.id).await {
                tracing::error!(
                    "could not remove unsaved user {username} of user={user_id} from the panel: {err}"
                );
            }
            give_back(ctx, user_id, amount, &change, discount_code.as_deref()).await;
            anyhow::bail!("could not save the service {username}");
        }
    };

    let creation_time = if elapsed < 1.0 {
        fa_with(
            "purchase.milliseconds",
            &[("count", &fmt_fixed(elapsed * 1000.0, 0))],
        )
    } else {
        fa_with("format.seconds", &[("count", &fmt_fixed(elapsed, 2))])
    };

    let raw_url = added_user.subscription_url.clone().unwrap_or_default();
    let subscription_url = if raw_url.starts_with("http") {
        raw_url
    } else {
        format!("{}{raw_url}", panel.base_url)
    };
    let (links_text, primary_url) = format_subscription_links_for_message(
        &panel,
        &subscription_url,
        fa("purchase.subscription_link"),
        fa("purchase.tunnel_link"),
    );
    let single_links = get_selected_single_config_links_text(&panel, Some(added_user.id)).await;
    let single_links_section = if single_links.is_empty() {
        String::new()
    } else {
        fa_with("trial.single_links", &[("links", &single_links)])
    };
    let qr = create_qr_code(&primary_url);
    let ip_limit_text = format_ip_limit(Some(plan.ip_limit));
    let volume_text = convert_storage(
        PyNum::Float(gig),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );

    let text = bot_text(ctx, user_id, "config_purchase_success_message")
        .await
        .replace("{service_code}", &code_service.to_string())
        .replace("{account_name}", &username)
        .replace("{volume}", &volume_text)
        .replace("{duration}", &plan.duration.to_string())
        .replace("{user_limit}", &ip_limit_text)
        .replace("{price}", &fmt_int_commas(amount))
        .replace("{subscription_url}", &links_text)
        .replace("{config_links}", &single_links)
        .replace("{config_links_with_txt}", &single_links_section)
        .replace("{amount_deducted}", &fmt_int_commas(amount))
        .replace("{new_balance}", &fmt_int_commas(new_amount))
        .replace("{creation_time}", &creation_time);
    let render = |lang: &str| {
        let volume = convert_storage_in(
            PyNum::Float(gig),
            Some(&plan.plan_type),
            Some(&plan.data_limit_reset_strategy),
            false,
            lang,
        );
        let users = format_ip_limit_in(Some(plan.ip_limit), lang);
        let (price, balance) = (fmt_int_commas(amount), fmt_int_commas(new_amount));
        let mut values: Vec<Placeholder<'_>> = vec![
            ("user_id", &user_id),
            ("date", &stamp.mf),
            ("jalali_date", &stamp.jf),
            ("code", &code_service),
            ("name", &username),
            ("volume", &volume),
            ("users", &users),
            ("price", &price),
            ("balance", &balance),
        ];
        let key = match &discount_code {
            Some(code) => {
                values.push(("discount_code", code));
                "admin_logs.bought_with_discount"
            }
            None => "admin_logs.bought",
        };
        values.push(("links", &links_text));
        I18n::global().t(key, Some(lang), &values)
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE), render("en"));

    match user_repo::read_user(db, user_id).await {
        Ok(Some(user)) => {
            if let Some(referrer) = user.r#ref.filter(|r| *r != 0) {
                process_referral_reward_payout(ctx, referrer, user_id, amount).await;
            }
        }
        Ok(None) => {}
        Err(err) => tracing::error!("Error processing referral rewards: {err}"),
    }

    clear_user(ctx, user_id).await;
    ctx.enqueue_log_markdown(log_type::OTHER, log).await;
    send_purchase_report(
        ctx,
        user_id,
        Some(&panel.name),
        &fa_with("services.duration_days", &[("days", &plan.duration)]),
        &volume_text,
        amount,
    )
    .await;
    // The purchase is complete from here on; a message Telegram refuses must not report it failed.
    if let Err(err) = send_with_home_keyboard(ctx, user_id, "✅").await {
        tracing::warn!("purchase notify user={user_id} service={code_service}: {err}");
    }
    set_step(ctx, user_id, "home").await;
    let buttons = vec![
        vec![Button::WebView {
            text: fa("trial.details_button").into(),
            url: primary_url.clone(),
            style: None,
        }],
        vec![Button::Copy {
            text: fa("trial.copy_button").into(),
            copy_text: primary_url.clone(),
            style: None,
        }],
    ];
    let short_caption = fa_with(
        "purchase.created",
        &[
            ("code", &code_service),
            ("name", &username),
            ("url", &primary_url),
        ],
    );
    let sent = match qr {
        Ok(qr) => {
            send_photo_and_text(
                ctx,
                user_id,
                qr,
                format!("{code_service}.png"),
                &text,
                &short_caption,
                Some(buttons),
            )
            .await
        }
        Err(err) => {
            tracing::warn!("no QR code for service={code_service}: {err}");
            send_text(ctx, user_id, &text, ParseMode::CustomMarkdown, None).await
        }
    };
    if let Err(err) = sent {
        tracing::warn!("purchase details not sent user={user_id} service={code_service}: {err}");
    }
    Ok((true, String::new()))
}
