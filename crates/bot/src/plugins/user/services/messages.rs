use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::i18n::I18n;
use pgb_core::i18n::tr;
use pgb_domain::format::conversions::{convert_storage, gigabytes_to_bytes};
use pgb_domain::format::traffic::{PyNum, format_ip_limit};
use pgb_domain::models::Service;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{discount_codes, plans, services, user as user_repo};
use pgb_panel::models::UserModify;
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::panel_tools::{panel_client, require_panel_userid};
use pgb_services::billing::user_state::{
    clear_user, delete_data_many, get_data, get_step, set_data, set_step,
};

use crate::framework::{
    AnyEvent, EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder, stop_propagation,
};
use crate::keyboards::buy::buy_topup_button;
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::shared::utils::media::Respond;

use super::helpers::{
    display_user_service_search_results, display_user_services, find_panel, find_service, find_user,
    parse_code, remaining_volume_text, value_text,
};
use super::search::{back_to_services_row, validate_service_search_query};
use super::states::{
    SEARCH_KEYS, SERVICE_SEARCH_INPUT_STEP, SERVICE_SEARCH_QUERY_KEY, SERVICE_SEARCH_RESULTS_STEP,
};

const LOG_TRANSFER: &str = "other";

async fn step_is(ctx: &Ctx, user_id: i64, expected: &str) -> bool {
    get_step(ctx, user_id).await.as_deref() == Some(expected)
}

fn default_plan_name(plan_storage: f64, plan_type: &str, reset: &str) -> String {
    convert_storage(PyNum::Float(plan_storage), Some(plan_type), Some(reset), false)
}

async fn respond_home<E: Respond + EventCommon>(ctx: &Ctx, event: &E, text: &str) -> HandlerResult {
    let buttons = bhome_buttons(ctx, event.sender_id()).await?;
    event.respond_with(text).buttons(buttons).send().await?;
    Ok(())
}

pub async fn my_services<E: Respond + EventCommon>(ctx: &Ctx, event: E) -> HandlerResult {
    let user_id = event.sender_id();
    delete_data_many(ctx, user_id, &SEARCH_KEYS).await;
    set_step(ctx, user_id, "SelectService").await;
    user_repo::update_user(&ctx.app.db, user_id, vec![("page", 1i64.into())])
        .await
        .ok();
    let any = event.to_any();
    let callback = match &any {
        AnyEvent::Callback(callback) => Some(callback),
        _ => None,
    };
    display_user_services(ctx, user_id, 1, callback).await?;
    stop_propagation()
}

