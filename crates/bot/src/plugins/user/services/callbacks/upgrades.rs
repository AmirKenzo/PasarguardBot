use crate::keyboards::registry::static_text;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, tr};
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::keyboards as keyboards_repo;
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::direct_pay::cancel_pending_for_user;
use pgb_services::billing::upgrade::{Upgrade, add_volume, extend_time};
use pgb_services::billing::user_state::{get_step, set_data, set_step};
use pgb_services::webapp::panel_settings::{
    get_panel_time_plan, get_panel_volume_plan, panel_has_time_plans, panel_has_volume_plans,
    panel_time_plans, panel_volume_plans,
};
use pgb_services::webapp::user_message;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::markup::InlineButton;
use crate::shared::keyboards::panel_buttons::{
    build_time_upgrade_select_buttons, build_time_upgrade_tariff_text, build_volume_upgrade_select_buttons,
    build_volume_upgrade_tariff_text,
};

use super::super::helpers::{
    alert, back_to_service, check_user_balance, find_panel, find_service, is_fair_usage_service,
    is_test_service, log_other, parse_code,
};

const BALANCE_BUTTON_KEY: &str = "bt.menu_add_balance";

async fn expired(event: &CallbackEvent) -> HandlerResult {
    crate::shared::guards::callback_guards::notify_session_expired(event).await?;
    Ok(())
}

async fn step_is(ctx: &Ctx, user_id: i64, expected: &str) -> bool {
    get_step(ctx, user_id).await.as_deref() == Some(expected)
}

async fn mark_admin_origin(ctx: &Ctx, user_id: i64) {
    if get_step(ctx, user_id)
        .await
        .unwrap_or_default()
        .starts_with("ToServiceAdmin:")
    {
        set_data(ctx, user_id, "from_admin", "1").await;
    }
}

fn balance_button_row(back: &str, balance_text: &str) -> Vec<InlineButton> {
    vec![
        InlineButton::inline(balance_text, "back_to_balance"),
        InlineButton::inline(static_text("common.back"), back),
    ]
}

pub async fn open_volume_upgrade(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    cancel_pending_for_user(ctx, sender).await;
    let code = data.split(':').nth(1).unwrap_or_default().to_string();
    mark_admin_origin(ctx, sender).await;

    let service = find_service(ctx, parse_code(&code).unwrap_or(-1)).await;
    if let Some(service) = service.as_ref() {
        if is_test_service(service) {
            alert(event, static_text("api_services.test_not_changeable")).await?;
            return Ok(());
        }
        if service.package_size.unwrap_or(0) != 0 && is_fair_usage_service(ctx, service).await {
            let back = back_to_service(ctx, sender, &code).await;
            event
                .edit(static_text("services.fair_no_extra_volume"))
                .buttons(vec![vec![InlineButton::inline(
                    static_text("common.back_plain"),
                    back,
                )]])
                .send()
                .await?;
            return Ok(());
        }
    }

    let back = back_to_service(ctx, sender, &code).await;
    let panel = match service.as_ref() {
        Some(service) => find_panel(ctx, service.in_panel.unwrap_or_default()).await,
        None => None,
    };
    let Some(panel) = panel.filter(panel_has_volume_plans) else {
        alert(event, static_text("services.no_volume_plans")).await?;
        return Ok(());
    };
    let text = build_volume_upgrade_tariff_text(&panel_volume_plans(&panel));
    let rows = build_volume_upgrade_select_buttons(&panel, &code, back, None);
    event.edit(text).buttons(rows).send().await?;
    set_step(ctx, sender, "KharidSize_Select").await;
    Ok(())
}

pub async fn open_time_upgrade(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    cancel_pending_for_user(ctx, sender).await;
    let code = data.split(':').nth(1).unwrap_or_default().to_string();
    mark_admin_origin(ctx, sender).await;

    let service = find_service(ctx, parse_code(&code).unwrap_or(-1)).await;
    if let Some(service) = service.as_ref()
        && is_test_service(service)
    {
        alert(event, static_text("api_services.test_not_changeable")).await?;
        return Ok(());
    }

    let back = back_to_service(ctx, sender, &code).await;
    let panel = match service.as_ref() {
        Some(service) => find_panel(ctx, service.in_panel.unwrap_or_default()).await,
        None => None,
    };
    let Some(panel) = panel.filter(panel_has_time_plans) else {
        alert(event, static_text("services.no_time_plans")).await?;
        return Ok(());
    };
    let text = build_time_upgrade_tariff_text(&panel_time_plans(&panel));
    let rows = build_time_upgrade_select_buttons(&panel, &code, back, None);
    event.edit(text).buttons(rows).send().await?;
    set_step(ctx, sender, "KharidZaman_Select").await;
    Ok(())
}

fn parse_upgrade_payload(data: &str) -> Option<(String, i64)> {
    let mut parts = data.split('@').skip(1);
    Some((parts.next()?.to_string(), parts.next()?.parse().ok()?))
}

async fn show_insufficient_balance(
    ctx: &Ctx,
    event: &CallbackEvent,
    message: String,
    back: &str,
) -> HandlerResult {
    let balance_text = keyboards_repo::get_button_text(
        &ctx.app.db,
        BALANCE_BUTTON_KEY,
        Some(static_text("buttons.bt.menu_add_balance")),
    )
    .await;
    event
        .edit(message)
        .buttons(vec![balance_button_row(back, &balance_text)])
        .send()
        .await?;
    Ok(())
}

