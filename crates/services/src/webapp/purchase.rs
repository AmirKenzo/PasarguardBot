use std::str::FromStr;
use std::sync::LazyLock;
use std::time::Instant;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_domain::format::conversions::{
    convert_storage, convert_storage_in, gigabytes_to_bytes, plan_duration_to_expire,
};
use pgb_domain::format::{PyNum, format_ip_limit_in, time_date};
use pgb_domain::models::{Panels, Plan};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::panels::panel_shop_sale_enabled;
use pgb_domain::repo::services::ServiceLookup;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, panels, plans, services, settings, user as user_repo};
use pgb_panel::PanelClient;
use pgb_panel::models::{DataLimitResetStrategy, UserCreate};
use rand::Rng;
use regex::Regex;

use super::locations::{location_lines, resolve_plan_locations};
use super::panel_settings::panel_display_mode;
use super::usernames::{generate_username, panel_user_exists, username_lookup_failed_message};
use super::{PricePreview, calculate_price, user_error};
use crate::billing::panel_tools::{
    add_panel_user, format_subscription_links_for_message, get_selected_single_config_links_text,
    panel_client,
};
use crate::billing::purchase_report::send_purchase_report;
use crate::billing::referral_rewards::process_referral_reward_payout;
use crate::billing::refund::give_back;
use crate::billing::sticky_discount::claim_discount_use;
use crate::panels::groups::panel_group_ids;
use crate::payments::support::log_type;
use crate::{Ctx, LogText};

const USERNAME_CONFLICT_CODES: [u16; 3] = [400, 409, 422];

static USERNAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_]{1,30}[A-Za-z0-9]$").expect("valid username pattern")
});

