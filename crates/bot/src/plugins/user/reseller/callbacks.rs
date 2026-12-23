use crate::keyboards::registry::static_text;
use pgb_core::i18n::{fa, tr};
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::{Panels, ResellerAccount, ResellerPlan};
use pgb_domain::repo::{
    discount_codes, panels as panels_repo, reseller_accounts, reseller_plans, user as user_repo,
};
use pgb_domain::texts::get_bot_text;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::reseller_purchase::volume_unit_label;
use pgb_services::panels::admins::{get_reseller_admin, get_reseller_admin_user_count};
use pgb_services::panels::auth::load_panel;
use pgb_services::reseller::addons::{AddonOrder, addon_max_quantity, buy_addon, quote_addon};
use pgb_services::reseller::manage::{
    ACTION_BUY_CAPACITY, ACTION_CHANGE_PASSWORD, ACTION_CREDENTIALS, ACTION_DELETE, ACTION_EXTRA_DAYS,
    ACTION_EXTRA_VOLUME, ACTION_PAUSE, ACTION_RENEW, ACTION_RESUME, ACTION_USAGE_CAP, ACTION_USAGE_REPORT,
    account_actions, delete_account, get_owned_account, is_admin_locked, pause_account, reset_password,
    resume_account,
};
use pgb_services::reseller::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, addon_price, panel_reseller_sale_enabled,
};
use pgb_services::reseller::pricing::{calculate_purchase_price, is_prepaid, requires_volume_input};
use pgb_services::reseller::purchase_quote::{
    admin_username_exists, reseller_sale_open, username_lookup_failed_message,
};
use pgb_services::reseller::renewal::renew_reseller_account;
use pgb_services::reseller::usage_cap::{USAGE_CAPPED_STATUS, set_reseller_usage_cap};

use crate::framework::{
    AnyEvent, CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter,
};
use crate::keyboards::reseller as rs;
use crate::keyboards::{InlineButton, Markup};
use crate::middlewares::decorators::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::reseller::helpers::{
    RenewPreview, Rows, answer_alert, apply_discount_amount, balance_button_rows,
    build_my_reseller_account_buttons, build_reseller_account_detail_text, build_reseller_confirm_text,
    build_reseller_renew_confirm_text, build_usage_history_markdown, buy_reseller_open,
    complete_reseller_purchase, delete_event_message, edit_event, fmt_commas, format_plan_button_text,
    generate_reseller_username, reseller_flow_edit, reseller_text, resolve_reseller_purchase_amount,
    respond_event, send_text, show_account_credentials, show_account_detail, show_reseller_panel_picker,
    to_button, value_i64, volume_value,
};
use crate::plugins::user::reseller::keyboards::{
    build_addon_confirm_buttons, build_addon_preset_buttons, build_delete_confirm_buttons,
    build_delete_final_buttons, build_my_resellers_list_buttons, build_password_confirm_buttons,
    build_reseller_confirm_buttons, build_reseller_plan_buttons, build_reseller_renew_confirm_buttons,
    build_usage_cap_menu_buttons, build_usage_history_buttons,
};
use crate::plugins::user::reseller::states::{
    ADDON_CODE_KEY, ADDON_QUANTITY_KEY, ADDON_TYPE_KEY, LEGACY_CAPACITY_KEYS, RESELLER_FLOW_MSG_KEY,
    STEP_ADDON_CONFIRM, STEP_ADDON_CUSTOM,
};
use crate::plugins::user::start::fetch_welcome_text;
use crate::plugins::user::user_lang;
use crate::shared::reseller_plan_guides::{
    addon_current_line, addon_for_token, addon_name, addon_preview_lines, addon_token_of, addon_unit,
    buyer_plan_guide, guide_placeholders, guide_text_key, load_guide_context, mode_name,
    parse_addon_quantity, toman,
};
use crate::state;

fn addon_action(addon: &str) -> Option<&'static str> {
    match addon {
        ADDON_DAYS => Some(ACTION_EXTRA_DAYS),
        ADDON_VOLUME => Some(ACTION_EXTRA_VOLUME),
        ADDON_USERS => Some(ACTION_BUY_CAPACITY),
        _ => None,
    }
}

fn is_addon(addon: &str) -> bool {
    addon_action(addon).is_some()
}

fn data_parts(data: &str) -> Vec<&str> {
    data.split(':').collect()
}

fn code_of(parts: &[&str], index: usize) -> Option<i64> {
    parts.get(index).and_then(|raw| raw.parse().ok())
}

async fn owned_account(ev: &AnyEvent, code: i64) -> Option<ResellerAccount> {
    let account = get_owned_account(ev.ctx(), code, ev.sender_id()).await;
    if account.is_none() {
        let _ = answer_alert(ev, static_text("reseller.not_found")).await;
    }
    account
}

async fn reject_if_admin_locked(ev: &AnyEvent, account: &ResellerAccount) -> bool {
    if !is_admin_locked(account) {
        return false;
    }
    let _ = answer_alert(ev, static_text("reseller.admin_locked")).await;
    true
}

async fn account_context(ctx: &Ctx, account: &ResellerAccount) -> (Option<Panels>, Option<ResellerPlan>) {
    let panel = panels_repo::get_panel_by_code(&ctx.app.db, account.panel_code)
        .await
        .ok()
        .flatten();
    let plan = match account.plan_id.filter(|id| *id != 0) {
        Some(id) => reseller_plans::get_plan(&ctx.app.db, id).await,
        None => None,
    };
    (panel, plan)
}

async fn reject_unless_allowed(ev: &AnyEvent, account: &ResellerAccount, action: &str) -> bool {
    let (panel, plan) = account_context(ev.ctx(), account).await;
    let actions = account_actions(account, panel.as_ref(), plan.as_ref());
    if actions.contains(action) {
        return false;
    }
    let _ = answer_alert(ev, static_text("api_resellers.action_not_allowed")).await;
    true
}

async fn clear_reseller_discount(ctx: &Ctx, user_id: i64) {
    state::delete_data_many(
        ctx,
        user_id,
        &[
            "reseller_discount_code",
            "reseller_discount_amount",
            "reseller_renew_discount_code",
            "reseller_renew_discount_amount",
        ],
    )
    .await;
}

async fn clear_addon_state(ctx: &Ctx, user_id: i64) {
    let mut keys = vec![ADDON_CODE_KEY, ADDON_TYPE_KEY, ADDON_QUANTITY_KEY];
    keys.extend(LEGACY_CAPACITY_KEYS);
    state::delete_data_many(ctx, user_id, &keys).await;
}

async fn own_renew_plan(ev: &AnyEvent, account: &ResellerAccount) -> Option<ResellerPlan> {
    let plan = match account.plan_id.filter(|id| *id != 0) {
        Some(id) => reseller_plans::get_plan(&ev.ctx().app.db, id).await,
        None => None,
    };
    match plan {
        Some(plan) if plan.pricing_mode == account.pricing_mode => Some(plan),
        _ => {
            let _ = answer_alert(ev, static_text("reseller.renewal_plan_missing")).await;
            None
        }
    }
}