async fn handle_discount_code(ctx: &Ctx, event: &MessageEvent, code_text: &str) -> HandlerResult {
    let sender = event.sender_id();
    let db = &ctx.app.db;
    let validated = discount_codes::validate_discount_code(db, code_text, Some(sender)).await;
    let message_id =
        value_text(&get_data(ctx, sender, "msg_id_takhfif").await).and_then(|raw| raw.parse::<i32>().ok());
    if let Some(id) = message_id {
        crate::framework::SentMessage::new(ctx.tg.clone(), event.chat_id(), Some(id))
            .delete()
            .await
            .ok();
    }
    let discount = match validated {
        Ok(discount) => discount,
        Err(message) => {
            respond_home(ctx, event, message).await?;
            clear_user(ctx, sender).await;
            set_step(ctx, sender, "home").await;
            return stop_propagation();
        }
    };

    let config_id = value_text(&get_data(ctx, sender, "ConfigID").await).unwrap_or_default();
    let panel_code_raw = value_text(&get_data(ctx, sender, "panel").await);
    let gig_raw = value_text(&get_data(ctx, sender, "gig").await);
    let plan_id =
        value_text(&get_data(ctx, sender, "selected_plan_id").await).and_then(|raw| raw.parse::<i64>().ok());
    let plan = match plan_id {
        Some(id) => plans::get_plan(db, id).await,
        None => {
            let gb = gig_raw
                .as_deref()
                .and_then(|raw| raw.parse::<f64>().ok())
                .unwrap_or(0.0);
            let panel_code = panel_code_raw
                .as_deref()
                .and_then(|raw| raw.parse::<i64>().ok())
                .unwrap_or(0);
            plans::get_plan_by_volume_for_display(db, gb, panel_code).await
        }
    };
    let Some(plan) = plan else {
        return Ok(());
    };
    let deduction = plan.price * (discount.discount_percentage as f64 / 100.0);
    let new_amount = (plan.price - deduction) as i64;

    let Some(service) = find_service(ctx, parse_code(&config_id).unwrap_or(-1)).await else {
        event
            .respond(static_text("services.not_found"))
            .buttons(bhome_buttons(ctx, sender).await?)
            .send()
            .await?;
        return Ok(());
    };

    let plan_gb = gig_raw.as_deref().and_then(|raw| raw.parse().ok()).unwrap_or(0.0);
    let plan_volume = Some(gigabytes_to_bytes(plan_gb)).filter(|bytes| *bytes > 0);
    let mut new_days = plan.duration;
    let (current_remaining, new_remaining) = match fetch_user_for_preview(ctx, &service).await {
        Some(user) => {
            let panel = find_panel(ctx, service.in_panel.unwrap_or_default()).await;
            if let Some(panel) = &panel {
                new_days = super::helpers::preview_days_after_renewal(panel, Some(&user), &plan);
            }
            match panel {
                Some(panel) => super::helpers::preview_remaining_after_renewal(&panel, &user, &plan),
                None => (Some(0), plan_volume),
            }
        }
        None => (Some(0), plan_volume),
    };

    let gig_value = gig_raw
        .as_deref()
        .and_then(|raw| raw.parse::<f64>().ok())
        .unwrap_or(plan.storage);
    let plan_name = default_plan_name(gig_value, &plan.plan_type, &plan.data_limit_reset_strategy);
    let ip_limit = plan.ip_limit;
    let plan_name_with_limit = if ip_limit > 0 {
        tr(
            "services.plan_users",
            &[("plan", &plan_name), ("count", &ip_limit)],
        )
    } else {
        plan_name
    };
    let template = bot_text(ctx, sender, "renewal_discount_confirm_text").await;
    let confirm_text = template
        .replace("{service_code}", &config_id)
        .replace("{plan_name}", &plan_name_with_limit)
        .replace(
            "{current_remaining_volume}",
            &remaining_volume_text(current_remaining),
        )
        .replace("{new_remaining_volume}", &remaining_volume_text(new_remaining))
        .replace("{duration}", &new_days.to_string())
        .replace("{ip_limit}", &format_ip_limit(Some(ip_limit)))
        .replace("{discount_code}", &discount.code)
        .replace("{discount_amount}", &fmt_int_commas(deduction as i64))
        .replace("{original_price}", &fmt_int_commas(plan.price as i64))
        .replace("{final_price}", &fmt_int_commas(new_amount));

    let shortfall = direct_pay_flow::invoice_shortfall_notice(ctx, sender, new_amount, true).await;
    let confirm_text = match shortfall.as_deref() {
        Some(notice) => format!("{confirm_text}\n\n{notice}"),
        None => confirm_text,
    };
    let confirm_button = match shortfall {
        Some(_) => buy_topup_button(ctx, "Confirm_buy_tamdid").await,
        None => InlineButton::inline(
            static_text("services.confirm_purchase_button"),
            "Confirm_buy_tamdid",
        ),
    };
    let confirm_buttons: InlineRows = vec![
        vec![InlineButton::inline(
            static_text("services.discount_applied"),
            "none",
        )],
        vec![
            InlineButton::inline(static_text("common.back"), format!("service_info:{config_id}")),
            confirm_button,
        ],
    ];
    event
        .respond(confirm_text)
        .buttons(confirm_buttons)
        .link_preview(false)
        .send()
        .await?;
    set_data(ctx, sender, "codetakhfif", discount.code.as_str()).await;
    set_data(ctx, sender, "codetakhfif_newprice", new_amount).await;
    set_step(ctx, sender, "Takhfif_confirm_purchase_tamdid").await;
    stop_propagation()
}

async fn fetch_user_for_preview(ctx: &Ctx, service: &Service) -> Option<pgb_panel::models::UserResponse> {
    let panel = find_panel(ctx, service.in_panel.unwrap_or_default()).await?;
    let user_id = require_panel_userid(service).ok()?;
    panel_client(&panel).get_user_by_id(user_id).await.ok()
}

