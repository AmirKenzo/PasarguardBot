use pgb_core::i18n::{fa, fa_with, tr};
use std::sync::Arc;

use pgb_domain::format::conversions::{day_to_timestamp, gigabytes_to_bytes};
use pgb_domain::format::dates::time_date;
use pgb_domain::models::User;
use pgb_domain::repo::{panels, services};
use pgb_panel::models::{DataLimitResetStrategy, UserCreate};
use pgb_services::billing::media::create_qr_code;
use pgb_services::billing::panel_tools::panel_client;
use pgb_services::billing::user_state::{clear_user, get_data, set_step};
use pgb_services::panels::groups::panel_group_ids;
use pgb_services::payments::support::log_type;
use pgb_services::webapp::usernames::{panel_user_exists, username_lookup_failed_message};
use pgb_services::{Ctx, LogText};
use pgb_telegram::FileSource;

pub use crate::shared::utils::pytext::py_isdigit;

use crate::framework::{AnyEvent, CallbackEvent, EventCommon, HandlerResult, SendBuilder};
use crate::keyboards::common::{styled_copy_button, styled_webview_button};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::user::services::helpers::{build_service_text, find_panel, find_user, value_text};
use crate::shared::utils::username::is_panel_username_conflict;

use super::states::{ADMIN_SERVICE_LIST_PREFIX, STEP_PANEL};
use super::texts::random_username_button_text;

pub fn respond(event: &AnyEvent, text: impl Into<String>) -> SendBuilder {
    match event {
        AnyEvent::Message(event) => event.respond(text),
        AnyEvent::Callback(event) => event.respond(text),
        other => SendBuilder::new(other.client().clone(), other.chat_id(), text),
    }
}

pub fn random_username_button() -> InlineButton {
    InlineButton::inline(random_username_button_text(), "admin_random_username")
}

pub fn py_int(text: &str) -> anyhow::Result<i64> {
    services::py_int_str(text)
        .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}"))
}

pub async fn data_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    value_text(&get_data(ctx, user_id, key).await)
}

pub async fn data_int(ctx: &Ctx, user_id: i64, key: &str) -> Option<i64> {
    data_text(ctx, user_id, key)
        .await
        .and_then(|text| services::py_int_str(&text))
}

fn subscription_link(base_url: &str, raw: &str) -> String {
    if raw.starts_with("http") {
        raw.to_string()
    } else {
        format!("{base_url}{raw}")
    }
}