async fn reload_account(ctx: &Ctx, code: i64) -> Option<ResellerAccount> {
    reseller_accounts::get_account(&ctx.app.db, code).await.ok()
}

async fn show_reseller_confirm(ev: &AnyEvent) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let plan_id = state::get_data(ctx, user_id, "reseller_plan_id").await;
    let username = state::get_data(ctx, user_id, "reseller_username").await;
    let volume_raw = state::get_data(ctx, user_id, "reseller_volume").await;
    let Some(plan) = reseller_plans::get_plan(&ctx.app.db, value_i64(&plan_id).unwrap_or(0)).await else {
        return Ok(());
    };
    let volume = volume_value(&volume_raw);
    let (amount, discount_code) = resolve_reseller_purchase_amount(ctx, user_id, &plan, volume).await;
    let min_wallet = load_guide_context(&ctx.app.db).await.min_wallet;
    let mut text = build_reseller_confirm_text(
        &plan,
        username.as_str().unwrap_or_default(),
        volume,
        amount,
        discount_code.as_deref(),
        min_wallet,
    );
    let show_discount = is_prepaid(&plan) && discount_code.is_none();
    let shortfall = direct_pay_flow::invoice_shortfall_notice(ctx, user_id, amount, false).await;
    if let Some(notice) = &shortfall {
        text = format!("{text}\n\n{notice}");
    }
    let rows = build_reseller_confirm_buttons(ctx, show_discount, shortfall.is_some()).await;
    reseller_flow_edit(ev, &text, rows).await?;
    state::set_step(ctx, user_id, "reseller_confirm").await;
    Ok(())
}

async fn show_reseller_renew_confirm(
    ev: &AnyEvent,
    account: &ResellerAccount,
    plan: &ResellerPlan,
) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let mut amount = calculate_purchase_price(plan, None);
    let mut discount_code = state::get_data(ctx, user_id, "reseller_renew_discount_code")
        .await
        .as_str()
        .filter(|code| !code.is_empty())
        .map(str::to_string);
    let discounted = state::get_data(ctx, user_id, "reseller_renew_discount_amount").await;
    if let (Some(code), Some(value)) = (discount_code.as_ref(), value_i64(&discounted)) {
        let _ = code;
        amount = value;
    } else {
        discount_code = None;
    }

    let mut current_limit = account.data_limit.unwrap_or(0);
    let mut used_traffic = 0;
    if let Ok(Some(_)) = panels_repo::get_panel_by_code(&ctx.app.db, account.panel_code).await
        && let Ok(Some(mut panel)) = load_panel(ctx, account.panel_code).await
    {
        match get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
            Ok(Some(admin)) => {
                current_limit = admin.data_limit.unwrap_or(0);
                used_traffic = admin.used_traffic.unwrap_or(0);
            }
            Ok(None) => {}
            Err(err) => tracing::warn!(
                "renew preview could not read panel admin code={}: {err}",
                account.code
            ),
        }
    }
    let balance = user_repo::read_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten()
        .map(|user| user.amount.unwrap_or(0));
    let text = build_reseller_renew_confirm_text(
        account,
        plan,
        &RenewPreview {
            current_limit,
            used_traffic,
            now: chrono::Utc::now().timestamp(),
            balance,
            discount_code: discount_code.as_deref(),
            amount,
        },
    );
    let rows =
        build_reseller_renew_confirm_buttons(ctx, account.code, plan.id, discount_code.is_none()).await;
    reseller_flow_edit(ev, &text, rows).await?;
    state::set_data(ctx, user_id, "reseller_renew_plan_id", plan.id.to_string()).await;
    state::set_data(
        ctx,
        user_id,
        "reseller_renew_account_code",
        account.code.to_string(),
    )
    .await;
    state::set_step(ctx, user_id, "reseller_renew_confirm").await;
    Ok(())
}

async fn load_addon_account(
    ev: &AnyEvent,
    code: i64,
    addon: &str,
) -> Option<(ResellerAccount, ResellerPlan)> {
    let account = owned_account(ev, code).await?;
    if reject_if_admin_locked(ev, &account).await {
        return None;
    }
    let (panel, plan) = account_context(ev.ctx(), &account).await;
    let actions = account_actions(&account, panel.as_ref(), plan.as_ref());
    let wanted = addon_action(addon)?;
    if !actions.contains(wanted) {
        let name = addon_name(addon).unwrap_or_default();
        let _ = answer_alert(ev, &tr("reseller.addon_unavailable", &[("addon", &name)])).await;
        return None;
    }
    Some((account, plan?))
}

async fn show_addon_menu(
    ev: &AnyEvent,
    account: &ResellerAccount,
    plan: &ResellerPlan,
    addon: &str,
) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    clear_addon_state(ctx, user_id).await;
    state::set_step(ctx, user_id, "home").await;
    let note = match addon {
        ADDON_DAYS => tr("reseller.addon_days_note", &[]),
        ADDON_VOLUME => tr("reseller.addon_volume_note", &[]),
        _ => tr("reseller.addon_users_note", &[]),
    };
    let name = addon_name(addon).unwrap_or_default();
    let unit = addon_unit(addon).unwrap_or_default();
    let text = tr(
        "reseller.addon_menu",
        &[
            ("addon", &name),
            ("username", &account.username),
            ("current", &addon_current_line(account, addon)),
            ("unit", &unit),
            ("price", &toman(addon_price(Some(plan), addon))),
            ("note", &note),
        ],
    );
    let rows = build_addon_preset_buttons(ctx, account.code, addon).await;
    reseller_flow_edit(ev, &text, rows).await
}

async fn show_addon_confirm(
    ev: &AnyEvent,
    account: &ResellerAccount,
    plan: &ResellerPlan,
    addon: &str,
    quantity: i64,
) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let quote = match quote_addon(account, Some(plan), addon, quantity) {
        Ok(Ok(quote)) => quote,
        Ok(Err(error)) => {
            send_or_alert(ev, &error).await?;
            return Ok(());
        }
        Err(err) => return Err(err),
    };
    let balance = user_repo::read_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten()
        .map(|user| user.amount.unwrap_or(0))
        .unwrap_or(0);
    let shortfall = (quote.total - balance).max(0);
    let name = addon_name(addon).unwrap_or_default();
    let unit = addon_unit(addon).unwrap_or_default();
    let mut lines = vec![
        tr(
            "reseller.addon_confirm_title",
            &[("addon", &name), ("username", &account.username)],
        ),
        String::new(),
        tr("reseller.before_after", &[]),
    ];
    lines.extend(addon_preview_lines(&quote, account.status == "expired"));
    lines.extend([
        String::new(),
        tr(
            "reseller.addon_quantity",
            &[("quantity", &quote.quantity), ("unit", &unit)],
        ),
        tr(
            "reseller.addon_unit_price",
            &[("unit", &unit), ("price", &toman(quote.unit_price))],
        ),
        tr("reseller.addon_total", &[("price", &toman(quote.total))]),
        tr("reseller.addon_balance", &[("balance", &toman(balance))]),
    ]);
    if shortfall > 0 {
        lines.push(tr("reseller.addon_shortfall", &[("amount", &toman(shortfall))]));
    }
    state::set_data(ctx, user_id, ADDON_CODE_KEY, account.code.to_string()).await;
    state::set_data(ctx, user_id, ADDON_TYPE_KEY, addon).await;
    state::set_data(ctx, user_id, ADDON_QUANTITY_KEY, quote.quantity.to_string()).await;
    let rows = build_addon_confirm_buttons(ctx, account.code, addon, shortfall > 0).await;
    reseller_flow_edit(ev, &lines.join("\n"), rows).await?;
    state::set_step(ctx, user_id, STEP_ADDON_CONFIRM).await;
    Ok(())
}

