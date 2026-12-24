use crate::keyboards::registry::static_text;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, tr};
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::format::traffic::{PyNum, format_ip_limit};
use pgb_domain::models::{Panels, Plan, Service};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, plans};
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::direct_pay::{KIND_RENEW, bot_text, cancel_pending_for_user};
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::panel_tools::{panel_client, require_panel_userid};
use pgb_services::billing::renewal::{
    PanelUsage, Renewed, apply_panel_user_renewal, days_left, save_renewal, volume_text,
};
use pgb_services::billing::sticky_discount::claim_discount_use;
use pgb_services::billing::user_state::{clear_user, get_data, get_step, set_data, set_step};
use pgb_services::billing::vpn_renew::plan_fits_service;
use pgb_services::users::locks::with_service_lock;
use pgb_services::webapp::{ChargeFailure, charge_then_apply_checked, user_error, user_message};

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::buy::{build_ms_renew_confirm_button_rows, ms_renew_back_button};
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::user::balance::{direct_pay_balance_rows, start_direct_pay_topup};
use crate::shared::guards::callback_guards::notify_session_expired;
use crate::shared::keyboards::duration_buttons::build_duration_selection_button_rows;

use super::super::helpers::{
    alert, back_to_service, check_user_balance, create_balance_button, date_stamps,
    deny_unless_owner_or_admin, display_mode_of, fetch_panel_user, find_panel, find_service,
    generate_volume_buttons_tamdid, is_fair_usage_service, is_test_service, log_other, parse_code,
    plan_name_with_limit, preview_days_after_renewal, preview_remaining_after_renewal, remaining_volume_text,
    value_text,
};

async fn step_is(ctx: &Ctx, user_id: i64, expected: &str) -> bool {
    get_step(ctx, user_id).await.as_deref() == Some(expected)
}

async fn renew_topup_prompt(ctx: &Ctx, event: &CallbackEvent, message: &str) -> HandlerResult {
    if !start_direct_pay_topup(event).await? {
        event
            .edit(message)
            .buttons(direct_pay_balance_rows(ctx).await)
            .send()
            .await?;
    }
    Ok(())
}

async fn set_tamdid_step(ctx: &Ctx, user_id: i64, step: &str) {
    set_step(ctx, user_id, step).await;
}

async fn expired(event: &CallbackEvent) -> HandlerResult {
    notify_session_expired(event).await?;
    Ok(())
}

fn text_or_empty(value: &serde_json::Value) -> String {
    value_text(value).unwrap_or_default()
}

pub async fn start_renewal(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let selected_code = data.replace("TamdidVPN_", "");
    let step = get_step(ctx, sender).await.unwrap_or_default();
    if step.starts_with("ToServiceAdmin:") {
        set_data(ctx, sender, "from_admin", "1").await;
    }
    let Some(result) = find_service(ctx, parse_code(&selected_code).unwrap_or(-1)).await else {
        return Ok(());
    };
    if deny_unless_owner_or_admin(event, &result).await? {
        return Ok(());
    }
    if is_test_service(&result) {
        alert(event, static_text("api_services.test_not_changeable")).await?;
        return Ok(());
    }
    let panel = find_panel(ctx, result.in_panel.unwrap_or_default()).await;
    let display_mode = display_mode_of(panel.as_ref());
    let is_fair = is_fair_usage_service(ctx, &result).await;
    let code = result.code;

    if display_mode == "duration_first" {
        let durations = plans::get_unique_durations(&ctx.app.db, result.in_panel.unwrap_or_default()).await;
        if durations.is_empty() {
            alert(event, static_text("services.no_renewal_plan")).await?;
            return Ok(());
        }
        let renewal_text = if is_fair {
            let message = bot_text(ctx, sender, "buy_select_duration_message").await;
            tr("services.renew_fair_pick_duration", &[("message", &message)])
        } else {
            bot_text(ctx, sender, "renewal_step_one_text").await
        };
        let back = back_to_service(ctx, sender, &code.to_string()).await;
        let back_row = vec![ms_renew_back_button(ctx, back).await];
        let make_callback = |duration: i64| format!("SelectDurationGroupForTamdid:{code}:{duration}");
        let rows = build_duration_selection_button_rows(
            &ctx.app.db,
            result.in_panel.unwrap_or_default(),
            &durations,
            "tamdid",
            &make_callback,
            back_row,
        )
        .await;
        event.edit(renewal_text).buttons(rows).send().await?;
        set_data(ctx, sender, "ConfigID", selected_code.as_str()).await;
    } else {
        let renewal_text = if is_fair {
            tr("services.renew_fair_step_one", &[])
        } else {
            bot_text(ctx, sender, "renewal_step_one_text").await
        };
        set_tamdid_step(ctx, sender, "selectTamdid").await;
        set_data(ctx, sender, "ConfigID", selected_code.as_str()).await;
        let rows = generate_volume_buttons_tamdid(ctx, code, None, Some(sender)).await;
        event.edit(renewal_text).buttons(rows).send().await?;
    }
    set_data(ctx, sender, "panel", result.in_panel.unwrap_or_default()).await;
    Ok(())
}

