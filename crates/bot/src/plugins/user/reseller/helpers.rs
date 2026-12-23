use crate::keyboards::registry::static_text;
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::{ResellerAccount, ResellerBillingSnapshot, ResellerPlan};
use pgb_domain::repo::{
    panels as panels_repo, reseller_billing_snapshots, reseller_plans, user as user_repo,
};
use pgb_domain::texts::{default_bot_text, get_bot_text, get_button_text};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::KIND_RESELLER;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::reseller_purchase::{
    ResellerPurchase, create_reseller_purchase_for_user, validate_volume, volume_unit_label,
};
use pgb_services::bot_reseller::requests as bot_reseller_requests;
use pgb_services::panels::admins::get_reseller_admin;
use pgb_services::panels::auth::load_panel;
use pgb_services::reseller::manage::{
    ADMIN_LOCKED_STATUS, AccountLiveInfo, account_actions, account_plan, is_admin_locked,
    load_account_live_info, reveal_password,
};
use pgb_services::reseller::plan_rules::panel_reseller_sale_enabled;
use pgb_services::reseller::pricing::{calculate_purchase_price, requires_volume_input};
use pgb_services::reseller::purchase_quote::{min_wallet_error, reseller_sale_open};
use pgb_services::reseller::usage_cap::USAGE_CAPPED_STATUS;
use pgb_telegram::markup::Button;

use crate::framework::{AnyEvent, EditBuilder, EditTarget, EventCommon, HandlerResult};
use crate::keyboards::reseller as rs_buttons;
use crate::keyboards::{InlineButton, InlineKind};
use crate::plugins::user::balance::{direct_pay_balance_rows, start_direct_pay_topup};
use crate::plugins::user::reseller::keyboards;
use crate::plugins::user::reseller::states::RESELLER_FLOW_MSG_KEY;
use crate::plugins::user::user_lang;
use crate::shared::reseller_plan_guides::{
    format_active_minutes, max_users_label, mode_name, plan_price_line, renew_preview_lines, setup_fee,
    setup_fee_label, toman,
};
use crate::state;
use pgb_core::i18n::{DEFAULT_LANGUAGE, fa, tr};
use pgb_services::reseller::plan_rules::{HOURLY, USAGE};

pub type Rows = Vec<Vec<Button>>;

pub fn to_button(button: InlineButton) -> Button {
    Button::from_inline(button.to_tl())
}

pub async fn reseller_text(ctx: &Ctx, key: &str, user_id: Option<i64>, values: &[(&str, String)]) -> String {
    let lang = match user_id {
        Some(id) => user_lang(ctx, id).await,
        None => DEFAULT_LANGUAGE,
    };
    let default = default_bot_text(&ctx.app.i18n, key, None).unwrap_or_default();
    let mut text = get_bot_text(&ctx.app.db, key, &default, Some(lang)).await;
    for (placeholder, value) in values {
        text = text.replace(&format!("{{{placeholder}}}"), value);
    }
    text
}

pub fn reseller_status_label(account: &ResellerAccount) -> String {
    match account.status.as_str() {
        "active" => tr("reseller.status_active", &[]),
        "suspended" => tr("reseller.status_suspended", &[]),
        "paused" => tr("reseller.status_paused", &[]),
        ADMIN_LOCKED_STATUS => tr("reseller.status_admin_paused", &[]),
        USAGE_CAPPED_STATUS => tr("reseller.status_capped", &[]),
        "expired" => tr("reseller.status_expired", &[]),
        other => other.to_string(),
    }
}

pub async fn check_user_balance(ctx: &Ctx, user_id: i64, required: i64) -> (bool, String) {
    let Ok(Some(user)) = user_repo::read_user(&ctx.app.db, user_id).await else {
        return (false, tr("reseller.user_not_found", &[]));
    };
    (user.amount.unwrap_or(0) >= required, String::new())
}

pub async fn balance_button_rows(ctx: &Ctx) -> Rows {
    let text = get_button_text(
        &ctx.app.db,
        "bt.menu_add_balance",
        Some(static_text("buttons.bt.menu_add_balance")),
    )
    .await;
    vec![vec![to_button(rs_buttons::brs_plain_button(
        &text,
        "back_to_balance",
    ))]]
}