async fn send_or_alert(ev: &AnyEvent, text: &str) -> HandlerResult {
    match ev {
        AnyEvent::Callback(cb) => {
            cb.answer_alert(text).await?;
        }
        _ => {
            send_text(ev, text, None).await?;
        }
    }
    Ok(())
}

async fn prompt_addon_custom(ev: &AnyEvent, account: &ResellerAccount, addon: &str) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    state::set_data(ctx, user_id, ADDON_CODE_KEY, account.code.to_string()).await;
    state::set_data(ctx, user_id, ADDON_TYPE_KEY, addon).await;
    state::set_step(ctx, user_id, STEP_ADDON_CUSTOM).await;
    let name = addon_name(addon).unwrap_or_default();
    let unit = addon_unit(addon).unwrap_or_default();
    let max = addon_max_quantity(addon).unwrap_or(0);
    let text = tr(
        "reseller.addon_custom",
        &[
            ("addon", &name),
            ("username", &account.username),
            ("unit", &unit),
            ("max", &fmt_commas(max)),
        ],
    );
    let token = addon_token_of(addon).unwrap_or_default();
    let rows = vec![vec![to_button(
        rs::rs_addon_back_button(ctx, account.code, token).await,
    )]];
    reseller_flow_edit(ev, &text, rows).await
}

async fn buy_addon_confirmed(ev: &AnyEvent, code: i64, addon: &str) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    if state::get_step(ctx, user_id).await.as_deref() != Some(STEP_ADDON_CONFIRM) {
        return answer_alert(ev, static_text("reseller.session_expired")).await;
    }
    let stored_code = state::get_data(ctx, user_id, ADDON_CODE_KEY).await;
    let stored_addon = state::get_data(ctx, user_id, ADDON_TYPE_KEY).await;
    let quantity_raw = state::get_data(ctx, user_id, ADDON_QUANTITY_KEY).await;
    let quantity = value_i64(&quantity_raw).filter(|q| *q > 0);
    let code_matches = value_i64(&stored_code) == Some(code);
    if !code_matches || stored_addon.as_str() != Some(addon) || quantity.is_none() {
        return answer_alert(ev, static_text("reseller.session_expired")).await;
    }
    let Some((account, plan)) = load_addon_account(ev, code, addon).await else {
        return Ok(());
    };

    let mut panel = load_panel(ctx, account.panel_code).await.ok().flatten();
    let (success, message) = buy_addon(
        ctx,
        &account,
        panel.as_mut(),
        Some(&plan),
        AddonOrder {
            addon,
            quantity: quantity.unwrap_or(0),
            telegram_id: user_id,
            actor_id: Some(user_id),
            source: "bot",
        },
    )
    .await?;

    clear_addon_state(ctx, user_id).await;
    state::set_step(ctx, user_id, "home").await;
    if !success && message.starts_with(fa("reseller.balance_short")) {
        delete_event_message(ev).await;
        respond_event(ev, &message, balance_button_rows(ctx).await).await?;
        return Ok(());
    }
    answer_alert(ev, &message).await?;
    if let Some(account) = reload_account(ctx, code).await {
        show_account_detail(ev, &account).await?;
    }
    Ok(())
}

async fn show_buy_guide(ev: &AnyEvent, plan: &ResellerPlan) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let guide_ctx = load_guide_context(&ctx.app.db).await;
    let key = guide_text_key(Some(&plan.pricing_mode));
    let default = buyer_plan_guide(
        plan,
        &guide_ctx,
        Some(&format!("🏢 {}", format_plan_button_text(plan))),
    );
    let placeholders = guide_placeholders(plan, &guide_ctx);
    let values: Vec<(&str, String)> = placeholders.into_iter().collect();
    let text = guide_text(ctx, &key, &default, user_id, &values).await;
    let rows = vec![vec![to_button(InlineButton::inline(
        tr("common.back", &[]),
        "ResellerBuy_back_confirm",
    ))]];
    reseller_flow_edit(ev, &text, rows).await
}

async fn guide_text(ctx: &Ctx, key: &str, default: &str, user_id: i64, values: &[(&str, String)]) -> String {
    let lang = user_lang(ctx, user_id).await;
    let mut text = get_bot_text(&ctx.app.db, key, default, Some(lang)).await;
    for (placeholder, value) in values {
        text = text.replace(&format!("{{{placeholder}}}"), value);
    }
    text
}

async fn prompt_reseller_username(ev: &AnyEvent, plan: &ResellerPlan) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let rows = vec![
        vec![to_button(rs::rs_buy_random_username_button(ctx).await)],
        vec![to_button(
            rs::rs_buy_back_button(ctx, &format!("ResellerPanel_{}", plan.panel_code)).await,
        )],
    ];
    reseller_flow_edit(ev, static_text("reseller.ask_username"), rows).await?;
    state::set_step(ctx, user_id, "reseller_enter_username").await;
    Ok(())
}

async fn start_plan_purchase(ev: &AnyEvent, plan: &ResellerPlan) -> HandlerResult {
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let plan_panel = panels_repo::get_panel_by_code(&ctx.app.db, plan.panel_code)
        .await
        .ok()
        .flatten();
    match plan_panel {
        Some(panel) if panel_reseller_sale_enabled(&panel) => {}
        _ => {
            return answer_alert(ev, static_text("api_resellers.panel_not_for_sale")).await;
        }
    }
    clear_reseller_discount(ctx, user_id).await;
    state::set_data(ctx, user_id, "reseller_plan_id", plan.id.to_string()).await;
    state::set_data(ctx, user_id, "reseller_panel_code", plan.panel_code.to_string()).await;
    if requires_volume_input(plan) {
        let unit = volume_unit_label(&plan.pricing_mode);
        let range = match plan.max_volume {
            max if max != 0.0 => tr(
                "reseller.volume_range",
                &[("min", &plan.min_volume), ("max", &plan.max_volume)],
            ),
            _ => String::new(),
        };
        let text = tr(
            "reseller.ask_volume",
            &[
                ("type", &mode_name(Some(&plan.pricing_mode))),
                ("unit", &unit),
                ("range", &range),
            ],
        );
        let rows = vec![vec![to_button(InlineButton::inline(
            tr("common.back", &[]),
            "ResellerBuy_back_panels",
        ))]];
        reseller_flow_edit(ev, &text, rows).await?;
        state::set_step(ctx, user_id, "reseller_enter_volume").await;
        return Ok(());
    }
    prompt_reseller_username(ev, plan).await
}