pub async fn select_duration(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() < 3 {
        return Ok(());
    }
    let config_code = parts[1];
    let Ok(duration) = parts[2].parse::<i64>() else {
        return Ok(());
    };
    let Some(result) = find_service(ctx, parse_code(config_code).unwrap_or(-1)).await else {
        alert(event, static_text("services.not_found")).await?;
        return Ok(());
    };
    let is_fair = is_fair_usage_service(ctx, &result).await;
    let renewal_text = if is_fair {
        tr("services.renew_fair_step_two", &[("duration", &duration)])
    } else {
        let panel_name = find_panel(ctx, result.in_panel.unwrap_or_default())
            .await
            .map_or(tr("services.panel", &[]), |panel| panel.name);
        bot_text(ctx, sender, "renewal_step_two_text")
            .await
            .replace(
                "{duration}",
                &tr("services.duration_days", &[("days", &duration)]),
            )
            .replace("{panel_name}", &panel_name)
    };
    let rows = generate_volume_buttons_tamdid(ctx, result.code, Some(&[duration]), Some(sender)).await;
    event.edit(renewal_text).buttons(rows).send().await?;
    set_tamdid_step(ctx, sender, "selectTamdid").await;
    Ok(())
}

pub async fn select_plan(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "selectTamdid").await {
        return expired(event).await;
    }
    let Some(plan_id) = data
        .split('_')
        .next_back()
        .and_then(|raw| raw.parse::<i64>().ok())
    else {
        alert(event, static_text("services.plan_invalid")).await?;
        return Ok(());
    };
    let db = &ctx.app.db;
    let Some(plan) = plans::get_plan(db, plan_id).await else {
        alert(event, static_text("services.plan_not_found")).await?;
        return Ok(());
    };
    let config_id = text_or_empty(&get_data(ctx, sender, "ConfigID").await);
    let Some(service) = find_service(ctx, parse_code(&config_id).unwrap_or(-1)).await else {
        alert(event, static_text("services.not_found")).await?;
        return Ok(());
    };
    if !plan_fits_service(&plan, &service) {
        alert(event, static_text("services.plan_not_found")).await?;
        return Ok(());
    }

    set_tamdid_step(ctx, sender, "crconf_tamdid").await;
    set_data(ctx, sender, "gig", plan.storage).await;
    set_data(ctx, sender, "selected_plan_id", plan_id).await;

    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("services.service_panel_missing")).await?;
        return Ok(());
    };

    let panel_user = fetch_user_for_service(&panel, &service).await;
    let new_days = preview_days_after_renewal(&panel, panel_user.as_ref(), &plan);
    let (current_remaining, new_remaining) = match panel_user {
        Some(user) => preview_remaining_after_renewal(&panel, &user, &plan),
        None => (
            Some(0),
            Some(gigabytes_to_bytes(plan.storage)).filter(|bytes| *bytes > 0),
        ),
    };

    let ip_limit_text = format_ip_limit(Some(plan.ip_limit));
    let plan_name = pgb_domain::format::conversions::convert_storage(
        PyNum::Float(plan.storage),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );
    let template = bot_text(ctx, sender, "renewal_final_step_text").await;
    let confirm_text = template
        .replace("{service_code}", &config_id)
        .replace("{plan_name}", &plan_name)
        .replace(
            "{current_remaining_volume}",
            &remaining_volume_text(current_remaining),
        )
        .replace("{new_remaining_volume}", &remaining_volume_text(new_remaining))
        .replace("{duration}", &new_days.to_string())
        .replace("{ip_limit}", &ip_limit_text)
        .replace("{price}", &fmt_int_commas(plan.price as i64));
    let shortfall = direct_pay_flow::invoice_shortfall_notice(ctx, sender, plan.price as i64, true).await;
    let confirm_text = match shortfall.as_deref() {
        Some(notice) => format!("{confirm_text}\n\n{notice}"),
        None => confirm_text,
    };

    let back_confirm = back_to_service(ctx, sender, &config_id).await;
    let rows = build_ms_renew_confirm_button_rows(
        ctx,
        &format!("confirm_purchase_tamdid_{}", plan.id),
        &back_confirm,
        "ApplyCodeTakhfifTamdid",
        shortfall.is_some(),
    )
    .await;
    if event
        .edit(confirm_text)
        .link_preview(false)
        .buttons(rows)
        .send()
        .await
        .is_err()
    {
        alert(event, static_text("services.renewal_page_failed")).await?;
    }
    Ok(())
}