pub fn is_valid_config_username(name: &str) -> bool {
    USERNAME_RE.is_match(name.trim())
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuyPlanItem {
    pub id: i64,
    pub storage: f64,
    pub duration: i64,
    pub price: i64,
    pub plan_type: String,
    pub data_limit_reset_strategy: String,
    pub ip_limit: i64,
}

impl From<&Plan> for BuyPlanItem {
    fn from(plan: &Plan) -> Self {
        Self {
            id: plan.id,
            storage: plan.storage,
            duration: plan.duration,
            price: plan.price.trunc() as i64,
            plan_type: plan.plan_type.clone(),
            data_limit_reset_strategy: plan.data_limit_reset_strategy.clone(),
            ip_limit: plan.ip_limit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuyPanelItem {
    pub code: i64,
    pub name: String,
    pub display_mode: String,
    pub durations: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuyOptions {
    pub single_panel_buy_mode: bool,
    pub panels: Vec<BuyPanelItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelPlans {
    pub panel: BuyPanelItem,
    pub durations: Vec<i64>,
    pub plans: Vec<BuyPlanItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PurchasePreview {
    pub panel_name: String,
    pub plan: BuyPlanItem,
    pub username: String,
    pub base_price: i64,
    pub final_price: i64,
    pub discount_percent: i64,
    pub balance: i64,
    pub balance_after: i64,
    pub can_pay: bool,
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseReceipt {
    pub service_code: i64,
    pub username: String,
    pub panel_name: String,
    pub volume_bytes: i64,
    pub duration: i64,
    pub ip_limit: i64,
    pub subscription_url: String,
    pub subscription_links_text: String,
    pub single_config_links_text: Option<String>,
    pub amount_paid: i64,
    pub new_balance: i64,
    pub creation_time_ms: i64,
}

pub struct PurchaseRequest<'a> {
    pub user_id: i64,
    pub panel_code: i64,
    pub plan_id: i64,
    pub username: &'a str,
    pub discount_code: Option<&'a str>,
}

async fn sale_open(ctx: &Ctx) -> bool {
    settings::get_settings(&ctx.app.db)
        .await
        .is_none_or(|settings| settings.flag("sale_mode"))
}

async fn open_panel(ctx: &Ctx, panel_code: i64) -> anyhow::Result<Panels> {
    let db = &ctx.app.db;
    let panel = panels::get_panel_by_code(db, panel_code)
        .await?
        .filter(panel_shop_sale_enabled)
        .ok_or_else(|| user_error(fa("webapp_purchase.panel_unavailable")))?;
    if panels::is_panel_at_capacity(db, panel_code).await? {
        return Err(user_error(fa("webapp_purchase.panel_full")));
    }
    Ok(panel)
}

async fn panel_and_plan(ctx: &Ctx, panel_code: i64, plan_id: i64) -> anyhow::Result<(Panels, Plan)> {
    if !sale_open(ctx).await {
        return Err(user_error(fa("webapp_purchase.sale_closed")));
    }
    let panel = open_panel(ctx, panel_code).await?;
    let plan = plans::get_plan(&ctx.app.db, plan_id)
        .await
        .filter(|plan| plan.panel_code == panel_code)
        .ok_or_else(|| user_error(fa("reseller.plan_not_found")))?;
    Ok((panel, plan))
}

async fn username_error(panel: &Panels, username: &str) -> Option<&'static str> {
    match panel_user_exists(panel, username).await {
        Ok(true) => Some(fa("webapp_purchase.name_taken")),
        Ok(false) => None,
        Err(_) => Some(username_lookup_failed_message()),
    }
}

async fn plan_locations(ctx: &Ctx, panel: &Panels, plan: &Plan) -> Vec<String> {
    match resolve_plan_locations(ctx, panel, plan).await {
        Ok(block) => location_lines(block.as_ref()),
        Err(_) => Vec::new(),
    }
}

async fn user_balance(ctx: &Ctx, user_id: i64) -> anyhow::Result<i64> {
    Ok(user_repo::read_user(&ctx.app.db, user_id)
        .await?
        .and_then(|user| user.amount)
        .unwrap_or(0))
}

pub async fn get_buy_options(ctx: &Ctx) -> anyhow::Result<BuyOptions> {
    let db = &ctx.app.db;
    let settings = settings::get_settings(db).await;
    if settings
        .as_ref()
        .is_some_and(|settings| !settings.flag("sale_mode"))
    {
        return Err(user_error(fa("webapp_purchase.sale_closed")));
    }
    let available = panels::get_available_panels(db).await?;
    let codes: Vec<i64> = available.iter().map(|panel| panel.code).collect();
    let durations = plans::get_unique_durations_for_panels(db, &codes).await;
    let panels = available
        .iter()
        .map(|panel| BuyPanelItem {
            code: panel.code,
            name: panel.name.clone(),
            display_mode: panel_display_mode(panel),
            durations: durations.get(&panel.code).cloned().unwrap_or_default(),
        })
        .collect();
    Ok(BuyOptions {
        single_panel_buy_mode: settings
            .as_ref()
            .is_some_and(|settings| settings.flag("single_panel_buy_mode")),
        panels,
    })
}

pub async fn get_panel_plans(
    ctx: &Ctx,
    panel_code: i64,
    duration: Option<i64>,
) -> anyhow::Result<PanelPlans> {
    if !sale_open(ctx).await {
        return Err(user_error(fa("webapp_purchase.sale_closed")));
    }
    let panel = open_panel(ctx, panel_code).await?;
    let db = &ctx.app.db;
    let durations = plans::get_unique_durations(db, panel_code).await;
    let mut found = plans::get_all_plans(db, Some(panel_code), duration).await;
    found.sort_by(|a, b| {
        a.duration
            .cmp(&b.duration)
            .then(a.storage.total_cmp(&b.storage))
            .then((a.price.trunc() as i64).cmp(&(b.price.trunc() as i64)))
    });
    Ok(PanelPlans {
        panel: BuyPanelItem {
            code: panel.code,
            name: panel.name.clone(),
            display_mode: panel_display_mode(&panel),
            durations: Vec::new(),
        },
        durations,
        plans: found.iter().map(BuyPlanItem::from).collect(),
    })
}

pub async fn generate_buy_username(ctx: &Ctx, panel_code: i64) -> anyhow::Result<String> {
    let panel = panels::get_panel_by_code(&ctx.app.db, panel_code)
        .await?
        .ok_or_else(|| user_error(fa("api_services.panel_not_found")))?;
    for _ in 0..8 {
        let username = generate_username();
        match panel_user_exists(&panel, &username).await {
            Ok(false) => return Ok(username),
            Ok(true) => {}
            Err(_) => return Err(user_error(username_lookup_failed_message())),
        }
    }
    Ok(format!("VPN{}", rand::rng().random_range(100_000..=999_999)))
}

pub async fn preview_purchase(ctx: &Ctx, request: &PurchaseRequest<'_>) -> anyhow::Result<PurchasePreview> {
    let (panel, plan) = panel_and_plan(ctx, request.panel_code, request.plan_id).await?;
    if !is_valid_config_username(request.username) {
        return Err(user_error(fa("webapp_purchase.name_rule")));
    }
    let (taken, price, balance, locations) = tokio::join!(
        username_error(&panel, request.username),
        calculate_price(
            ctx,
            request.user_id,
            plan.price.trunc() as i64,
            request.discount_code
        ),
        user_balance(ctx, request.user_id),
        plan_locations(ctx, &panel, &plan),
    );
    let price = price?;
    let balance = balance?;
    if let Some(error) = taken {
        return Err(user_error(error));
    }
    Ok(PurchasePreview {
        panel_name: panel.name.clone(),
        plan: BuyPlanItem::from(&plan),
        username: request.username.to_string(),
        base_price: price.base_price,
        final_price: price.final_price,
        discount_percent: price.discount_percent,
        balance,
        balance_after: balance - price.final_price,
        can_pay: balance >= price.final_price,
        locations,
    })
}

async fn generate_service_code(ctx: &Ctx) -> anyhow::Result<i64> {
    for _ in 0..20 {
        let code: i64 = rand::rng().random_range(10_000..=9_999_999);
        if !matches!(
            services::get_service(&ctx.app.db, code).await,
            ServiceLookup::Found(_)
        ) {
            return Ok(code);
        }
    }
    Err(user_error(fa("webapp_purchase.code_failed")))
}

async fn remove_panel_user(client: &PanelClient, panel_userid: i64, reason: &str) {
    if let Err(err) = client.remove_user_by_id(panel_userid).await {
        tracing::error!("Failed to cleanup panel user {panel_userid} after {reason}: {err}");
    }
}

fn reset_strategy(plan: &Plan) -> anyhow::Result<DataLimitResetStrategy> {
    if (plan.plan_type == "fair_usage" || plan.plan_type == "fair")
        && !plan.data_limit_reset_strategy.is_empty()
    {
        return DataLimitResetStrategy::from_str(&plan.data_limit_reset_strategy).map_err(|_| {
            user_error(format!(
                "'{}' is not a valid UserDataLimitResetStrategy",
                plan.data_limit_reset_strategy
            ))
        });
    }
    Ok(DataLimitResetStrategy::NoReset)
}

pub async fn confirm_purchase(ctx: &Ctx, request: &PurchaseRequest<'_>) -> anyhow::Result<PurchaseReceipt> {
    let db = &ctx.app.db;
    let user_id = request.user_id;
    let username = request.username;
    let (panel, plan) = panel_and_plan(ctx, request.panel_code, request.plan_id).await?;
    if !is_valid_config_username(username) {
        return Err(user_error(fa("webapp_purchase.bad_name")));
    }
    if let Some(error) = username_error(&panel, username).await {
        return Err(user_error(error));
    }

    let price: PricePreview =
        calculate_price(ctx, user_id, plan.price.trunc() as i64, request.discount_code).await?;
    if user_balance(ctx, user_id).await? < price.final_price {
        return Err(user_error(fa("api_services.low_balance")));
    }

    let code = generate_service_code(ctx).await?;
    let client = panel_client(&panel);
    let group_ids = panel_group_ids(ctx, &panel).await?;
    let reset = reset_strategy(&plan)?;

    let volume_bytes = gigabytes_to_bytes(plan.storage);
    let started = Instant::now();
    let mut new_user = UserCreate::new(username);
    new_user.group_ids = Some(group_ids);
    new_user.data_limit = Some(volume_bytes);
    let expire = plan_duration_to_expire(plan.duration);
    new_user.expire = expire.map(Into::into);
    new_user.hwid_limit = (plan.ip_limit > 0).then_some(plan.ip_limit);
    new_user.note = Some(user_id.to_string());
    new_user.data_limit_reset_strategy = Some(reset);
    let change = Change::new(Reason::Purchase).about("service", username);
    let stamp = time_date(None)?;
    let added = match add_panel_user(db, &client, panel.code, user_id, &new_user).await {
        Ok(user) => user,
        Err(err)
            if err
                .status()
                .is_some_and(|status| USERNAME_CONFLICT_CODES.contains(&status)) =>
        {
            return Err(user_error(fa("webapp_purchase.name_taken")));
        }
        Err(err) => return Err(err.into()),
    };
    let creation_time = started.elapsed().as_secs_f64();

    let raw_url = added.subscription_url.clone().unwrap_or_default();
    let subscription_url = if raw_url.is_empty() || raw_url.starts_with("http") {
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
    let panel_userid = added.id;
    let single_links_text = get_selected_single_config_links_text(&panel, Some(panel_userid)).await;

    if let Some(discount) = &price.discount_code
        && let Err(message) = claim_discount_use(ctx, discount, user_id).await
    {
        remove_panel_user(&client, panel_userid, "discount claim failure").await;
        return Err(user_error(message));
    }
    let debited = user_repo::debit_money_if_sufficient(db, user_id, price.final_price, &change).await;
    let Ok(Some(new_balance)) = debited else {
        if let Some(discount) = &price.discount_code {
            discount_codes::release_discount_use(db, discount, user_id).await;
        }
        remove_panel_user(&client, panel_userid, "insufficient balance").await;
        debited?;
        return Err(user_error(fa("api_services.low_balance")));
    };

    let created = services::create_service(
        db,
        vec![
            ("code", code.into()),
            ("username", username.into()),
            ("enable", true.into()),
            ("in_panel", panel.code.into()),
            ("panel_userid", panel_userid.into()),
            ("id", user_id.into()),
            ("package_size", volume_bytes.into()),
            ("createtime", stamp.stamp.into()),
            ("period_start", stamp.stamp.into()),
            ("expiration_time", expire.into()),
            (
                "data_limit_reset_strategy",
                if plan.data_limit_reset_strategy.is_empty() {
                    "no_reset".to_string()
                } else {
                    plan.data_limit_reset_strategy.clone()
                }
                .into(),
            ),
            ("ip_limit", plan.ip_limit.into()),
            ("is_test", false.into()),
        ],
    )
    .await;
    let service_error = match created {
        Ok((true, _)) => None,
        Ok((false, message)) => Some(message),
        Err(err) => Some(err.to_string()),
    };
    if let Some(service_error) = service_error {
        give_back(
            ctx,
            user_id,
            price.final_price,
            &change,
            price.discount_code.as_deref(),
        )
        .await;
        remove_panel_user(&client, panel_userid, "DB service failure").await;
        tracing::error!(
            "WebApp purchase rolled back after service create failure user={user_id} amount={} service={username} panel_user={panel_userid} error={service_error}",
            price.final_price
        );
        return Err(user_error(fa("webapp_purchase.save_failed")));
    }

    match user_repo::read_user(db, user_id).await {
        Ok(Some(user)) => {
            if let Some(referrer) = user.r#ref.filter(|referrer| *referrer != 0) {
                process_referral_reward_payout(ctx, referrer, user_id, price.final_price).await;
            }
        }
        Ok(None) => {}
        Err(err) => tracing::error!("Error processing referral reward: {err}"),
    }

    let volume_text = convert_storage(
        PyNum::Float(plan.storage),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );
    let render = |lang: &str| {
        let volume = convert_storage_in(
            PyNum::Float(plan.storage),
            Some(&plan.plan_type),
            Some(&plan.data_limit_reset_strategy),
            false,
            lang,
        );
        I18n::global().t(
            "admin_logs.webapp_bought",
            Some(lang),
            &[
                ("user_id", &user_id),
                ("date", &stamp.mf),
                ("jalali_date", &stamp.jf),
                ("code", &code),
                ("name", &username),
                ("volume", &volume),
                ("users", &format_ip_limit_in(Some(plan.ip_limit), lang)),
                ("price", &fmt_int_commas(price.final_price)),
                ("balance", &fmt_int_commas(new_balance)),
                ("links", &links_text),
            ],
        )
    };
    let mut log = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(user_id);
    if let Some(discount) = &price.discount_code {
        log.append(&LogText::t(
            "admin_logs.webapp_bought_discount",
            &[("code", discount)],
        ));
    }
    ctx.enqueue_log_markdown(log_type::OTHER, log).await;
    send_purchase_report(
        ctx,
        user_id,
        Some(&panel.name),
        &fa_with("services.duration_days", &[("days", &plan.duration)]),
        &volume_text,
        price.final_price,
    )
    .await;

    Ok(PurchaseReceipt {
        service_code: code,
        username: username.to_string(),
        panel_name: panel.name.clone(),
        volume_bytes,
        duration: plan.duration,
        ip_limit: plan.ip_limit,
        subscription_url: primary_url,
        subscription_links_text: links_text,
        single_config_links_text: Some(single_links_text).filter(|text| !text.is_empty()),
        amount_paid: price.final_price,
        new_balance,
        creation_time_ms: (creation_time * 1000.0) as i64,
    })
}
