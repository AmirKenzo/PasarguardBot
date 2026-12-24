use std::time::Instant;

use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::crypto::encrypt_data;
use pgb_domain::format::conversions::{day_to_timestamp, gigabytes_to_bytes};
use pgb_domain::format::{PyNum, format_size};
use pgb_domain::models::ResellerPlan;
use pgb_domain::pyfmt::{fmt_g, fmt_int_commas, json_dumps_unicode};
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, reseller_accounts, reseller_plans, secrets, user as user_repo};
use pgb_panel::models::{AdminCreate, RoleLimits};
use pgb_telegram::ParseMode;
use rand::Rng;
use rand::seq::SliceRandom;
use serde_json::{Map, Value, json};

use super::home_markup::send_with_home_keyboard;
use super::panel_tools::subscription_settings;
use super::refund::give_back;
use super::sticky_discount::claim_discount_use;
use super::user_state::{clear_user, set_step};
use crate::panels::admins::{find_admin_by_username, remove_reseller_admin};
use crate::panels::auth::{Panel, load_panel, with_auth_retry};
use crate::payments::support::{parse_py_float, py_int, py_str, send_text, truthy};
use crate::reseller::logging::{EVENT_PURCHASE, ResellerLog, send_reseller_log};
use crate::reseller::purchase_quote::purchase_error_message;
use crate::{Ctx, LogText};

const VOLUME_MODES: [&str; 2] = ["per_gb", "per_tb"];
const SPECIAL_CHARS: &str = "!@#$%^&*()-_=+";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const DIGITS: &str = "0123456789";

pub struct ResellerPurchase {
    pub user_id: i64,
    pub amount: i64,
    pub reseller_plan_id: Value,
    pub reseller_panel_code: Value,
    pub reseller_username: String,
    pub reseller_volume: Value,
    pub discount_code: Option<String>,
}

pub fn validate_volume(plan: &ResellerPlan, volume: f64) -> (bool, String) {
    if !VOLUME_MODES.contains(&plan.pricing_mode.as_str()) {
        return (true, String::new());
    }
    if !volume.is_finite() || volume <= 0.0 {
        return (false, fa("reseller_volume.not_positive").into());
    }
    if plan.min_volume != 0.0 && volume < plan.min_volume {
        return (
            false,
            fa_with(
                "reseller_volume.below_min",
                &[("volume", &fmt_g(plan.min_volume))],
            ),
        );
    }
    if plan.max_volume != 0.0 && volume > plan.max_volume {
        return (
            false,
            fa_with(
                "reseller_volume.above_max",
                &[("volume", &fmt_g(plan.max_volume))],
            ),
        );
    }
    if plan.volume_step > 0.0 {
        let step = plan.volume_step;
        let remainder = (volume - plan.min_volume).rem_euclid(step);
        if remainder > 1e-9 && (remainder - step).abs() > 1e-9 {
            return (
                false,
                fa_with("reseller_volume.bad_step", &[("step", &fmt_g(step))]),
            );
        }
    }
    (true, String::new())
}

pub fn volume_unit_label(mode: &str) -> &'static str {
    if mode == "per_tb" {
        fa("reseller_volume.terabytes")
    } else {
        fa("reseller_volume.gigabytes")
    }
}

fn pick(rng: &mut impl Rng, alphabet: &str) -> char {
    let chars: Vec<char> = alphabet.chars().collect();
    chars[rng.random_range(0..chars.len())]
}

pub fn generate_admin_password(length: usize, username: Option<&str>) -> String {
    let length = length.max(12);
    let safe = format!("{UPPER}{LOWER}{DIGITS}{SPECIAL_CHARS}");
    let mut rng = rand::rng();
    for _ in 0..32 {
        let mut parts = vec![
            pick(&mut rng, UPPER),
            pick(&mut rng, UPPER),
            pick(&mut rng, LOWER),
            pick(&mut rng, LOWER),
            pick(&mut rng, DIGITS),
            pick(&mut rng, DIGITS),
            pick(&mut rng, SPECIAL_CHARS),
        ];
        while parts.len() < length {
            parts.push(pick(&mut rng, &safe));
        }
        parts.shuffle(&mut rng);
        let password: String = parts.into_iter().collect();
        if password.contains('"') {
            continue;
        }
        if let Some(name) = username.filter(|n| !n.is_empty())
            && password.to_lowercase().contains(&name.to_lowercase())
        {
            continue;
        }
        return password;
    }
    let suffix = hex::encode(rng.random::<[u8; 4]>());
    let c: Vec<char> = suffix.chars().collect();
    format!(
        "Pg{}A{}b{}c{}!{}",
        c[0].to_ascii_uppercase(),
        c[1].to_ascii_uppercase(),
        c[2],
        c[3],
        &suffix[4..8]
    )
}