async fn fetch_user_for_service(
    panel: &Panels,
    service: &Service,
) -> Option<pgb_panel::models::UserResponse> {
    fetch_panel_user(panel, service).await.ok()
}

async fn renew_on_panel(panel: &Panels, service: &Service, plan: &Plan) -> anyhow::Result<Renewed> {
    let user = fetch_panel_user(panel, service).await?;
    let panel_userid = require_panel_userid(service)?;
    apply_panel_user_renewal(
        &panel_client(panel),
        panel,
        panel_userid,
        &PanelUsage::from(&user),
        plan,
    )
    .await
}

async fn charge_and_renew(
    ctx: &Ctx,
    user_id: i64,
    panel: &Panels,
    service: &Service,
    plan: &Plan,
    price: i64,
) -> Result<Option<(Renewed, i64)>, ChargeFailure> {
    let renewal = async {
        let change = Change::new(Reason::Renew).about("service", &service.username);
        let charged = charge_then_apply_checked(ctx, user_id, price, change, || {
            renew_on_panel(panel, service, plan)
        })
        .await?;
        if let Some((renewed, _)) = &charged {
            save_renewal(ctx, service.code, renewed, plan.ip_limit).await;
        }
        Ok(charged)
    };
    with_service_lock(ctx, service.code, renewal)
        .await
        .unwrap_or_else(|| {
            Err(ChargeFailure {
                error: user_error(static_text("reseller.in_progress")),
                refunded: false,
            })
        })
}