async fn reseller_buy_callback(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ev = event.to_any();
    let ctx = ev.ctx();
    let user_id = ev.sender_id();
    let data = event.data_str();

    let picker = matches!(
        data.as_str(),
        "ResellerBuy_start" | "ResellerBuy_back_panels" | "ResellerBuy_cancel"
    );
    let open = if picker {
        buy_reseller_open(ctx).await
    } else {
        reseller_sale_open(ctx).await
    };
    if !open && !data.starts_with("ResellerMy") && !data.starts_with("ResellerAccount_") {
        return answer_alert(&ev, static_text("shop.sale_closed")).await;
    }

    if data == "ResellerBuy_cancel" {
        clear_reseller_discount(ctx, user_id).await;
        state::clear_user(ctx, user_id).await;
        let welcome = fetch_welcome_text(ctx).await;
        state::set_step(ctx, user_id, "home").await;
        delete_event_message(&ev).await;
        let home = crate::keyboards::home::bhome_buttons(ctx, user_id).await?;
        send_text_markup(&ev, &welcome, home).await?;
        return Ok(());
    }

    if data == "ResellerBuy_start" || data == "ResellerBuy_back_panels" {
        clear_reseller_discount(ctx, user_id).await;
        let step = state::get_step(ctx, user_id).await.unwrap_or_default();
        if step == "panel" || step.starts_with("reseller_plan_") {
            state::set_step(ctx, user_id, "home").await;
        }
        state::delete_data(ctx, user_id, RESELLER_FLOW_MSG_KEY).await;
        show_reseller_panel_picker(&ev).await?;
        return Ok(());
    }

    if let Some(raw) = data.strip_prefix("ResellerPanel_") {
        let panel_code: i64 = raw.split('_').next().unwrap_or_default().parse()?;
        let panel = panels_repo::get_panel_by_code(&ctx.app.db, panel_code)
            .await
            .ok()
            .flatten();
        let Some(panel) = panel.filter(panel_reseller_sale_enabled) else {
            return answer_alert(&ev, static_text("api_resellers.panel_not_for_sale")).await;
        };
        let plans = reseller_plans::get_all_plans(&ctx.app.db, Some(panel_code), true).await;
        if plans.is_empty() {
            return answer_alert(&ev, static_text("reseller.no_panel_plan")).await;
        }
        state::set_data(ctx, user_id, "reseller_panel_code", panel_code.to_string()).await;
        let prompt = reseller_text(
            ctx,
            "reseller_select_plan_prompt",
            Some(user_id),
            &[("panel_name", panel.name.clone())],
        )
        .await;
        let rows = build_reseller_plan_buttons(ctx, &plans).await;
        reseller_flow_edit(&ev, &prompt, rows).await?;
        state::set_step(ctx, user_id, "reseller_select_plan").await;
        return Ok(());
    }

    if data.starts_with("ResellerPlan_") || data.starts_with("ResellerBuy_go:") {
        let raw = if let Some(rest) = data.strip_prefix("ResellerBuy_go:") {
            rest.split(':').next().unwrap_or_default()
        } else {
            data.split('_').nth(1).unwrap_or_default()
        };
        let plan_id: i64 = raw.parse()?;
        let plan = reseller_plans::get_plan(&ctx.app.db, plan_id)
            .await
            .filter(|plan| plan.enable);
        let Some(plan) = plan else {
            return answer_alert(&ev, static_text("reseller.plan_not_found")).await;
        };
        return start_plan_purchase(&ev, &plan).await;
    }

    if data == "ResellerBuy_guide" || data == "ResellerBuy_back_confirm" {
        if state::get_step(ctx, user_id).await.as_deref() != Some("reseller_confirm") {
            return answer_alert(&ev, static_text("reseller.session_expired")).await;
        }
        if data == "ResellerBuy_back_confirm" {
            return show_reseller_confirm(&ev).await;
        }
        let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
        let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await else {
            return answer_alert(&ev, static_text("reseller.plan_not_found")).await;
        };
        return show_buy_guide(&ev, &plan).await;
    }

    if data == "ResellerBuy_back_username" {
        let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
        if let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await {
            prompt_reseller_username(&ev, &plan).await?;
        }
        return Ok(());
    }

    if data == "ResellerBuy_apply_discount" {
        if state::get_step(ctx, user_id).await.as_deref() != Some("reseller_confirm") {
            return answer_alert(&ev, static_text("reseller.session_expired")).await;
        }
        let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
        let plan = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await;
        match plan {
            Some(plan) if is_prepaid(&plan) => {}
            _ => {
                return answer_alert(&ev, static_text("reseller.discount_not_allowed")).await;
            }
        }
        let rows = vec![vec![to_button(
            rs::rs_buy_back_button(ctx, "ResellerBuy_back_confirm").await,
        )]];
        reseller_flow_edit(&ev, static_text("reseller.ask_discount"), rows).await?;
        state::set_step(ctx, user_id, "reseller_discount_code").await;
        return Ok(());
    }

    if data == "ResellerBuy_confirm" {
        if state::get_step(ctx, user_id).await.as_deref() != Some("reseller_confirm") {
            return answer_alert(&ev, static_text("reseller.session_expired")).await;
        }
        let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
        let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await else {
            return Ok(());
        };
        let volume = volume_value(&state::get_data(ctx, user_id, "reseller_volume").await);
        let (amount, discount_code) = resolve_reseller_purchase_amount(ctx, user_id, &plan, volume).await;
        return complete_reseller_purchase(&ev, amount, discount_code).await;
    }

    if data == "ResellerBuy_random_username" {
        let username = generate_reseller_username("res");
        state::set_data(ctx, user_id, "reseller_username", username).await;
        return show_reseller_confirm(&ev).await;
    }

    if data == "ResellerMy_list" || data == "ResellerMy_open" {
        let accounts = reseller_accounts::get_accounts_by_user(&ctx.app.db, user_id).await;
        let bot_rows = crate::plugins::user::reseller::bot_reseller::my_rows(ctx, user_id).await;
        if accounts.is_empty() && bot_rows.is_empty() {
            let text = reseller_text(ctx, "reseller_my_list_empty", Some(user_id), &[]).await;
            let rows = if buy_reseller_open(ctx).await {
                Some(vec![vec![to_button(rs::rs_buy_start_button(ctx).await)]])
            } else {
                None
            };
            return edit_optional(&ev, &text, rows).await;
        }
        let text = reseller_text(
            ctx,
            "reseller_my_list_intro",
            Some(user_id),
            &[("count", (accounts.len() + bot_rows.len()).to_string())],
        )
        .await;
        let mut rows = bot_rows;
        rows.extend(build_my_resellers_list_buttons(&accounts).await);
        return edit_event(&ev, &text, rows).await;
    }

    let parts = data_parts(&data);
    let action_prefix = data.split(':').next().unwrap_or_default();

    match action_prefix {
        "ResellerAccount_view" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            let step = state::get_step(ctx, user_id).await.unwrap_or_default();
            if matches!(
                step.as_str(),
                STEP_ADDON_CUSTOM | STEP_ADDON_CONFIRM | "reseller_capacity_custom_input"
            ) {
                clear_addon_state(ctx, user_id).await;
                state::set_step(ctx, user_id, "home").await;
            }
            show_account_detail(&ev, &account).await
        }
        "ResellerAccount_pause" | "ResellerAccount_resume" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            let action = if action_prefix == "ResellerAccount_pause" {
                ACTION_PAUSE
            } else {
                ACTION_RESUME
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, action).await
            {
                return Ok(());
            }
            let (ok, msg) = if action == ACTION_PAUSE {
                pause_account(ctx, &account).await?
            } else {
                resume_account(ctx, &account).await?
            };
            answer_alert(&ev, &msg).await?;
            if ok && let Some(account) = reload_account(ctx, code).await {
                show_account_detail(&ev, &account).await?;
            }
            Ok(())
        }
        "ResellerAccount_usage" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let page = code_of(&parts, 2).unwrap_or(0);
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_USAGE_REPORT).await
            {
                return Ok(());
            }
            show_usage_history(&ev, &account, page).await
        }
        "ResellerAccount_usage_cap" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await {
                return Ok(());
            }
            if account.pricing_mode != "usage" {
                return answer_alert(&ev, static_text("reseller.cap_usage_only")).await;
            }
            if reject_unless_allowed(&ev, &account, ACTION_USAGE_CAP).await {
                return Ok(());
            }
            state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
            state::set_step(ctx, user_id, "home").await;
            let used = panel_used_traffic(ctx, &account).await;
            let text = usage_cap_menu_text(&account, used);
            let rows =
                build_usage_cap_menu_buttons(ctx, code, account.usage_cap_bytes.is_some_and(|cap| cap != 0))
                    .await;
            edit_event(&ev, &text, rows).await
        }
        "ResellerAccount_usage_cap_set" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await {
                return Ok(());
            }
            if account.pricing_mode != "usage" {
                return answer_alert(&ev, static_text("reseller.cap_usage_only")).await;
            }
            if reject_unless_allowed(&ev, &account, ACTION_USAGE_CAP).await {
                return Ok(());
            }
            state::set_data(ctx, user_id, "reseller_usage_cap_code", code.to_string()).await;
            state::set_step(ctx, user_id, "reseller_usage_cap_input").await;
            let text = tr("reseller.ask_cap", &[("username", &account.username)]);
            let rows = vec![vec![to_button(InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerAccount_usage_cap:{code}"),
            ))]];
            edit_event(&ev, &text, rows).await
        }
        "ResellerAccount_usage_cap_clear" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(mut account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await {
                return Ok(());
            }
            if account.pricing_mode != "usage" {
                return answer_alert(&ev, static_text("reseller.cap_usage_only")).await;
            }
            if reject_unless_allowed(&ev, &account, ACTION_USAGE_CAP).await {
                return Ok(());
            }
            let (ok, msg) = set_reseller_usage_cap(ctx, &mut account, None, Some(user_id)).await?;
            answer_alert(&ev, &msg).await?;
            if ok && let Some(account) = reload_account(ctx, code).await {
                show_account_detail(&ev, &account).await?;
            }
            Ok(())
        }
        "ResellerAccount_addon" | "ResellerAccount_capacity" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let addon = match parts.get(2) {
                Some(token) => addon_for_token(token),
                None => Some(ADDON_USERS),
            };
            let Some(addon) = addon else {
                return answer_alert(&ev, static_text("reseller.invalid_request")).await;
            };
            let Some((account, plan)) = load_addon_account(&ev, code, addon).await else {
                return Ok(());
            };
            show_addon_menu(&ev, &account, &plan, addon).await
        }
        "ResellerAccount_addon_amount" | "ResellerAccount_capacity_amount" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let (addon, raw) = if action_prefix == "ResellerAccount_capacity_amount" {
                (Some(ADDON_USERS), parts.get(2).copied())
            } else {
                (
                    parts.get(2).and_then(|token| addon_for_token(token)),
                    parts.get(3).copied(),
                )
            };
            let Some(addon) = addon else {
                return answer_alert(&ev, static_text("reseller.invalid_request")).await;
            };
            let quantity = match parse_addon_quantity(addon, raw) {
                Ok(quantity) => quantity,
                Err(error) => return answer_alert(&ev, &error).await,
            };
            let Some((account, plan)) = load_addon_account(&ev, code, addon).await else {
                return Ok(());
            };
            show_addon_confirm(&ev, &account, &plan, addon, quantity).await
        }
        "ResellerAccount_addon_custom" | "ResellerAccount_capacity_custom" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let addon = match parts.get(2) {
                Some(token) => addon_for_token(token),
                None => Some(ADDON_USERS),
            };
            let Some(addon) = addon else {
                return answer_alert(&ev, static_text("reseller.invalid_request")).await;
            };
            let Some((account, _plan)) = load_addon_account(&ev, code, addon).await else {
                return Ok(());
            };
            prompt_addon_custom(&ev, &account, addon).await
        }
        "ResellerAccount_addon_confirm" | "ResellerAccount_capacity_confirm" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let addon = match parts.get(2) {
                Some(token) => addon_for_token(token),
                None => Some(ADDON_USERS),
            };
            let Some(addon) = addon else {
                return answer_alert(&ev, static_text("reseller.invalid_request")).await;
            };
            buy_addon_confirmed(&ev, code, addon).await
        }
        "ResellerAccount_capacity_cancel" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let account = owned_account(&ev, code).await;
            clear_addon_state(ctx, user_id).await;
            state::set_step(ctx, user_id, "home").await;
            if let Some(account) = account {
                show_account_detail(&ev, &account).await?;
            }
            Ok(())
        }
        "ResellerAccount_delete" if data.starts_with("ResellerAccount_delete:") => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_unless_allowed(&ev, &account, ACTION_DELETE).await {
                return Ok(());
            }
            let sub_users = sub_user_count(ctx, &account).await;
            let text = tr(
                "reseller.delete_confirm",
                &[("username", &account.username), ("users", &sub_users)],
            );
            let rows = build_delete_confirm_buttons(ctx, code).await;
            edit_event(&ev, &text, rows).await
        }
        "ResellerAccount_delete_confirm" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_unless_allowed(&ev, &account, ACTION_DELETE).await {
                return Ok(());
            }
            let text = tr("reseller.delete_final", &[("username", &account.username)]);
            let rows = build_delete_final_buttons(ctx, code).await;
            edit_event(&ev, &text, rows).await
        }
        "ResellerAccount_delete_final" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_unless_allowed(&ev, &account, ACTION_DELETE).await {
                return Ok(());
            }
            let (ok, msg) = delete_account(ctx, &account, Some(user_id)).await?;
            answer_alert(&ev, &msg).await?;
            if ok {
                let accounts = reseller_accounts::get_accounts_by_user(&ctx.app.db, user_id).await;
                if accounts.is_empty() {
                    let rows = if buy_reseller_open(ctx).await {
                        Some(vec![vec![to_button(rs::rs_buy_start_button(ctx).await)]])
                    } else {
                        None
                    };
                    edit_optional(&ev, static_text("reseller.list_empty"), rows).await?;
                } else {
                    let rows = build_my_resellers_list_buttons(&accounts).await;
                    edit_event(&ev, &tr("reseller.list", &[("count", &accounts.len())]), rows).await?;
                }
            }
            Ok(())
        }
        "ResellerAccount_creds" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_CREDENTIALS).await
            {
                return Ok(());
            }
            show_account_credentials(&ev, &account).await
        }
        "ResellerAccount_chpwd" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_CHANGE_PASSWORD).await
            {
                return Ok(());
            }
            let text = tr("reseller.change_password", &[("username", &account.username)]);
            let rows = build_password_confirm_buttons(ctx, code).await;
            edit_event(&ev, &text, rows).await
        }
        "ResellerAccount_chpwd_confirm" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_CHANGE_PASSWORD).await
            {
                return Ok(());
            }
            let (ok, msg, _) = reset_password(ctx, &account, Some(user_id)).await?;
            if !ok {
                return answer_alert(&ev, &msg).await;
            }
            if let Some(account) = reload_account(ctx, code).await {
                show_account_credentials(&ev, &account).await?;
            }
            if let AnyEvent::Callback(cb) = &ev {
                cb.answer_text(msg).await?;
            }
            Ok(())
        }
        "ResellerAccount_status" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            show_account_detail(&ev, &account).await
        }
        "ResellerAccount_renew_plan" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let plan_id = code_of(&parts, 2).unwrap_or(0);
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_RENEW).await
            {
                return Ok(());
            }
            let Some(plan) = own_renew_plan(&ev, &account).await else {
                return Ok(());
            };
            if plan_id != plan.id {
                return answer_alert(&ev, static_text("api_resellers.renew_own_plan_only")).await;
            }
            state::delete_data_many(
                ctx,
                user_id,
                &["reseller_renew_discount_code", "reseller_renew_discount_amount"],
            )
            .await;
            show_reseller_renew_confirm(&ev, &account, &plan).await
        }
        "ResellerAccount_renew_discount" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let plan_id = code_of(&parts, 2).unwrap_or(0);
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_RENEW).await
            {
                return Ok(());
            }
            if plan_id != account.plan_id.unwrap_or(0) {
                return answer_alert(&ev, static_text("api_resellers.renew_own_plan_only")).await;
            }
            state::set_data(ctx, user_id, "reseller_renew_account_code", code.to_string()).await;
            state::set_data(ctx, user_id, "reseller_renew_plan_id", plan_id.to_string()).await;
            let rows = vec![vec![to_button(InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerAccount_renew_plan:{code}:{plan_id}"),
            ))]];
            reseller_flow_edit(&ev, static_text("reseller.ask_renewal_discount"), rows).await?;
            state::set_step(ctx, user_id, "reseller_renew_discount_code").await;
            Ok(())
        }
        "ResellerAccount_renew_confirm" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let plan_id = code_of(&parts, 2).unwrap_or(0);
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_RENEW).await
            {
                return Ok(());
            }
            let Some(plan) = own_renew_plan(&ev, &account).await else {
                return Ok(());
            };
            if plan_id != plan.id {
                return answer_alert(&ev, static_text("api_resellers.renew_own_plan_only")).await;
            }
            let stored_code = state::get_data(ctx, user_id, "reseller_renew_account_code").await;
            let stored_plan = state::get_data(ctx, user_id, "reseller_renew_plan_id").await;
            if state::get_step(ctx, user_id).await.as_deref() != Some("reseller_renew_confirm")
                || value_i64(&stored_code) != Some(code)
                || value_i64(&stored_plan) != Some(plan.id)
            {
                return answer_alert(&ev, static_text("reseller.reopen_renewal")).await;
            }
            let discount_code = state::get_data(ctx, user_id, "reseller_renew_discount_code")
                .await
                .as_str()
                .filter(|code| !code.is_empty())
                .map(str::to_string);
            let (success, msg) = renew_reseller_account(
                ctx,
                code,
                plan.id,
                user_id,
                discount_code.as_deref(),
                Some(user_id),
            )
            .await?;
            state::delete_data_many(
                ctx,
                user_id,
                &[
                    "reseller_renew_discount_code",
                    "reseller_renew_discount_amount",
                    "reseller_renew_plan_id",
                    "reseller_renew_account_code",
                ],
            )
            .await;
            state::set_step(ctx, user_id, "home").await;
            if !success && msg.starts_with(fa("reseller.balance_short")) {
                delete_event_message(&ev).await;
                respond_event(&ev, &msg, balance_button_rows(ctx).await).await?;
                return Ok(());
            }
            answer_alert(&ev, &msg).await?;
            if success && let Some(account) = reload_account(ctx, code).await {
                show_account_detail(&ev, &account).await?;
            }
            Ok(())
        }
        "ResellerAccount_renew" => {
            let Some(code) = code_of(&parts, 1) else {
                return Ok(());
            };
            let Some(account) = owned_account(&ev, code).await else {
                return Ok(());
            };
            if reject_if_admin_locked(&ev, &account).await
                || reject_unless_allowed(&ev, &account, ACTION_RENEW).await
            {
                return Ok(());
            }
            let Some(plan) = own_renew_plan(&ev, &account).await else {
                return Ok(());
            };
            state::delete_data_many(
                ctx,
                user_id,
                &["reseller_renew_discount_code", "reseller_renew_discount_amount"],
            )
            .await;
            show_reseller_renew_confirm(&ev, &account, &plan).await
        }
        _ => Ok(()),
    }
}