pub fn compute_data_limit(plan: &ResellerPlan, volume: Option<f64>) -> i64 {
    match volume {
        Some(volume) if VOLUME_MODES.contains(&plan.pricing_mode.as_str()) && volume > 0.0 => {
            if plan.pricing_mode == "per_tb" {
                gigabytes_to_bytes(volume * 1024.0)
            } else {
                gigabytes_to_bytes(volume)
            }
        }
        _ => plan.data_limit,
    }
}

fn compute_expiration(plan: &ResellerPlan) -> Option<i64> {
    (plan.duration > 0).then(|| day_to_timestamp(plan.duration))
}

fn role_limits(plan: &ResellerPlan) -> anyhow::Result<Option<RoleLimits>> {
    let mut limits = Map::new();
    if let Some(Value::Object(overrides)) =
        reseller_plans::parse_json_field(plan.permission_overrides.as_deref())
    {
        limits.extend(overrides);
    }
    let max_users = plan.max_users;
    if max_users > 0 && !limits.contains_key("max_users") {
        limits.insert("max_users".into(), Value::from(max_users));
    }
    if limits.is_empty() {
        return Ok((max_users != 0).then(|| RoleLimits::max_users(max_users)));
    }
    Ok(Some(RoleLimits::from_value(Value::Object(limits))?))
}

fn admin_create_payload(
    plan: &ResellerPlan,
    username: &str,
    password: &str,
    telegram_id: i64,
    data_limit: i64,
) -> anyhow::Result<AdminCreate> {
    Ok(AdminCreate {
        username: username.trim().to_string(),
        password: password.to_string(),
        role_id: plan.role_id,
        note: Some(telegram_id.to_string()),
        data_limit: (data_limit > 0).then_some(data_limit),
        permission_overrides: role_limits(plan)?,
        ..AdminCreate::default()
    })
}

pub fn panel_login_url(panel: &Panel) -> String {
    let base = panel.base_url().trim_end_matches('/').to_string();
    let settings = subscription_settings(&panel.row);
    let extra = match settings.get("admin_login_path") {
        Some(value) if truthy(value) => py_str(value).trim().to_string(),
        _ => String::new(),
    };
    if extra.is_empty() {
        return base;
    }
    if extra.starts_with("http://") || extra.starts_with("https://") {
        return extra.trim_end_matches('/').to_string();
    }
    format!("{base}/{}", extra.trim_start_matches('/'))
}

pub struct PurchaseOutcome {
    pub ok: bool,
    pub error: &'static str,
    pub message: String,
    pub account_code: i64,
    pub password: String,
    pub panel_url: String,
    pub new_balance: i64,
    pub data_limit: i64,
    pub volume: Option<f64>,
    pub plan: Option<ResellerPlan>,
}

impl PurchaseOutcome {
    fn failed(error: &'static str) -> Self {
        Self {
            ok: false,
            error,
            message: purchase_error_message(error).to_string(),
            account_code: 0,
            password: String::new(),
            panel_url: String::new(),
            new_balance: 0,
            data_limit: 0,
            volume: None,
            plan: None,
        }
    }
}

// The panel may have created the admin although its answer was lost.
async fn remove_unanswered_admin(ctx: &Ctx, panel: &mut Panel, username: &str, user_id: i64) {
    let removed = async {
        let created = find_admin_by_username(ctx, panel, username)
            .await?
            .filter(|admin| admin.note.as_deref() == Some(user_id.to_string().as_str()))
            .and_then(|admin| admin.id);
        match created {
            Some(admin_id) => remove_reseller_admin(ctx, panel, admin_id).await,
            None => Ok(()),
        }
    };
    if let Err(err) = removed.await {
        tracing::error!("panel may still hold admin {username} of user={user_id}: {err}");
    }
}