pub async fn confirm_renewal(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "crconf_tamdid").await {
        return expired(event).await;
    }
    let plan_id = data.split('_').nth(3).and_then(|raw| raw.parse::<i64>().ok());
    let Some(plan_id) = plan_id else {
        alert(event, static_text("services.data_invalid")).await?;
        return Ok(());
    };
    let db = &ctx.app.db;
    let Some(plan) = plans::get_plan(db, plan_id).await else {
        alert(event, static_text("reseller.plan_not_found")).await?;
        return Ok(());
    };
    let gig = plan.storage;
    let panel_code_raw = get_data(ctx, sender, "panel").await;
    let config_raw = get_data(ctx, sender, "ConfigID").await;
    let (Some(_), Some(config_id)) = (value_text(&panel_code_raw), value_text(&config_raw)) else {
        event
            .edit(static_text("services.details_missing"))
            .buttons(bhome_buttons(ctx, sender).await?)
            .send()
            .await?;
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&config_id).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    if is_test_service(&service) {
        alert(event, static_text("api_services.test_not_changeable")).await?;
        return Ok(());
    }
    if !plan_fits_service(&plan, &service) {
        alert(event, static_text("reseller.plan_not_found")).await?;
        return Ok(());
    }

    let (sufficient, message) = check_user_balance(ctx, sender, plan.price as i64).await;
    if !sufficient {
        cancel_pending_for_user(ctx, sender).await;
        if direct_pay_flow::is_direct_pay_renew_enabled(ctx).await {
            let price = plan.price as i64;
            let product_label = tr("services.renewal_product", &[("name", &service.username)]);
            let volume_text = tr(
                "services.renewal_volume",
                &[
                    (
                        "volume",
                        &pgb_domain::format::conversions::convert_storage(
                            PyNum::Float(gig),
                            Some(&plan.plan_type),
                            Some(&plan.data_limit_reset_strategy),
                            false,
                        ),
                    ),
                    ("days", &plan.duration),
                ],
            );
            set_data(ctx, sender, "selected_plan_id", plan.id).await;
            set_data(ctx, sender, "gig", gig).await;
            set_data(ctx, sender, "direct_pay_config_name", service.username.as_str()).await;
            direct_pay_flow::mark_direct_pay_ready(
                ctx,
                sender,
                KIND_RENEW,
                price,
                &product_label,
                &volume_text,
            )
            .await;
            let message = direct_pay_flow::build_insufficient_balance_message(
                ctx,
                sender,
                price,
                &product_label,
                &volume_text,
                None,
                true,
            )
            .await;
            renew_topup_prompt(ctx, event, &message).await?;
        } else {
            event
                .edit(message)
                .buttons(create_balance_button(ctx).await)
                .send()
                .await?;
        }
        return Ok(());
    }

    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        return Ok(());
    };
    let price = plan.price as i64;
    // Leave the confirm step so a double tap cannot renew twice.
    set_step(ctx, sender, "home").await;
    let charged = charge_and_renew(ctx, sender, &panel, &service, &plan, price).await;
    let (renewed, new_amount) = match charged {
        Ok(Some(value)) => value,
        Ok(None) => {
            alert(event, static_text("services.wallet_short")).await?;
            return Ok(());
        }
        Err(failure) => {
            tracing::error!(
                "tamdid renewal failed user={sender} refunded={}: {:#}",
                failure.refunded,
                failure.error
            );
            if failure.refunded {
                show_renewal_refunded(ctx, event, &config_id).await?;
            } else if let Some(message) = user_message(&failure.error) {
                alert(event, &message).await?;
            }
            return Ok(());
        }
    };
    let (new_hajm, new_days) = (renewed.data_limit, days_left(renewed.expire, plan.duration));
    let plan_name = plan_name_with_limit(&plan, true);
    let template = bot_text(ctx, sender, "renewal_success_text").await;
    let expiration_date_text = tr("services.days_later", &[("days", &new_days)]);
    let txt = template
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username)
        .replace("{plan_name}", &plan_name)
        .replace("{new_volume}", &volume_text(new_hajm, 0))
        .replace("{expiration_date}", &expiration_date_text)
        .replace("{price}", &fmt_int_commas(price))
        .replace("{new_balance}", &fmt_int_commas(new_amount));

    let (mf, jf) = date_stamps();
    let volume_in = |lang| {
        pgb_domain::format::convert_storage_in(
            PyNum::Float(gig),
            Some(&plan.plan_type),
            Some(&plan.data_limit_reset_strategy),
            false,
            lang,
        )
    };
    let render = |lang| {
        I18n::global().t(
            "admin_logs.renewed",
            Some(lang),
            &[
                ("user_id", &sender),
                ("date", &mf),
                ("jalali_date", &jf),
                ("code", &config_id),
                ("name", &service.username),
                ("volume", &volume_in(lang)),
                (
                    "new_volume",
                    &pgb_domain::format::format_size_in(Some(PyNum::Int(new_hajm)), 2, lang),
                ),
                ("days", &new_days),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_amount)),
            ],
        )
    };
    let log_text = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(sender);

    let back = back_to_service(ctx, sender, &config_id).await;
    let inline_rows = renewal_result_rows(new_hajm, &back);
    event.edit(txt).buttons(inline_rows).send().await?;

    log_other(ctx, log_text).await;
    clear_user(ctx, sender).await;
    Ok(())
}