async fn edit_optional(ev: &AnyEvent, text: &str, rows: Option<Rows>) -> HandlerResult {
    match (ev, rows) {
        (AnyEvent::Callback(cb), Some(rows)) => {
            cb.edit(text).buttons(rows).await?;
        }
        (AnyEvent::Callback(cb), None) => {
            cb.edit(text).await?;
        }
        _ => {}
    }
    Ok(())
}

async fn send_text_markup(ev: &AnyEvent, text: &str, markup: Markup) -> HandlerResult {
    if let AnyEvent::Callback(cb) = ev {
        cb.respond(text).buttons(markup).await?;
    }
    Ok(())
}

async fn sub_user_count(ctx: &Ctx, account: &ResellerAccount) -> i64 {
    let Ok(Some(mut panel)) = load_panel(ctx, account.panel_code).await else {
        return 0;
    };
    get_reseller_admin_user_count(ctx, &mut panel, account.panel_admin_id)
        .await
        .unwrap_or(0)
}

async fn panel_used_traffic(ctx: &Ctx, account: &ResellerAccount) -> i64 {
    let Ok(Some(mut panel)) = load_panel(ctx, account.panel_code).await else {
        return 0;
    };
    match get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        Ok(Some(admin)) => admin.used_traffic.unwrap_or(0),
        _ => 0,
    }
}