pub async fn buy_reseller_open(ctx: &Ctx) -> bool {
    reseller_sale_open(ctx).await || bot_reseller_requests::sale_open(ctx).await
}

pub async fn show_reseller_panel_picker(event: &AnyEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let panel_codes = if reseller_sale_open(ctx).await {
        reseller_plans::get_panels_with_plans(&ctx.app.db, true).await
    } else {
        Vec::new()
    };
    let bot_rows = crate::plugins::user::reseller::bot_reseller::entry_rows(ctx).await;
    if panel_codes.is_empty() && bot_rows.is_empty() {
        match event {
            AnyEvent::Callback(cb) => {
                cb.answer_alert(static_text("reseller.no_plans")).await?;
            }
            _ => {
                send_text(event, static_text("reseller.no_plans"), None).await?;
            }
        }
        return Ok(());
    }
    let mut buttons = bot_rows;
    buttons.extend(build_reseller_panel_list_buttons(ctx, &panel_codes).await);
    let text = reseller_text(ctx, "reseller_buy_panel_picker", Some(user_id), &[]).await;
    reseller_flow_edit(event, &text, buttons).await?;
    state::set_step(ctx, user_id, "reseller_select_panel").await;
    Ok(())
}

pub async fn build_reseller_panel_list_buttons(ctx: &Ctx, panel_codes: &[i64]) -> Rows {
    let mut buttons: Rows = Vec::new();
    for code in panel_codes {
        let Ok(Some(panel)) = panels_repo::get_panel_by_code(&ctx.app.db, *code).await else {
            continue;
        };
        if panel_reseller_sale_enabled(&panel) {
            let button = crate::shared::keyboards::panel_buttons::build_panel_display_button(
                &ctx.app.db,
                &panel,
                format!("ResellerPanel_{code}"),
            )
            .await;
            buttons.push(vec![to_button(button)]);
        }
    }
    buttons.push(vec![to_button(rs_buttons::rs_buy_cancel_button(ctx).await)]);
    buttons
}