async fn show_renewal_refunded(ctx: &Ctx, event: &CallbackEvent, config_id: &str) -> HandlerResult {
    let back = back_to_service(ctx, event.sender_id(), config_id).await;
    event
        .edit(static_text("services.renewal_refunded"))
        .buttons(vec![vec![InlineButton::inline(
            static_text("common.back_plain"),
            back,
        )]])
        .send()
        .await?;
    Ok(())
}

fn renewal_result_rows(new_hajm: i64, back: &str) -> InlineRows {
    vec![
        vec![
            InlineButton::inline(volume_text(new_hajm, 2), "none"),
            InlineButton::inline(static_text("services.new_volume_label"), "none"),
        ],
        vec![InlineButton::inline(static_text("common.back_plain"), back)],
    ]
}

pub async fn request_discount_code(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "crconf_tamdid").await {
        return expired(event).await;
    }
    let config_id = text_or_empty(&get_data(ctx, sender, "ConfigID").await);
    let back = back_to_service(ctx, sender, &config_id).await;
    event
        .edit(static_text("services.ask_discount"))
        .link_preview(false)
        .buttons(vec![vec![ms_renew_back_button(ctx, back).await]])
        .send()
        .await?;
    set_data(ctx, sender, "msg_id_takhfif", event.message_id()).await;
    set_tamdid_step(ctx, sender, "WhatingForCodeTakhfifTamdid").await;
    Ok(())
}