pub(crate) fn usage_cap_menu_text(account: &ResellerAccount, used_bytes: i64) -> String {
    let cap_line = match account.usage_cap_bytes.filter(|cap| *cap != 0) {
        Some(cap) => format_size(Some(PyNum::Int(cap)), 0),
        None => tr("reseller.no_limit", &[]),
    };
    let status_note = if account.status == USAGE_CAPPED_STATUS {
        static_text("reseller.cap_reached_note")
    } else {
        ""
    };
    tr(
        "reseller.cap_menu",
        &[
            ("username", &account.username),
            ("used", &format_size(Some(PyNum::Int(used_bytes)), 0)),
            ("cap", &cap_line),
            ("note", &status_note),
        ],
    )
}

async fn show_usage_history(ev: &AnyEvent, account: &ResellerAccount, page: i64) -> HandlerResult {
    let ctx = ev.ctx();
    let (markdown, has_prev, has_next) =
        build_usage_history_markdown(ctx, account, page, USAGE_HISTORY_PER_PAGE).await;
    let rows = build_usage_history_buttons(ctx, account.code, page, has_prev, has_next).await;
    let prepared =
        pgb_telegram::format::rich::prepare_rich_markdown(&markdown).unwrap_or_else(|_| markdown.clone());
    edit_event(ev, &prepared, rows).await
}