pub async fn reseller_flow_edit(event: &AnyEvent, text: &str, buttons: Rows) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    match event {
        AnyEvent::Callback(cb) => {
            match cb.edit(text).buttons(buttons).send().await {
                Ok(()) => {}
                Err(err) if err.rpc_name() == Some("MESSAGE_NOT_MODIFIED") => {
                    cb.answer().send().await?;
                }
                Err(err) => return Err(err.into()),
            }
            state::set_data(ctx, user_id, RESELLER_FLOW_MSG_KEY, cb.message_id().to_string()).await;
        }
        AnyEvent::Message(msg) => {
            let stored = state::get_data(ctx, user_id, RESELLER_FLOW_MSG_KEY).await;
            if let Some(message_id) = value_i64(&stored).and_then(|id| i32::try_from(id).ok()) {
                let edited = EditBuilder::new(
                    msg.client().clone(),
                    EditTarget {
                        chat_id: msg.chat_id(),
                        message_id,
                    },
                    Some(text.to_string()),
                )
                .buttons(buttons.clone())
                .send()
                .await;
                if edited.is_ok() {
                    return Ok(());
                }
            }
            let sent = msg.respond(text).buttons(buttons).await?;
            if let Some(id) = sent.id {
                state::set_data(ctx, user_id, RESELLER_FLOW_MSG_KEY, id.to_string()).await;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn apply_discount_amount(amount: i64, discount_percentage: f64) -> i64 {
    (amount as f64 - (amount as f64 * discount_percentage / 100.0)).max(0.0) as i64
}

pub async fn resolve_reseller_purchase_amount(
    ctx: &Ctx,
    user_id: i64,
    plan: &ResellerPlan,
    volume: Option<f64>,
) -> (i64, Option<String>) {
    let base = calculate_purchase_price(plan, volume);
    let discounted = state::get_data(ctx, user_id, "reseller_discount_amount").await;
    let code = state::get_data(ctx, user_id, "reseller_discount_code").await;
    match (value_i64(&discounted), code.as_str()) {
        (Some(amount), Some(code)) if !code.is_empty() => (amount, Some(code.to_string())),
        _ => (base, None),
    }
}

pub fn value_i64(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub fn volume_value(raw: &serde_json::Value) -> Option<f64> {
    match raw {
        serde_json::Value::Number(number) => number.as_f64().filter(|v| *v != 0.0),
        serde_json::Value::String(text) if !text.is_empty() => {
            text.trim().parse::<f64>().ok().filter(|v| *v != 0.0)
        }
        _ => None,
    }
}

pub fn build_reseller_confirm_text(
    plan: &ResellerPlan,
    username: &str,
    volume: Option<f64>,
    amount: i64,
    discount_code: Option<&str>,
    min_wallet: i64,
) -> String {
    let volume_line = match volume.filter(|v| *v != 0.0) {
        Some(v) => tr(
            "reseller.volume_line",
            &[
                ("volume", &fmt_g(v)),
                ("unit", &volume_unit_label(&plan.pricing_mode)),
            ],
        ),
        None => String::new(),
    };
    let discount_line = match discount_code {
        Some(code) => tr(
            "reseller.discount_line",
            &[
                ("code", &code),
                ("price", &fmt_commas(calculate_purchase_price(plan, volume))),
            ],
        ),
        None => String::new(),
    };
    let data_line = if plan.data_limit != 0 {
        let label = if plan.pricing_mode == "fixed" {
            tr("reseller_guide.label_volume", &[])
        } else {
            tr("reseller_guide.label_traffic_cap", &[])
        };
        format!(
            "**📊 {label}:** {}\n",
            format_size(Some(PyNum::Int(plan.data_limit)), 0)
        )
    } else if volume.is_none() {
        tr("reseller.volume_unlimited", &[])
    } else {
        String::new()
    };
    let duration_line = if plan.duration != 0 {
        tr("reseller.duration_line", &[("days", &plan.duration)])
    } else {
        tr("reseller.no_expiry", &[])
    };
    let amount_line = if plan.pricing_mode == USAGE || plan.pricing_mode == HOURLY {
        let fee_line = if setup_fee(Some(plan)) != 0 {
            tr(
                "reseller.setup_fee_line",
                &[("label", &setup_fee_label()), ("price", &fmt_commas(amount))],
            )
        } else {
            tr("reseller.no_first_payment", &[])
        };
        let wallet_line = if min_wallet > 0 {
            tr("reseller.min_wallet_line", &[("amount", &fmt_commas(min_wallet))])
        } else {
            String::new()
        };
        tr(
            "reseller.hourly_cost_line",
            &[
                ("fee", &fee_line),
                ("wallet", &wallet_line),
                ("price", &plan_price_line(plan)),
            ],
        )
    } else {
        tr("reseller.price_line", &[("amount", &fmt_commas(amount))])
    };
    let max_users = if plan.max_users != 0 {
        plan.max_users.to_string()
    } else {
        tr("format.unlimited", &[])
    };
    tr(
        "reseller.confirm",
        &[
            ("type", &mode_name(Some(&plan.pricing_mode))),
            ("volume", &volume_line),
            ("traffic", &data_line),
            ("duration", &duration_line),
            ("username", &username),
            ("max_users", &max_users),
            ("discount", &discount_line),
            ("cost", &amount_line),
        ],
    )
}

pub struct RenewPreview<'a> {
    pub current_limit: i64,
    pub used_traffic: i64,
    pub now: i64,
    pub balance: Option<i64>,
    pub discount_code: Option<&'a str>,
    pub amount: i64,
}

pub fn build_reseller_renew_confirm_text(
    account: &ResellerAccount,
    plan: &ResellerPlan,
    preview: &RenewPreview<'_>,
) -> String {
    let mut lines: Vec<String> = vec![
        tr("reseller.renewal_title", &[("username", &account.username)]),
        String::new(),
        tr(
            "reseller.renewal_plan",
            &[("type", &mode_name(Some(&plan.pricing_mode)))],
        ),
        String::new(),
        tr("reseller.before_after_renewal", &[]),
    ];
    lines.extend(renew_preview_lines(
        account,
        plan,
        preview.current_limit,
        preview.used_traffic,
        preview.now,
    ));
    lines.extend([String::new(), tr("reseller.renewal_note", &[]), String::new()]);
    if let Some(code) = preview.discount_code {
        lines.push(tr("reseller.discount_code", &[("code", &code)]));
        lines.push(tr(
            "reseller.price_before_discount",
            &[("price", &toman(calculate_purchase_price(plan, None)))],
        ));
    }
    lines.push(tr("reseller.renewal_price", &[("price", &toman(preview.amount))]));
    if let Some(balance) = preview.balance {
        lines.push(tr("reseller.current_balance", &[("balance", &toman(balance))]));
        if balance < preview.amount {
            lines.push(tr(
                "reseller.renewal_shortage",
                &[("amount", &(toman(preview.amount - balance)))],
            ));
        }
    }
    lines.join("\n")
}

pub fn format_plan_button_text(plan: &ResellerPlan) -> String {
    match plan.display_button_text.as_deref().filter(|t| !t.is_empty()) {
        Some(text) => text.split('\n').next().unwrap_or_default().trim().to_string(),
        None => format_reseller_plan_button_short(plan),
    }
}

fn format_reseller_plan_button_short(plan: &ResellerPlan) -> String {
    let mode = match plan.pricing_mode.as_str() {
        "fixed" => static_text("reseller_guide.mode_fixed"),
        "unlimited" => static_text("format.unlimited"),
        "per_gb" => static_text("reseller_guide.unit_gb"),
        "per_tb" => static_text("reseller_guide.short_tb"),
        "hourly" => static_text("reseller_guide.short_hourly"),
        "usage" => static_text("reseller_guide.short_usage"),
        other => other,
    };
    let price = match plan.pricing_mode.as_str() {
        "fixed" | "unlimited" => {
            let mut parts = vec![tr(
                "reseller.short_price",
                &[("price", &fmt_commas(plan.price as i64))],
            )];
            if plan.duration != 0 {
                parts.push(tr("reseller.short_days", &[("days", &plan.duration)]));
            }
            parts.join(" · ")
        }
        "hourly" => tr(
            "reseller.short_hourly",
            &[("price", &fmt_commas(plan.unit_price as i64))],
        ),
        "per_tb" => tr(
            "reseller.short_per_tb",
            &[("price", &fmt_commas(plan.unit_price as i64))],
        ),
        "per_gb" => tr(
            "reseller.short_per_gb",
            &[("price", &fmt_commas(plan.unit_price as i64))],
        ),
        _ => tr(
            "reseller.short_usage",
            &[("price", &fmt_commas(plan.unit_price as i64))],
        ),
    };
    format!("{mode} · {price}")
}

pub fn generate_reseller_username(prefix: &str) -> String {
    let number: u32 = rand::random_range(1000..=999_999);
    format!("{prefix}{number}")
}

fn fallback_live_info(account: &ResellerAccount) -> AccountLiveInfo {
    AccountLiveInfo {
        login_url: "—".into(),
        used_traffic: 0,
        data_limit: account.data_limit.unwrap_or(0),
        total_users: 0,
        live_rate: 0.0,
        balance: None,
        billed_total: None,
        grace_days_left: None,
    }
}

pub async fn build_reseller_account_detail_text(
    ctx: &Ctx,
    account: &ResellerAccount,
    show_password: bool,
) -> String {
    let info = load_account_live_info(ctx, account)
        .await
        .unwrap_or_else(|_| fallback_live_info(account));
    let plan = account_plan(ctx, account).await;
    let panel_name = match panels_repo::get_panel_by_code(&ctx.app.db, account.panel_code).await {
        Ok(Some(panel)) => panel.name,
        _ => account.panel_code.to_string(),
    };
    let admin_status = admin_status_of(ctx, account)
        .await
        .unwrap_or_else(|| account.status.clone());
    let used = info.used_traffic;
    let live_limit = info.data_limit;
    let live_rate = info.live_rate as i64;

    let mut lines = vec![
        tr("reseller.detail_title", &[("username", &account.username)]),
        tr("reseller.detail_code", &[("code", &account.code)]),
        tr("reseller.detail_panel", &[("panel", &panel_name)]),
        tr("reseller.detail_login", &[("url", &info.login_url)]),
        tr("reseller.detail_admin", &[("username", &account.username)]),
    ];
    if show_password {
        let password = reveal_password(account).unwrap_or_default();
        lines.push(tr("reseller.detail_password", &[("password", &password)]));
    }
    let plan_suffix = plan
        .as_ref()
        .map(|p| tr("reseller.detail_plan_id", &[("id", &p.id)]))
        .unwrap_or_default();
    lines.extend([
        String::new(),
        tr(
            "reseller.detail_type",
            &[
                ("type", &mode_name(Some(&account.pricing_mode))),
                ("plan", &plan_suffix),
            ],
        ),
        tr(
            "reseller.detail_status",
            &[("status", &reseller_status_label(account))],
        ),
        tr("reseller.detail_panel_status", &[("status", &admin_status)]),
    ]);

    let is_volume_mode = account.pricing_mode == "per_gb" || account.pricing_mode == "per_tb";
    if is_volume_mode && let Some(volume) = account.purchased_volume.filter(|v| *v != 0.0) {
        let unit = volume_unit_label(&account.pricing_mode);
        lines.push(tr(
            "reseller.detail_volume",
            &[("volume", &fmt_g(volume)), ("unit", &unit)],
        ));
    }
    if live_rate != 0 && account.pricing_mode == "hourly" {
        lines.push(tr(
            "reseller.detail_hour_rate",
            &[("rate", &fmt_commas(live_rate))],
        ));
        lines.push(tr(
            "reseller.detail_minute_rate",
            &[("rate", &(fmt_commas((live_rate / 60).max(1))))],
        ));
    } else if live_rate != 0 && account.pricing_mode == "usage" {
        lines.push(tr(
            "reseller.detail_usage_rate",
            &[("rate", &fmt_commas(live_rate))],
        ));
    } else if live_rate != 0 && is_volume_mode {
        lines.push(tr(
            "reseller.detail_unit_price",
            &[("price", &fmt_commas(live_rate))],
        ));
    }

    if live_limit != 0 {
        let pct = (used * 100 / live_limit).min(100);
        lines.push(tr(
            "reseller.detail_used",
            &[
                ("used", &format_size(Some(PyNum::Int(used)), 0)),
                ("total", &format_size(Some(PyNum::Int(live_limit)), 0)),
                ("percent", &pct),
            ],
        ));
    } else {
        lines.push(tr(
            "reseller.detail_used_unlimited",
            &[("used", &format_size(Some(PyNum::Int(used)), 0))],
        ));
    }

    if account.pricing_mode == "usage" {
        match account.usage_cap_bytes.filter(|c| *c != 0) {
            Some(cap) => {
                let cap_pct = (used * 100 / cap).min(100);
                lines.push(tr(
                    "reseller.detail_cap",
                    &[
                        ("used", &format_size(Some(PyNum::Int(used)), 0)),
                        ("cap", &format_size(Some(PyNum::Int(cap)), 0)),
                        ("percent", &cap_pct),
                    ],
                ));
            }
            None => lines.push(tr("reseller.detail_no_cap", &[])),
        }
    }

    lines.push(tr(
        "reseller.detail_max_users",
        &[("count", &max_users_label(account.max_users, account.extra_users))],
    ));
    lines.push(tr("reseller.detail_users", &[("count", &info.total_users)]));

    if let Some(expiration) = account.expiration_time.filter(|t| *t != 0) {
        lines.push(tr(
            "reseller.detail_expiry",
            &[("date", &expiry_text(expiration))],
        ));
        if let Some(days) = info.grace_days_left {
            lines.push(tr("reseller.detail_deletion", &[("days", &days)]));
        }
    }

    if account.pricing_mode == "hourly" || account.pricing_mode == "usage" {
        let balance = info.balance.unwrap_or(0);
        let billed_total = info.billed_total.unwrap_or(0);
        lines.push(tr("reseller.detail_wallet", &[("balance", &fmt_commas(balance))]));
        if account.pricing_mode == "usage" {
            lines.push(tr(
                "reseller.detail_billed",
                &[("amount", &fmt_commas(billed_total))],
            ));
        }
        if account.pricing_mode == "hourly" {
            lines.push(tr(
                "reseller.detail_minimum",
                &[("rate", &(fmt_commas((live_rate / 60).max(1))))],
            ));
        }
        if account.status == "paused" {
            lines.push(tr("reseller.detail_paused_note", &[]));
        }
        if account.status == USAGE_CAPPED_STATUS {
            lines.push(tr("reseller.detail_capped_note", &[]));
        }
        if is_admin_locked(account) {
            lines.push(tr("reseller.detail_admin_note", &[]));
        }
    }

    lines.join("\n")
}

async fn admin_status_of(ctx: &Ctx, account: &ResellerAccount) -> Option<String> {
    let mut panel = load_panel(ctx, account.panel_code).await.ok()??;
    let admin = get_reseller_admin(ctx, &mut panel, account.panel_admin_id)
        .await
        .ok()??;
    admin.status.map(|status| status.to_string())
}

pub async fn open_panel_row(ctx: &Ctx) -> Option<Rows> {
    let button = pgb_services::bot_reseller::notify::open_panel_button(ctx).await?;
    let inline = match button {
        pgb_core::send_queue::Button::WebView { text, url, style } => InlineButton {
            text,
            kind: InlineKind::WebView(url),
            style,
        },
        pgb_core::send_queue::Button::Url { text, url, style } => InlineButton {
            text,
            kind: InlineKind::Url(url),
            style,
        },
        _ => return None,
    };
    Some(vec![vec![to_button(inline)]])
}

pub fn expiry_text(ts: i64) -> String {
    timestamp_to_persian_expiry(DateInput::Timestamp(ts as f64)).unwrap_or_default()
}

pub async fn show_account_detail(event: &AnyEvent, account: &ResellerAccount) -> HandlerResult {
    let ctx = event.ctx();
    let text = build_reseller_account_detail_text(ctx, account, false).await;
    let buttons = build_my_reseller_account_buttons(ctx, account).await;
    edit_event(event, &text, buttons).await
}

pub async fn show_account_credentials(event: &AnyEvent, account: &ResellerAccount) -> HandlerResult {
    let ctx = event.ctx();
    if is_admin_locked(account) {
        answer_alert(event, static_text("reseller.credentials_denied")).await?;
        return Ok(());
    }
    let text = build_reseller_account_detail_text(ctx, account, true).await;
    let buttons = build_my_reseller_account_buttons(ctx, account).await;
    edit_event(event, &text, buttons).await
}

pub async fn build_my_reseller_account_buttons(ctx: &Ctx, account: &ResellerAccount) -> Rows {
    let panel = panels_repo::get_panel_by_code(&ctx.app.db, account.panel_code)
        .await
        .ok()
        .flatten();
    let plan = account_plan(ctx, account).await;
    let actions = account_actions(account, panel.as_ref(), plan.as_ref());
    let mut rows: Rows = Vec::new();
    for action in keyboards::ordered_actions(&actions) {
        if let Some(button) = keyboards::account_action_button(ctx, action, account.code).await {
            rows.push(vec![to_button(button)]);
        }
    }
    rows.push(vec![to_button(rs_buttons::rs_back_list_button(ctx).await)]);
    rows
}

pub fn format_billing_datetime(ts: i64) -> String {
    use chrono::{FixedOffset, TimeZone, Utc};
    let tehran = FixedOffset::east_opt(3 * 3600 + 1800).expect("valid offset");
    match Utc.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.with_timezone(&tehran).format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

pub fn usage_size_text(size_bytes: i64) -> String {
    let size = size_bytes.max(0);
    if size < 1024 {
        return format_size(Some(PyNum::Int(size)), 0);
    }
    let mut value = size as f64 / 1024.0;
    for _ in 0..2 {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
    }
    let decimals = if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    };
    let formatted = format_size(Some(PyNum::Int(size)), decimals);
    let (number, unit) = formatted.split_once(' ').unwrap_or((&formatted, ""));
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    };
    format!("{number} {unit}").trim_end().to_string()
}

pub fn format_charged_toman(amount: i64) -> String {
    if amount <= 0 {
        tr("reseller.zero_toman", &[])
    } else {
        tr("plan_buttons.price_toman", &[("price", &fmt_commas(amount))])
    }
}

pub fn usage_history_header(account: &ResellerAccount) -> (String, &'static str) {
    if account.pricing_mode == HOURLY {
        (
            tr("reseller.billing_title", &[("username", &account.username)]),
            static_text("reseller.active_time"),
        )
    } else {
        (
            tr("reseller.usage_title", &[("username", &account.username)]),
            static_text("reseller.used"),
        )
    }
}

pub async fn build_usage_history_markdown(
    ctx: &Ctx,
    account: &ResellerAccount,
    page: i64,
    per_page: i64,
) -> (String, bool, bool) {
    let mut snapshots =
        reseller_billing_snapshots::get_snapshots(&ctx.app.db, account.code, per_page + 1, page * per_page)
            .await;
    let has_next = snapshots.len() as i64 > per_page;
    snapshots.truncate(per_page as usize);
    let (count, total_billed) = reseller_billing_snapshots::get_usage_totals(&ctx.app.db, account.code).await;

    let (title, usage_column) = usage_history_header(account);
    let hourly = account.pricing_mode == HOURLY;
    let mut lines = vec![
        title,
        String::new(),
        tr("reseller.total_billed", &[("amount", &fmt_commas(total_billed))]),
        format!("**🧾 Records:** `{count}`"),
        String::new(),
        "---".into(),
        String::new(),
        "<details>".into(),
        "<summary>📋 Usage History</summary>".into(),
        String::new(),
        tr("reseller.billing_columns", &[("column", &usage_column)]),
        "|------|------|------|".into(),
    ];
    if snapshots.is_empty() {
        lines.push("| — | — | — |".into());
    }
    for (index, snap) in snapshots.iter().enumerate() {
        let usage = snapshot_usage_text(&snapshots, index, hourly);
        lines.push(format!(
            "| {} | {usage} | {} |",
            format_billing_datetime(snap.snapshot_at),
            format_charged_toman(snap.billed_amount)
        ));
    }
    lines.extend(["".into(), "</details>".into()]);
    if page > 0 || has_next {
        lines.extend(["".into(), format!("> Page `{}`", page + 1)]);
    }
    (lines.join("\n"), page > 0, has_next)
}

fn snapshot_usage_text(snapshots: &[ResellerBillingSnapshot], index: usize, hourly: bool) -> String {
    if hourly {
        return format_active_minutes(snapshots[index].billed_minutes);
    }
    let snap = &snapshots[index];
    let delta = match snapshots.get(index + 1) {
        None if snap.billed_amount > 0 => snap.used_traffic,
        None => 0,
        Some(prev) if snap.used_traffic < prev.used_traffic => snap.used_traffic,
        Some(prev) => snap.used_traffic - prev.used_traffic,
    };
    usage_size_text(delta.max(0))
}

pub fn fmt_commas(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 { format!("-{out}") } else { out }
}

pub fn fmt_g(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

pub async fn complete_reseller_purchase(
    event: &AnyEvent,
    amount: i64,
    discount_code: Option<String>,
) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();

    let plan_id = state::get_data(ctx, user_id, "reseller_plan_id").await;
    let panel_code = state::get_data(ctx, user_id, "reseller_panel_code").await;
    let username = state::get_data(ctx, user_id, "reseller_username").await;
    let volume_raw = state::get_data(ctx, user_id, "reseller_volume").await;

    let plan = match value_i64(&plan_id) {
        Some(id) => reseller_plans::get_plan(&ctx.app.db, id).await,
        None => None,
    };
    let username = username.as_str().unwrap_or_default().to_string();
    let Some(plan) = plan.filter(|_| !username.is_empty() && !panel_code.is_null()) else {
        let home = crate::keyboards::home::bhome_buttons(ctx, user_id).await.ok();
        match event {
            AnyEvent::Callback(cb) => match home {
                Some(markup) => {
                    cb.edit(tr("reseller.incomplete", &[])).buttons(markup).await?;
                }
                None => {
                    cb.edit(tr("reseller.incomplete", &[])).await?;
                }
            },
            _ => send_text(event, static_text("reseller.incomplete"), None).await?,
        }
        return Ok(());
    };

    if let Some(volume) = volume_value(&volume_raw) {
        let (ok, err) = validate_volume(&plan, volume);
        if !ok {
            answer_alert(event, &err).await?;
            return Ok(());
        }
    } else if requires_volume_input(&plan) {
        answer_alert(event, static_text("reseller.volume_missing")).await?;
        return Ok(());
    }

    if let Some(wallet_error) = min_wallet_error(ctx, &plan, user_id).await.ok().flatten() {
        delete_event_message(event).await;
        respond_event(event, &wallet_error, balance_button_rows(ctx).await).await?;
        return Ok(());
    }

    let (sufficient, mut message) = check_user_balance(ctx, user_id, amount).await;
    if !sufficient {
        let direct_pay = message.is_empty() && direct_pay_flow::is_direct_pay_enabled(ctx).await;
        if message.is_empty() {
            let volume_text = match volume_value(&volume_raw) {
                Some(volume) if volume != 0.0 => format!(
                    "{} {}",
                    pgb_domain::pyfmt::fmt_g(volume),
                    volume_unit_label(&plan.pricing_mode)
                ),
                _ => "-".to_string(),
            };
            let product_label = fa("shop.reseller_product");
            if direct_pay {
                if let Some(code) = discount_code.as_deref() {
                    state::set_data(ctx, user_id, "reseller_discount_code", code).await;
                }
                direct_pay_flow::mark_direct_pay_ready(
                    ctx,
                    user_id,
                    KIND_RESELLER,
                    amount,
                    product_label,
                    &volume_text,
                )
                .await;
                if let AnyEvent::Callback(cb) = event
                    && start_direct_pay_topup(cb).await?
                {
                    return Ok(());
                }
            }
            message = direct_pay_flow::build_insufficient_balance_message(
                ctx,
                user_id,
                amount,
                product_label,
                &volume_text,
                None,
                false,
            )
            .await;
        }
        delete_event_message(event).await;
        let buttons: Rows = if direct_pay {
            direct_pay_balance_rows(ctx)
                .await
                .into_iter()
                .map(|row| row.into_iter().map(to_button).collect())
                .collect()
        } else {
            balance_button_rows(ctx).await
        };
        respond_event(event, &message, buttons).await?;
        return Ok(());
    }

    let order = ResellerPurchase {
        user_id,
        amount,
        reseller_plan_id: plan_id,
        reseller_panel_code: panel_code,
        reseller_username: username,
        reseller_volume: volume_raw,
        discount_code,
    };
    match create_reseller_purchase_for_user(ctx, order).await {
        Ok((true, _)) => delete_event_message(event).await,
        Ok((false, error)) => {
            if !error.is_empty() {
                answer_alert(event, &error).await?;
            }
        }
        Err(err) => {
            tracing::error!("reseller purchase failed user={user_id}: {err}");
            answer_alert(event, static_text("reseller.failed")).await?;
        }
    }
    Ok(())
}

pub async fn edit_event(event: &AnyEvent, text: &str, buttons: Rows) -> HandlerResult {
    if let AnyEvent::Callback(cb) = event {
        cb.edit(text).buttons(buttons).await?;
    }
    Ok(())
}

pub async fn answer_alert(event: &AnyEvent, text: &str) -> HandlerResult {
    if let AnyEvent::Callback(cb) = event {
        cb.answer_alert(text).await?;
    }
    Ok(())
}

pub async fn send_text(event: &AnyEvent, text: &str, buttons: Option<Rows>) -> HandlerResult {
    match event {
        AnyEvent::Callback(cb) => {
            let builder = cb.respond(text);
            match buttons {
                Some(rows) => builder.buttons(rows).await?,
                None => builder.await?,
            };
        }
        AnyEvent::Message(msg) => {
            let builder = msg.respond(text);
            match buttons {
                Some(rows) => builder.buttons(rows).await?,
                None => builder.await?,
            };
        }
        _ => {}
    }
    Ok(())
}

pub async fn respond_event(event: &AnyEvent, text: &str, buttons: Rows) -> HandlerResult {
    send_text(event, text, Some(buttons)).await
}

pub async fn delete_event_message(event: &AnyEvent) {
    match event {
        AnyEvent::Callback(cb) => {
            let _ = cb.delete().await;
        }
        AnyEvent::Message(msg) => {
            let _ = msg.delete().await;
        }
        _ => {}
    }
}