async fn handle_transfer(ctx: &Ctx, event: &MessageEvent, text: &str) -> HandlerResult {
    let sender = event.sender_id();
    if !text.chars().all(|c| c.is_ascii_digit()) || text.is_empty() {
        event
            .respond(static_text("services.transfer_id_only"))
            .send()
            .await?;
        return stop_propagation();
    }
    let target_id: i64 = text.parse().unwrap_or(0);
    if sender == target_id && !event.bot().is_admin(sender) {
        event
            .respond(static_text("services.transfer_to_self"))
            .buttons(bhome_buttons(ctx, sender).await?)
            .html()
            .send()
            .await?;
        return Ok(());
    }

    let Some(target) = find_user(ctx, target_id).await else {
        event
            .respond(static_text("services.transfer_unknown_user"))
            .buttons(bhome_buttons(ctx, sender).await?)
            .html()
            .send()
            .await?;
        return stop_propagation();
    };

    let config_raw = value_text(&get_data(ctx, sender, "TransferConfig").await);
    let config_code = config_raw.as_deref().and_then(|raw| raw.parse::<i64>().ok());
    let db = &ctx.app.db;
    let service = match config_code {
        Some(code) => find_service(ctx, code).await,
        None => None,
    };
    // The prompt can outlive the ownership it was opened with.
    let refusal = match &service {
        None => Some(static_text("services.not_found")),
        Some(service) if service.id != Some(sender) && !event.bot().is_admin(sender) => {
            Some(static_text("services.not_yours"))
        }
        Some(_) => None,
    };
    let (Some(service), None) = (service, refusal) else {
        clear_user(ctx, sender).await;
        set_step(ctx, sender, "home").await;
        respond_home(ctx, event, refusal.unwrap_or_default()).await?;
        return stop_propagation();
    };
    let (moved, reason) = services::transfer_service(db, service.code, target.id).await;
    if !moved {
        tracing::error!(
            "config transfer failed service={} from={sender} to={}: {reason}",
            service.code,
            target.id
        );
        clear_user(ctx, sender).await;
        set_step(ctx, sender, "home").await;
        respond_home(ctx, event, static_text("api_services.transfer_failed")).await?;
        return stop_propagation();
    }
    if let (Some(panel_code), Some(_)) = (service.in_panel, service.panel_userid)
        && let Some(panel) = find_panel(ctx, panel_code).await
    {
        let outcome = async {
            let user_id = require_panel_userid(&service)?;
            panel_client(&panel)
                .modify_user_by_id(
                    user_id,
                    &UserModify {
                        note: Some(target.id.to_string()),
                        ..UserModify::default()
                    },
                )
                .await?;
            anyhow::Ok(())
        }
        .await;
        if let Err(err) = outcome {
            tracing::warn!("Failed to update panel note on transfer: {err:#}");
        }
    }

    event
        .respond(tr(
            "services.transferred",
            &[
                ("code", &config_raw.clone().unwrap_or_default()),
                ("user_id", &target.id),
            ],
        ))
        .buttons(bhome_buttons(ctx, sender).await?)
        .html()
        .send()
        .await?;

    let target_lang = crate::plugins::user::user_lang(ctx, target.id).await;
    let transfer_text = I18n::global().t(
        "services.transfer_received",
        Some(target_lang),
        &[
            ("code", &config_raw.clone().unwrap_or_default()),
            ("user_id", &sender),
        ],
    );
    SendBuilder::new(ctx.tg.clone(), target.id, transfer_text)
        .send()
        .await
        .ok();
    ctx.enqueue_log_markdown(
        LOG_TRANSFER,
        LogText::t(
            "admin_logs.config_transferred",
            &[
                ("code", &config_raw.unwrap_or_default()),
                ("user_id", &sender),
                ("target_id", &target.id),
            ],
        ),
    )
    .await;
    clear_user(ctx, sender).await;
    set_step(ctx, sender, "home").await;
    stop_propagation()
}

pub async fn service_message(ctx: &Ctx, event: MessageEvent) -> HandlerResult {
    let sender = event.sender_id();
    let text = event.text().trim().to_string();
    if step_is(ctx, sender, SERVICE_SEARCH_INPUT_STEP).await {
        return match validate_service_search_query(&text) {
            Ok(query) => {
                set_data(ctx, sender, SERVICE_SEARCH_QUERY_KEY, query.as_str()).await;
                set_step(ctx, sender, SERVICE_SEARCH_RESULTS_STEP).await;
                display_user_service_search_results(ctx, sender, &query, 1, None).await?;
                stop_propagation()
            }
            Err(message) => {
                event
                    .respond(message)
                    .buttons(vec![back_to_services_row()])
                    .send()
                    .await?;
                stop_propagation()
            }
        };
    }
    if step_is(ctx, sender, "WhatingForCodeTakhfifTamdid").await {
        return handle_discount_code(ctx, &event, &text).await;
    }
    if step_is(ctx, sender, "whating_send_TransferConfig").await {
        handle_transfer(ctx, &event, &text).await?;
    }
    stop_propagation()
}

async fn my_services_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx().clone();
    let sender = event.sender_id();
    let step = get_step(&ctx, sender).await.unwrap_or_default();
    if step == "ban" {
        return false;
    }
    if is_keyboard_config_step(Some(step.as_str())) {
        return false;
    }
    let msg = event.text().to_string();
    if msg == "/myaccount" {
        return true;
    }
    is_menu_button(&ctx.app.db, "bt.menu_my_services", &msg).await
}

async fn service_message_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    if event.text().is_empty() {
        return false;
    }
    let ctx = event.ctx().clone();
    let step = get_step(&ctx, event.sender_id()).await.unwrap_or_default();
    matches!(
        step.as_str(),
        SERVICE_SEARCH_INPUT_STEP | "WhatingForCodeTakhfifTamdid" | "whating_send_TransferConfig"
    )
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(my_services_filter),
        bot_is_offline(|event: MessageEvent| async move {
            let ctx = event.ctx().clone();
            my_services(&ctx, event).await
        }),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(service_message_filter),
        bot_is_offline(|event: MessageEvent| async move {
            let ctx = event.ctx().clone();
            service_message(&ctx, event).await
        }),
    )?;
    Ok(())
}