/// 500 rich blocks, minus 10 for the usage table overhead and 5 as safety margin.
const USAGE_HISTORY_PER_PAGE: i64 = 485;

pub fn parse_usage_cap_gb(raw: &str) -> Option<f64> {
    let text: String = raw
        .trim()
        .chars()
        .filter(|c| *c != ',' && *c != '\u{60c}')
        .collect();
    if text.is_empty() {
        return None;
    }
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
}

async fn reseller_buy_message_filter(event: &MessageEvent, step: &str) -> bool {
    event.is_private()
        && !event.raw_text().is_empty()
        && state::get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(step)
}

async fn volume_filter(event: MessageEvent) -> bool {
    reseller_buy_message_filter(&event, "reseller_enter_volume").await
}

async fn username_filter(event: MessageEvent) -> bool {
    reseller_buy_message_filter(&event, "reseller_enter_username").await
}

async fn discount_filter(event: MessageEvent) -> bool {
    reseller_buy_message_filter(&event, "reseller_discount_code").await
}

async fn renew_discount_filter(event: MessageEvent) -> bool {
    reseller_buy_message_filter(&event, "reseller_renew_discount_code").await
}

async fn usage_cap_filter(event: MessageEvent) -> bool {
    reseller_buy_message_filter(&event, "reseller_usage_cap_input").await
}

async fn addon_custom_filter(event: MessageEvent) -> bool {
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    event.is_private()
        && !event.raw_text().is_empty()
        && (step == STEP_ADDON_CUSTOM || step == "reseller_capacity_custom_input")
}

async fn reseller_volume_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if !reseller_sale_open(ctx).await {
        return Ok(());
    }
    let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
    let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await else {
        return Ok(());
    };
    let ev = AnyEvent::Message(event.clone());
    let Ok(volume) = event.raw_text().trim().replace(',', "").parse::<f64>() else {
        send_text(&ev, static_text("reseller.number_only"), None).await?;
        return Ok(());
    };
    let (ok, err) = pgb_services::billing::reseller_purchase::validate_volume(&plan, volume);
    if !ok {
        send_text(&ev, &err, None).await?;
        return Ok(());
    }
    state::set_data(ctx, user_id, "reseller_volume", format!("{volume:?}")).await;
    delete_event_message(&ev).await;
    prompt_reseller_username(&ev, &plan).await
}

async fn reseller_username_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if !reseller_sale_open(ctx).await {
        return Ok(());
    }
    let ev = AnyEvent::Message(event.clone());
    let username = event.raw_text().trim().to_string();
    if username.chars().count() < 3 {
        send_text(&ev, static_text("reseller.username_short"), None).await?;
        return Ok(());
    }
    let panel_code = value_i64(&state::get_data(ctx, user_id, "reseller_panel_code").await);
    if let Some(code) = panel_code
        && let Ok(Some(mut panel)) = load_panel(ctx, code).await
    {
        match admin_username_exists(ctx, &mut panel, &username).await {
            Ok(true) => {
                send_text(&ev, static_text("reseller.username_taken"), None).await?;
                return Ok(());
            }
            Ok(false) => {}
            Err(_) => {
                send_text(&ev, username_lookup_failed_message(), None).await?;
                return Ok(());
            }
        }
    }
    state::set_data(ctx, user_id, "reseller_username", username).await;
    delete_event_message(&ev).await;
    show_reseller_confirm(&ev).await
}

async fn reseller_discount_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if !reseller_sale_open(ctx).await {
        return Ok(());
    }
    let ev = AnyEvent::Message(event.clone());
    let code = event.raw_text().trim().to_uppercase();
    let validated = discount_codes::validate_discount_code(&ctx.app.db, &code, Some(user_id)).await;
    delete_event_message(&ev).await;
    let discount = match validated {
        Ok(discount) => discount,
        Err(message) => {
            send_text(&ev, message, None).await?;
            return Ok(());
        }
    };
    let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_plan_id").await);
    let plan = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await;
    let Some(plan) = plan.filter(is_prepaid) else {
        send_text(&ev, static_text("reseller.discount_not_allowed"), None).await?;
        return Ok(());
    };
    let volume = volume_value(&state::get_data(ctx, user_id, "reseller_volume").await);
    let base = calculate_purchase_price(&plan, volume);
    let discounted = apply_discount_amount(base, discount.discount_percentage as f64);
    state::set_data(ctx, user_id, "reseller_discount_code", discount.code.clone()).await;
    state::set_data(ctx, user_id, "reseller_discount_amount", discounted.to_string()).await;
    show_reseller_confirm(&ev).await
}