pub async fn confirm_discounted_renewal(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "Takhfif_confirm_purchase_tamdid").await {
        return expired(event).await;
    }
    let db = &ctx.app.db;
    let gig_raw = get_data(ctx, sender, "gig").await;
    let new_price_raw = get_data(ctx, sender, "codetakhfif_newprice").await;
    let config_raw = get_data(ctx, sender, "ConfigID").await;
    let code_raw = get_data(ctx, sender, "codetakhfif").await;
    let panel_raw = get_data(ctx, sender, "panel").await;
    let plan_raw = get_data(ctx, sender, "selected_plan_id").await;

    let plan_id = value_text(&plan_raw).and_then(|raw| raw.parse::<i64>().ok());
    let plan = match plan_id {
        Some(id) => plans::get_plan(db, id).await,
        None => None,
    };
    let (Some(gig), Some(new_price_text), Some(config_id), Some(code), Some(_), Some(plan)) = (
        value_text(&gig_raw).and_then(|raw| raw.parse::<f64>().ok()),
        value_text(&new_price_raw),
        value_text(&config_raw),
        value_text(&code_raw),
        value_text(&panel_raw),
        plan,
    ) else {
        event
            .edit(static_text("services.details_missing"))
            .buttons(bhome_buttons(ctx, sender).await?)
            .send()
            .await?;
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&config_id).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    if !plan_fits_service(&plan, &service) {
        alert(event, static_text("reseller.plan_not_found")).await?;
        return Ok(());
    }
    let new_price = new_price_text
        .parse::<f64>()
        .map(|value| value as i64)
        .unwrap_or(plan.price as i64);

    let (sufficient, message) = check_user_balance(ctx, sender, new_price).await;
    if !sufficient {
        cancel_pending_for_user(ctx, sender).await;
        if direct_pay_flow::is_direct_pay_renew_enabled(ctx).await {
            let product_label = tr("services.renewal_product", &[("name", &service.username)]);
            let volume_text = tr(
                "services.renewal_volume",
                &[
                    (
                        "volume",
                        &pgb_domain::format::conversions::convert_storage(
                            PyNum::Float(gig),
                            Some(&plan.plan_type),
                            Some(&plan.data_limit_reset_strategy),
                            false,
                        ),
                    ),
                    ("days", &plan.duration),
                ],
            );
            set_data(ctx, sender, "selected_plan_id", plan.id).await;
            set_data(ctx, sender, "discount_code", code.as_str()).await;
            set_data(ctx, sender, "direct_pay_config_name", service.username.as_str()).await;
            direct_pay_flow::mark_direct_pay_ready(
                ctx,
                sender,
                KIND_RENEW,
                new_price,
                &product_label,
                &volume_text,
            )
            .await;
            let message = direct_pay_flow::build_insufficient_balance_message(
                ctx,
                sender,
                new_price,
                &product_label,
                &volume_text,
                None,
                true,
            )
            .await;
            renew_topup_prompt(ctx, event, &message).await?;
        } else {
            event
                .edit(message)
                .buttons(create_balance_button(ctx).await)
                .send()
                .await?;
        }
        return Ok(());
    }

    // Leave the confirm step so a double tap cannot renew twice.
    set_step(ctx, sender, "home").await;
    let mut claimed = false;
    let mut delivered = false;
    let mut refunded = false;
    let outcome: anyhow::Result<()> = async {
        if let Err(message) = claim_discount_use(ctx, &code, sender).await {
            alert(event, message).await?;
            return Ok(());
        }
        claimed = true;
        let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
            discount_codes::release_discount_use(db, &code, sender).await;
            return Ok(());
        };
        let charged = charge_and_renew(ctx, sender, &panel, &service, &plan, new_price)
            .await
            .map_err(|failure| {
                refunded = failure.refunded;
                failure.error
            })?;
        let Some((renewed, new_amount)) = charged else {
            claimed = false;
            discount_codes::release_discount_use(db, &code, sender).await;
            alert(event, static_text("services.wallet_short")).await?;
            return Ok(());
        };
        delivered = true;
        let (new_hajm, new_days) = (renewed.data_limit, days_left(renewed.expire, plan.duration));
        let plan_name = plan_name_with_limit(&plan, true);
        let template = bot_text(ctx, sender, "renewal_success_text").await;
        let txt = template
            .replace("{service_code}", &service.code.to_string())
            .replace("{config_name}", &service.username)
            .replace("{plan_name}", &plan_name)
            .replace("{new_volume}", &volume_text(new_hajm, 0))
            .replace(
                "{expiration_date}",
                &tr("services.days_later", &[("days", &new_days)]),
            )
            .replace("{price}", &fmt_int_commas(new_price))
            .replace("{new_balance}", &fmt_int_commas(new_amount));

        let (mf, jf) = date_stamps();
        let volume_in = |lang| {
            pgb_domain::format::convert_storage_in(
                PyNum::Float(gig),
                Some(&plan.plan_type),
                Some(&plan.data_limit_reset_strategy),
                false,
                lang,
            )
        };
        let render = |lang| {
            I18n::global().t(
                "admin_logs.renewed_with_discount",
                Some(lang),
                &[
                    ("user_id", &sender),
                    ("date", &mf),
                    ("jalali_date", &jf),
                    ("code", &config_id),
                    ("discount_code", &code),
                    ("volume", &volume_in(lang)),
                    (
                        "new_volume",
                        &pgb_domain::format::format_size_in(Some(PyNum::Int(new_hajm)), 2, lang),
                    ),
                    ("days", &new_days),
                    ("full_price", &fmt_int_commas(plan.price as i64)),
                    ("price", &fmt_int_commas(new_price)),
                    ("discount", &(fmt_int_commas(plan.price as i64 - new_price))),
                    ("balance", &fmt_int_commas(new_amount)),
                ],
            )
        };
        let log_text = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(sender);

        let back = back_to_service(ctx, sender, &config_id).await;
        event
            .edit(txt)
            .buttons(renewal_result_rows(new_hajm, &back))
            .send()
            .await?;
        log_other(ctx, log_text).await;
        clear_user(ctx, sender).await;
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        if claimed && !delivered {
            discount_codes::release_discount_use(db, &code, sender).await;
        }
        tracing::error!("discounted renewal failed user={sender} refunded={refunded}: {err:#}");
        if refunded {
            show_renewal_refunded(ctx, event, &config_id).await?;
        } else if let Some(message) = user_message(&err) {
            alert(event, &message).await?;
        }
    }
    Ok(())
}