pub async fn purchase_reseller_account(
    ctx: &Ctx,
    order: &ResellerPurchase,
    volume: Option<f64>,
) -> anyhow::Result<PurchaseOutcome> {
    let db = &ctx.app.db;
    let user_id = order.user_id;
    let amount = order.amount;
    let username = order.reseller_username.as_str();
    let plan = match py_int(&order.reseller_plan_id) {
        Some(id) => reseller_plans::get_plan(db, id).await,
        None => None,
    };
    let Some(plan) = plan.filter(|_| truthy(&order.reseller_panel_code) && !username.is_empty()) else {
        return Ok(PurchaseOutcome::failed("missing_context"));
    };
    let panel_code =
        py_int(&order.reseller_panel_code).ok_or_else(|| anyhow::anyhow!("invalid panel code"))?;
    if !plan.enable || plan.panel_code != panel_code {
        return Ok(PurchaseOutcome::failed("plan_unavailable"));
    }
    if let Some(volume) = volume {
        let (valid, message) = validate_volume(&plan, volume);
        if !valid {
            return Ok(PurchaseOutcome {
                message,
                ..PurchaseOutcome::failed("invalid_volume")
            });
        }
    }
    let Some(mut panel) = load_panel(ctx, panel_code).await? else {
        return Ok(PurchaseOutcome::failed("panel_not_found"));
    };

    match find_admin_by_username(ctx, &mut panel, username).await {
        Ok(Some(_)) => return Ok(PurchaseOutcome::failed("username_exists")),
        Ok(None) => {}
        Err(err) => {
            tracing::error!("Panel admin lookup failed username={username} panel={panel_code}: {err}");
            return Ok(PurchaseOutcome::failed("username_lookup_failed"));
        }
    }

    let password = generate_admin_password(16, Some(username));
    let key = secrets::get_crypto_key()?;
    let data_limit = compute_data_limit(&plan, volume);
    let payload = admin_create_payload(&plan, username, &password, user_id, data_limit)?;

    let discount_code = order.discount_code.as_deref();
    if let Some(code) = discount_code
        && let Err(message) = claim_discount_use(ctx, code, user_id).await
    {
        return Ok(PurchaseOutcome {
            message: message.to_string(),
            ..PurchaseOutcome::failed("discount_unavailable")
        });
    }
    let change = Change::new(Reason::ResellerPurchase).about("reseller_admin", username);
    let debited = user_repo::debit_money_if_sufficient(db, user_id, amount, &change).await;
    let Ok(Some(new_balance)) = debited else {
        if let Some(code) = discount_code {
            discount_codes::release_discount_use(db, code, user_id).await;
        }
        debited?;
        return Ok(PurchaseOutcome::failed("insufficient_balance"));
    };

    let started = Instant::now();
    let created = with_auth_retry(ctx, &mut panel, |client| {
        let payload = payload.clone();
        async move { client.pasarguard()?.create_admin(&payload).await }
    })
    .await;
    let created = match created {
        Ok(created) => created,
        Err(err) => {
            give_back(ctx, user_id, amount, &change, discount_code).await;
            tracing::error!(
                "create_reseller_admin failed user={user_id} amount={amount} username={username}: {}",
                err.body().map_or_else(|| err.to_string(), str::to_string)
            );
            if err.status().is_some() {
                return Ok(PurchaseOutcome::failed("panel_create_failed"));
            }
            remove_unanswered_admin(ctx, &mut panel, username, user_id).await;
            return Err(err.into());
        }
    };

    let now = now_secs();
    let billing_state = json!({
        "started_at": now,
        "last_billed_at": now,
        "setup_fee": amount,
        "total_billed": 0,
    });
    let account = reseller_accounts::create_account(
        db,
        vec![
            ("code", reseller_accounts::generate_unique_code().into()),
            ("telegram_id", user_id.into()),
            ("panel_code", panel_code.into()),
            ("panel_admin_id", created.id.into()),
            ("username", username.into()),
            ("password_encrypted", encrypt_data(&password, &key).into()),
            ("plan_id", plan.id.into()),
            ("pricing_mode", plan.pricing_mode.clone().into()),
            ("data_limit", Some(data_limit).filter(|v| *v != 0).into()),
            ("max_users", Some(plan.max_users).filter(|v| *v != 0).into()),
            ("purchased_volume", volume.into()),
            ("createtime", now.into()),
            ("expiration_time", compute_expiration(&plan).into()),
            ("status", "active".into()),
            ("billing_state", json_dumps_unicode(&billing_state).into()),
            ("billed_traffic", 0i64.into()),
        ],
    )
    .await;
    let account = match account {
        Ok(account) => account,
        Err(err) => {
            tracing::error!("reseller account insert failed user={user_id} username={username}: {err}");
            let removed = match created.id {
                Some(admin_id) => remove_reseller_admin(ctx, &mut panel, admin_id).await,
                None => Ok(()),
            };
            if let Err(err) = removed {
                tracing::error!("rollback remove admin failed username={username}: {err}");
            }
            give_back(ctx, user_id, amount, &change, discount_code).await;
            return Ok(PurchaseOutcome::failed("account_insert_failed"));
        }
    };

    let mut extra = vec![
        LogText::t(
            "admin_logs.reseller_amount",
            &[("amount", &fmt_int_commas(amount))],
        ),
        LogText::t(
            "admin_logs.reseller_created_in",
            &[("seconds", &(format!("{:.2}", started.elapsed().as_secs_f64())))],
        ),
    ];
    if let Some(code) = discount_code {
        extra.push(LogText::t(
            "admin_logs.reseller_discount_code",
            &[("code", &code)],
        ));
    }
    let mut data = Map::new();
    data.insert("amount".into(), Value::from(amount));
    data.insert("plan_id".into(), Value::from(plan.id));
    data.insert("pricing_mode".into(), Value::from(plan.pricing_mode.clone()));
    data.insert("volume".into(), volume.map_or(Value::Null, Value::from));
    data.insert(
        "discount_code".into(),
        discount_code.map_or(Value::Null, Value::from),
    );
    // The purchase is complete from here on; a failed log or message must not report it failed.
    let logged = send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_bought",
            account: Some(&account),
            actor_id: Some(user_id),
            event: Some(EVENT_PURCHASE),
            telegram_id: Some(user_id),
            data: Some(data),
            extra_lines: extra,
            ..ResellerLog::default()
        },
    )
    .await;
    if let Err(err) = logged {
        tracing::warn!("purchase log failed account={}: {err}", account.code);
    }
    Ok(PurchaseOutcome {
        ok: true,
        error: "",
        message: String::new(),
        account_code: account.code,
        password,
        panel_url: panel_login_url(&panel),
        new_balance,
        data_limit,
        volume,
        plan: Some(plan),
    })
}