async fn reseller_renew_discount_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let ev = AnyEvent::Message(event.clone());
    let code = event.raw_text().trim().to_uppercase();
    let validated = discount_codes::validate_discount_code(&ctx.app.db, &code, Some(user_id)).await;
    delete_event_message(&ev).await;
    let discount = match validated {
        Ok(discount) => discount,
        Err(message) => {
            send_text(&ev, message, None).await?;
            return Ok(());
        }
    };
    let plan_id = value_i64(&state::get_data(ctx, user_id, "reseller_renew_plan_id").await);
    let account_code = value_i64(&state::get_data(ctx, user_id, "reseller_renew_account_code").await);
    let plan = reseller_plans::get_plan(&ctx.app.db, plan_id.unwrap_or(0)).await;
    let account = match account_code {
        Some(code) => get_owned_account(ctx, code, user_id).await,
        None => None,
    };
    let (Some(plan), Some(account)) = (plan, account) else {
        state::set_step(ctx, user_id, "home").await;
        send_text(&ev, static_text("reseller.renewal_expired"), None).await?;
        return Ok(());
    };
    if account.plan_id.unwrap_or(0) != plan.id {
        state::set_step(ctx, user_id, "home").await;
        send_text(&ev, static_text("reseller.renewal_expired"), None).await?;
        return Ok(());
    }
    let base = calculate_purchase_price(&plan, None);
    let discounted = apply_discount_amount(base, discount.discount_percentage as f64);
    state::set_data(
        ctx,
        user_id,
        "reseller_renew_discount_code",
        discount.code.clone(),
    )
    .await;
    state::set_data(
        ctx,
        user_id,
        "reseller_renew_discount_amount",
        discounted.to_string(),
    )
    .await;
    show_reseller_renew_confirm(&ev, &account, &plan).await
}

async fn reseller_usage_cap_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let ev = AnyEvent::Message(event.clone());
    let code_raw = state::get_data(ctx, user_id, "reseller_usage_cap_code").await;
    let Some(code) = value_i64(&code_raw) else {
        state::set_step(ctx, user_id, "home").await;
        return Ok(());
    };
    let Some(mut account) = reload_account(ctx, code).await else {
        state::set_step(ctx, user_id, "home").await;
        state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
        send_text(&ev, static_text("reseller.account_not_found"), None).await?;
        return Ok(());
    };
    if account.telegram_id != user_id {
        state::set_step(ctx, user_id, "home").await;
        state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
        send_text(&ev, static_text("reseller.account_not_found"), None).await?;
        return Ok(());
    }
    if is_admin_locked(&account) {
        state::set_step(ctx, user_id, "home").await;
        state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
        send_text(&ev, static_text("reseller.account_paused"), None).await?;
        return Ok(());
    }
    if account.pricing_mode != "usage" {
        state::set_step(ctx, user_id, "home").await;
        state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
        send_text(&ev, static_text("reseller.cap_usage_only"), None).await?;
        return Ok(());
    }
    let Some(gb) = parse_usage_cap_gb(event.raw_text()) else {
        send_text(&ev, static_text("reseller.cap_invalid"), None).await?;
        return Ok(());
    };
    let gigabytes = if gb <= 0.0 { None } else { Some(gb) };
    let (success, msg) = set_reseller_usage_cap(ctx, &mut account, gigabytes, Some(user_id)).await?;
    state::delete_data(ctx, user_id, "reseller_usage_cap_code").await;
    state::set_step(ctx, user_id, "home").await;
    send_text(&ev, &msg, None).await?;
    if success && let Some(account) = reload_account(ctx, code).await {
        let text = build_reseller_account_detail_text(ctx, &account, false).await;
        let rows = build_my_reseller_account_buttons(ctx, &account).await;
        send_text(&ev, &text, Some(rows)).await?;
    }
    Ok(())
}

async fn reseller_addon_custom_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let ev = AnyEvent::Message(event.clone());
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let code_raw = state::get_data(ctx, user_id, ADDON_CODE_KEY).await;
    let code_raw = if code_raw.is_null() {
        state::get_data(ctx, user_id, "reseller_capacity_code").await
    } else {
        code_raw
    };
    let addon = if step == STEP_ADDON_CUSTOM {
        state::get_data(ctx, user_id, ADDON_TYPE_KEY)
            .await
            .as_str()
            .map(str::to_string)
            .unwrap_or_default()
    } else {
        ADDON_USERS.to_string()
    };
    let Some(code) = value_i64(&code_raw).filter(|_| is_addon(&addon)) else {
        clear_addon_state(ctx, user_id).await;
        state::set_step(ctx, user_id, "home").await;
        return Ok(());
    };
    let Some(account) = get_owned_account(ctx, code, user_id).await else {
        clear_addon_state(ctx, user_id).await;
        state::set_step(ctx, user_id, "home").await;
        send_text(&ev, static_text("reseller.account_not_found"), None).await?;
        return Ok(());
    };
    if is_admin_locked(&account) {
        clear_addon_state(ctx, user_id).await;
        state::set_step(ctx, user_id, "home").await;
        send_text(&ev, static_text("reseller.account_paused"), None).await?;
        return Ok(());
    }
    let (panel, plan) = account_context(ctx, &account).await;
    let actions = account_actions(&account, panel.as_ref(), plan.as_ref());
    let action_allowed = addon_action(&addon).is_some_and(|action| actions.contains(action));
    let Some(plan) = plan.filter(|_| action_allowed) else {
        clear_addon_state(ctx, user_id).await;
        state::set_step(ctx, user_id, "home").await;
        let name = addon_name(&addon).unwrap_or_default();
        send_text(&ev, &tr("reseller.addon_unavailable", &[("addon", &name)]), None).await?;
        return Ok(());
    };

    let quantity = match parse_addon_quantity(&addon, Some(event.raw_text())) {
        Ok(quantity) => quantity,
        Err(error) => {
            let text =
                reseller_text_with_default(ctx, "reseller_capacity_invalid_amount", user_id, &error).await;
            send_text(&ev, &text, None).await?;
            return Ok(());
        }
    };
    delete_event_message(&ev).await;
    show_addon_confirm(&ev, &account, &plan, &addon, quantity).await
}

async fn reseller_text_with_default(ctx: &Ctx, key: &str, user_id: i64, default: &str) -> String {
    let lang = user_lang(ctx, user_id).await;
    get_bot_text(&ctx.app.db, key, default, Some(lang)).await
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().pattern(r"^Reseller(Buy|Panel|Plan|My|Account)_"),
        bot_is_offline(reseller_buy_callback),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(volume_filter),
        bot_is_offline(reseller_volume_message),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(username_filter),
        bot_is_offline(reseller_username_message),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(discount_filter),
        bot_is_offline(reseller_discount_message),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(renew_discount_filter),
        bot_is_offline(reseller_renew_discount_message),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(usage_cap_filter),
        bot_is_offline(reseller_usage_cap_message),
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(addon_custom_filter),
        bot_is_offline(reseller_addon_custom_message),
    )?;
    Ok(())
}