pub async fn finalize_admin_config(event: &AnyEvent, username: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let panel_code = data_int(ctx, sender, "AdminPanel").await;
    let gb_config = data_text(ctx, sender, "GBConfig").await.unwrap_or_default();
    let time_config = data_text(ctx, sender, "TimeConfig").await.unwrap_or_default();
    let user_id_text = data_text(ctx, sender, "UserID").await.unwrap_or_default();

    let panel = match panel_code {
        Some(code) => find_panel(ctx, code).await,
        None => None,
    };
    let Some(panel) = panel else {
        anyhow::bail!("admin config panel not found: {panel_code:?}");
    };
    let username_taken = match panel_user_exists(&panel, username).await {
        Ok(taken) => taken,
        Err(_) => {
            respond(event, username_lookup_failed_message()).send().await?;
            return Ok(());
        }
    };
    if username_taken {
        respond(event, tr("manage_user.username_taken", &[]))
            .buttons(vec![random_username_button()])
            .send()
            .await?;
        return Ok(());
    }

    let code_service: i64 = rand::Rng::random_range(&mut rand::rng(), 10_000..=9_999_999);
    let gb_value: f64 = gb_config.trim().parse()?;
    let time_value = py_int(&time_config)?;
    let target_user = py_int(&user_id_text)?;
    let client = panel_client(&panel);
    let mut new_user = UserCreate::new(username);
    new_user.group_ids = Some(panel_group_ids(ctx, &panel).await?);
    new_user.data_limit = Some(gigabytes_to_bytes(gb_value));
    new_user.expire = Some(day_to_timestamp(time_value).into());
    new_user.note = Some(user_id_text.clone());
    new_user.data_limit_reset_strategy = Some(DataLimitResetStrategy::NoReset);
    let added_user = match client.add_user_for(target_user, &new_user).await {
        Ok(user) => user,
        Err(err) if is_panel_username_conflict(&err) => {
            respond(event, tr("manage_user.username_exists", &[]))
                .buttons(vec![random_username_button()])
                .send()
                .await?;
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    let subscription_url = subscription_link(
        &panel.base_url,
        added_user.subscription_url.as_deref().unwrap_or_default(),
    );
    let qr = create_qr_code(&subscription_url)?;

    let txt = fa_with(
        "manage_user.config_created",
        &[
            ("panel_name", &panel.name),
            ("code", &code_service),
            ("username", &username),
            ("days", &time_config),
            ("volume", &gb_config),
            ("subscription_url", &subscription_url),
        ],
    );
    let now = time_date(None)?;
    let log_text = LogText::t(
        "admin_logs.config_created_by_admin",
        &[
            ("user_id", &user_id_text),
            ("mf", &now.mf),
            ("jf", &now.jf),
            ("code", &code_service),
            ("username", &username),
            ("days", &time_config),
            ("volume", &gb_config),
            ("panel_code", &panel.code),
            ("panel_name", &panel.name),
            ("subscription_url", &subscription_url),
        ],
    );

    let buttons: InlineRows = vec![
        vec![styled_webview_button(
            fa("trial.details_button"),
            subscription_url.clone(),
            None,
        )],
        vec![styled_copy_button(
            fa("trial.copy_button"),
            subscription_url.clone(),
            None,
        )],
    ];
    SendBuilder::new(event.client().clone(), target_user, txt)
        .file(FileSource::Bytes {
            name: Some(format!("{code_service}.png")),
            data: Arc::new(qr),
        })
        .buttons(buttons)
        .send()
        .await?;
    services::create_service(
        db,
        vec![
            ("code", code_service.into()),
            ("username", username.into()),
            ("enable", true.into()),
            ("in_panel", panel.code.into()),
            ("panel_userid", added_user.id.into()),
            ("id", target_user.into()),
            ("package_size", gigabytes_to_bytes(gb_value).into()),
            ("createtime", now.stamp.into()),
            ("period_start", now.stamp.into()),
            ("expiration_time", day_to_timestamp(time_value).into()),
            ("is_test", false.into()),
        ],
    )
    .await?;
    ctx.enqueue_log_markdown(log_type::OTHER, log_text).await;
    respond(event, tr("manage_user.config_sent", &[]))
        .buttons(vec![InlineButton::inline(
            tr("common.back_plain", &[]),
            format!("BackToUserManagement:{user_id_text}"),
        )])
        .send()
        .await?;
    clear_user(ctx, sender).await;
    set_step(ctx, sender, STEP_PANEL).await;
    Ok(())
}

pub fn admin_service_list_page(page: Option<i64>) -> i64 {
    page.filter(|page| *page != 0).unwrap_or(1).max(1)
}

pub async fn display_user_services_admin(
    event: &CallbackEvent,
    user_id: i64,
    current_page: i64,
) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let user_services = services::get_services_reverse(db, user_id).await;

    let Some(target_user) = find_user(ctx, user_id).await else {
        SendBuilder::new(event.client().clone(), sender, tr("reseller.user_not_found", &[]))
            .send()
            .await?;
        return Ok(());
    };
    let display_user: User = find_user(ctx, sender).await.unwrap_or(target_user);

    let row_size = if display_user.service_buttons_per_row != 0 {
        display_user.service_buttons_per_row
    } else {
        1
    };
    let row_count = if display_user.service_button_rows != 0 {
        display_user.service_button_rows
    } else {
        5
    };
    let panel_limit = (row_size * row_count).min(20);

    if user_services.is_empty() {
        SendBuilder::new(
            event.client().clone(),
            sender,
            tr("manage_user.no_active_service", &[]),
        )
        .send()
        .await?;
        return Ok(());
    }

    let total_services = user_services.len() as i64;
    let num_pages = ((total_services + panel_limit - 1).div_euclid(panel_limit)).max(1);
    let current_page = admin_service_list_page(Some(current_page)).min(num_pages);
    let start_index = ((current_page - 1) * panel_limit) as usize;
    let end_index = (start_index + panel_limit as usize).min(user_services.len());

    let all_panels = panels::get_all_panels(&ctx.app.db).await.unwrap_or_default();
    let mut service_buttons: InlineRows = Vec::new();
    let mut current_row: Vec<InlineButton> = Vec::new();
    for service in &user_services[start_index.min(end_index)..end_index] {
        let panel_name = all_panels
            .iter()
            .find(|panel| Some(panel.code) == service.in_panel)
            .map_or_else(
                || tr("support_snapshot.unknown_panel", &[]),
                |panel| panel.name.clone(),
            );
        let text = build_service_text(service, &panel_name, &display_user);
        current_row.push(InlineButton::inline(
            text,
            format!("service_info_admin:{}", service.code),
        ));
        if current_row.len() as i64 == row_size {
            service_buttons.push(std::mem::take(&mut current_row));
        }
    }
    if !current_row.is_empty() {
        service_buttons.push(current_row);
    }

    let mut navigation = Vec::new();
    if current_page > 1 {
        navigation.push(InlineButton::inline(
            tr("manage_user.prev_page_button", &[]),
            format!("PrevServiceAdmin:{current_page}:{user_id}"),
        ));
    }
    if current_page < num_pages {
        navigation.push(InlineButton::inline(
            tr("manage_user.next_page_button", &[]),
            format!("NextServiceAdmin:{current_page}:{user_id}"),
        ));
    }
    navigation.push(InlineButton::inline(
        "Back",
        format!("BackToUserManagement:{user_id}"),
    ));
    service_buttons.push(navigation);
    event
        .edit(tr("manage_user.services_title", &[("count", &total_services)]))
        .buttons(service_buttons)
        .send()
        .await?;
    Ok(())
}

pub fn admin_service_list_data(user_id: impl std::fmt::Display) -> String {
    format!("{ADMIN_SERVICE_LIST_PREFIX}:{user_id}")
}