pub async fn create_reseller_purchase_for_user(
    ctx: &Ctx,
    order: ResellerPurchase,
) -> anyhow::Result<(bool, String)> {
    let volume = match &order.reseller_volume {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => {
            Some(parse_py_float(text).ok_or_else(|| anyhow::anyhow!("invalid volume {text:?}"))?)
        }
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        other => anyhow::bail!("invalid volume {other}"),
    };
    let outcome = purchase_reseller_account(ctx, &order, volume).await?;
    if !outcome.ok {
        return Ok((false, outcome.message));
    }
    let Some(plan) = &outcome.plan else {
        return Ok((false, outcome.message));
    };
    let user_id = order.user_id;
    let volume_text = match outcome.volume.filter(|v| *v != 0.0) {
        Some(volume) => fa_with(
            "reseller.volume_line",
            &[
                ("volume", &fmt_g(volume)),
                ("unit", &volume_unit_label(&plan.pricing_mode)),
            ],
        ),
        None => String::new(),
    };
    let duration_text = if plan.duration != 0 {
        fa_with("reseller.duration_line", &[("days", &plan.duration)])
    } else {
        String::new()
    };
    let users = if plan.max_users != 0 {
        plan.max_users.to_string()
    } else {
        fa("format.unlimited").to_string()
    };
    let users_text = fa_with("reseller_purchase.user_limit", &[("count", &users)]);
    let traffic_text = if outcome.data_limit != 0 {
        fa_with(
            "reseller_purchase.traffic_limit",
            &[("size", &format_size(Some(PyNum::Int(outcome.data_limit)), 0))],
        )
    } else {
        String::new()
    };
    let paid_text = if !["usage", "hourly"].contains(&plan.pricing_mode.as_str()) || order.amount > 0 {
        fa_with(
            "reseller_purchase.paid",
            &[("amount", &fmt_int_commas(order.amount))],
        )
    } else {
        fa("reseller_purchase.no_first_payment").to_string()
    };
    let success_text = fa_with(
        "reseller_purchase.done",
        &[
            ("code", &outcome.account_code),
            ("url", &outcome.panel_url),
            ("username", &order.reseller_username),
            ("password", &outcome.password),
            ("volume", &volume_text),
            ("duration", &duration_text),
            ("users", &users_text),
            ("traffic", &traffic_text),
            ("paid", &paid_text),
            ("balance", &fmt_int_commas(outcome.new_balance)),
        ],
    );
    clear_user(ctx, user_id).await;
    set_step(ctx, user_id, "home").await;
    let account_code = outcome.account_code;
    if let Err(err) = send_with_home_keyboard(ctx, user_id, "✅").await {
        tracing::warn!("purchase notify user={user_id} account={account_code}: {err}");
    }
    if let Err(err) = send_text(ctx, user_id, &success_text, ParseMode::CustomMarkdown, None).await {
        tracing::warn!("purchase details not sent user={user_id} account={account_code}: {err}");
    }
    Ok((true, String::new()))
}