pub async fn apply_volume_upgrade(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "KharidSize_Select").await {
        return expired(event).await;
    }
    let Some((code, plan_id)) = parse_upgrade_payload(data) else {
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    if is_test_service(&service) {
        alert(event, static_text("api_services.test_not_changeable")).await?;
        return Ok(());
    }
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("services.volume_plan_invalid")).await?;
        return Ok(());
    };
    let Some(plan) = get_panel_volume_plan(&panel, plan_id) else {
        alert(event, static_text("services.volume_plan_invalid")).await?;
        return Ok(());
    };

    let size = plan.storage_gb;
    let price = plan.price;
    let (sufficient, message) = check_user_balance(ctx, sender, price).await;
    let back = back_to_service(ctx, sender, &code).await;
    if !sufficient {
        cancel_pending_for_user(ctx, sender).await;
        return show_insufficient_balance(ctx, event, message, &back).await;
    }

    // Leave the selection step so a double tap cannot charge twice.
    set_step(ctx, sender, "home").await;

    let upgrade = Upgrade {
        user_id: sender,
        service: &service,
        panel: &panel,
        price,
    };
    let upgraded = match add_volume(ctx, upgrade, gigabytes_to_bytes(size.as_f64())).await {
        Ok(upgraded) => upgraded,
        Err(err) => {
            let Some(message) = user_message(&err) else {
                return Err(err);
            };
            alert(event, &message).await?;
            return Ok(());
        }
    };
    let Some((new_hajm, new_amount)) = upgraded else {
        alert(event, static_text("services.wallet_short")).await?;
        return Ok(());
    };

    let size_text = size.to_py_string();
    event
        .edit(tr(
            "services.volume_added",
            &[
                ("name", &service.username),
                ("volume", &size_text),
                ("new_volume", &format_size(Some(PyNum::Int(new_hajm)), 2)),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_amount)),
            ],
        ))
        .buttons(vec![vec![InlineButton::inline(
            static_text("common.back_plain"),
            back,
        )]])
        .send()
        .await?;

    let (mf, jf) = super::super::helpers::date_stamps();
    let render = |lang| {
        I18n::global().t(
            "admin_logs.volume_bought",
            Some(lang),
            &[
                ("user_id", &sender),
                ("code", &service.code),
                ("name", &service.username),
                ("volume", &size_text),
                (
                    "new_volume",
                    &pgb_domain::format::format_size_in(Some(PyNum::Int(new_hajm)), 2, lang),
                ),
                ("date", &mf),
                ("jalali_date", &jf),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_amount)),
            ],
        )
    };
    log_other(
        ctx,
        LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(sender),
    )
    .await;
    Ok(())
}

pub async fn apply_time_upgrade(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    if !step_is(ctx, sender, "KharidZaman_Select").await {
        return expired(event).await;
    }
    let Some((code, plan_id)) = parse_upgrade_payload(data) else {
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    if is_test_service(&service) {
        alert(event, static_text("api_services.test_not_changeable")).await?;
        return Ok(());
    }
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("services.time_plan_invalid")).await?;
        return Ok(());
    };
    let Some(plan) = get_panel_time_plan(&panel, plan_id) else {
        alert(event, static_text("services.time_plan_invalid")).await?;
        return Ok(());
    };

    let day_time = plan.duration_days;
    let price = plan.price;
    let (sufficient, message) = check_user_balance(ctx, sender, price).await;
    let back = back_to_service(ctx, sender, &code).await;
    if !sufficient {
        cancel_pending_for_user(ctx, sender).await;
        return show_insufficient_balance(ctx, event, message, &back).await;
    }

    // Leave the selection step so a double tap cannot charge twice.
    set_step(ctx, sender, "home").await;

    let upgrade = Upgrade {
        user_id: sender,
        service: &service,
        panel: &panel,
        price,
    };
    let upgraded = match extend_time(ctx, upgrade, day_time).await {
        Ok(upgraded) => upgraded,
        Err(err) => {
            let Some(message) = user_message(&err) else {
                return Err(err);
            };
            alert(event, &message).await?;
            return Ok(());
        }
    };
    let Some((new_time, new_amount)) = upgraded else {
        alert(event, static_text("services.wallet_short")).await?;
        return Ok(());
    };

    let expiry_text = timestamp_to_persian_expiry(DateInput::Timestamp(new_time as f64)).unwrap_or_default();
    event
        .edit(tr(
            "services.time_added",
            &[
                ("name", &service.username),
                ("days", &day_time),
                ("expiry", &expiry_text),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_amount)),
            ],
        ))
        .buttons(vec![vec![InlineButton::inline(
            static_text("common.back_plain"),
            back,
        )]])
        .send()
        .await?;

    let (mf, jf) = super::super::helpers::date_stamps();
    log_other(
        ctx,
        LogText::t(
            "admin_logs.time_bought",
            &[
                ("user_id", &sender),
                ("code", &service.code),
                ("name", &service.username),
                ("days", &day_time),
                ("expiry", &expiry_text),
                ("date", &mf),
                ("jalali_date", &jf),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_amount)),
            ],
        ),
    )
    .await;
    Ok(())
}
