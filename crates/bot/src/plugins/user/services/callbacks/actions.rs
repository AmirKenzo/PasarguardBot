use crate::keyboards::registry::static_text;
use crate::shared::utils::pytext::percent_encode;
use pgb_core::i18n::tr;
use pgb_services::LogText;
use std::sync::Arc;

use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::services;
use pgb_panel::models::{ProxyTable, UserModify, UserResponse};
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::{
    build_tunnel_subscription_url, format_subscription_links_for_message, panel_client, require_panel_userid,
};
use pgb_services::billing::user_state::{get_step, set_data, set_step};
use pgb_services::subscriptions::links::resolve_subscription_display_urls;
use pgb_telegram::FileSource;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::shared::guards::callback_guards::notify_session_expired;

use super::super::helpers::{
    alert, back_to_service, build_service_info_message_text, date_stamps, deny_unless_owner_or_admin,
    edit_service_view, find_panel, find_service, find_settings, is_owner, log_other, parse_code,
};

const QR_API_PREFIX: &str = "https://api.qrserver.com/v1/create-qr-code/?size=450x450&data=";
const LINKS_INLINE_LIMIT: usize = 4000;

async fn expired(event: &CallbackEvent) -> HandlerResult {
    notify_session_expired(event).await?;
    Ok(())
}

fn code_from(data: &str, prefix: &str) -> String {
    data.strip_prefix(prefix).unwrap_or_default().to_string()
}

fn absolute_url(base: &str, url: &str) -> String {
    if url.starts_with("http") {
        url.to_string()
    } else {
        format!("{base}{url}")
    }
}

async fn fetch_panel_user(panel: &Panels, service: &Service) -> anyhow::Result<UserResponse> {
    let user_id = require_panel_userid(service)?;
    Ok(panel_client(panel).get_user_by_id(user_id).await?)
}

fn is_not_found(err: &anyhow::Error) -> bool {
    err.downcast_ref::<pgb_panel::PanelError>()
        .and_then(|e| e.status())
        == Some(404)
}

pub async fn show_service_info(ctx: &Ctx, event: &CallbackEvent, code: &str) -> HandlerResult {
    let sender = event.sender_id();
    let Some(service) = find_service(ctx, parse_code(code).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("services.panel_missing")).await?;
        return Ok(());
    };
    if !is_owner(&service, sender) && !event.bot().is_admin(sender) {
        alert(event, static_text("services.not_your_config")).await?;
        return Ok(());
    }

    let user = match fetch_panel_user(&panel, &service).await {
        Ok(user) => user,
        Err(err) => {
            if is_not_found(&err) {
                event.edit(static_text("services.user_missing")).send().await?;
            } else {
                tracing::error!("service info fetch failed code={}: {err:#}", service.code);
                event.edit(static_text("services.user_failed")).send().await?;
            }
            return Ok(());
        }
    };

    let (text, primary_subscription_url) =
        build_service_info_message_text(ctx, &service, &panel, &user).await;
    set_step(ctx, sender, &format!("ToService:{}", service.code)).await;
    let settings = find_settings(ctx).await;
    let rows = crate::keyboards::services::create_inline_service_buttons(
        ctx,
        &service,
        &panel,
        settings.as_deref(),
        crate::keyboards::services::ServiceButtonsOptions {
            admin: false,
            link: Some(&primary_subscription_url),
            status: Some(user.status.as_str()),
        },
    )
    .await?;
    let qr_url = format!("{QR_API_PREFIX}{}", percent_encode(&primary_subscription_url));
    edit_service_view(ctx, event, &text, rows, Some(&qr_url)).await
}

pub async fn send_single_links(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let code = code_from(data, "get_single_links:");
    let outcome = async {
        let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
            alert(event, static_text("services.not_found")).await?;
            return anyhow::Ok(());
        };
        let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
            alert(event, static_text("shop.panel_not_found")).await?;
            return anyhow::Ok(());
        };
        event
            .answer_text(static_text("services.loading_links"))
            .send()
            .await?;
        let links =
            pgb_services::billing::panel_tools::fetch_menu_config_links(&panel, service.panel_userid).await;
        if links.is_empty() {
            event.respond(static_text("services.no_links")).send().await?;
            return anyhow::Ok(());
        }
        let total = links.len();
        let links_text = links.join("\n");
        if links_text.len() < LINKS_INLINE_LIMIT {
            event
                .respond(tr("services.links", &[("count", &total), ("links", &links_text)]))
                .send()
                .await?;
        } else {
            send_links_file(
                event,
                &format!("{code}_links.txt"),
                &links_text,
                &tr("services.links_file", &[("count", &total)]),
            )
            .await?;
        }
        anyhow::Ok(())
    };
    if let Err(err) = outcome.await {
        tracing::error!("single links failed code={code}: {err:#}");
        event.respond(static_text("services.links_failed")).send().await?;
    }
    Ok(())
}

pub async fn send_xhttp_links(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let code = code_from(data, "get_xhttp_links:");
    let outcome = async {
        let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
            alert(event, static_text("services.not_found")).await?;
            return anyhow::Ok(());
        };
        let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
            alert(event, static_text("shop.panel_not_found")).await?;
            return anyhow::Ok(());
        };
        event
            .answer_text(static_text("services.loading_xhttp"))
            .send()
            .await?;
        let xhttp: Vec<String> = fetch_xhttp_candidates(&panel, &service)
            .await?
            .into_iter()
            .filter(|link| link.contains("type=xhttp"))
            .collect();
        if xhttp.is_empty() {
            event.respond(static_text("services.no_xhttp")).send().await?;
            return anyhow::Ok(());
        }
        let total = xhttp.len();
        let links_text = xhttp.join("\n");
        if links_text.len() < LINKS_INLINE_LIMIT {
            event
                .respond(tr(
                    "services.xhttp_links",
                    &[("count", &total), ("links", &links_text)],
                ))
                .send()
                .await?;
        } else {
            send_links_file(
                event,
                &format!("{code}_xhttp_links.txt"),
                &links_text,
                &tr("services.xhttp_file", &[("count", &total)]),
            )
            .await?;
        }
        anyhow::Ok(())
    };
    if let Err(err) = outcome.await {
        tracing::error!("xhttp links failed code={code}: {err:#}");
        event.respond(static_text("services.xhttp_failed")).send().await?;
    }
    Ok(())
}

async fn fetch_xhttp_candidates(panel: &Panels, service: &Service) -> anyhow::Result<Vec<String>> {
    let user = fetch_panel_user(panel, service).await?;
    let from_extra = user
        .extra
        .0
        .get("links")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect::<Vec<String>>()
        });
    match from_extra {
        Some(links) => Ok(links),
        None => Ok(
            pgb_services::billing::panel_tools::fetch_user_config_links(panel, service.panel_userid).await,
        ),
    }
}

async fn send_links_file(
    event: &CallbackEvent,
    name: &str,
    content: &str,
    caption: &str,
) -> anyhow::Result<()> {
    let data = Arc::new(content.as_bytes().to_vec());
    event
        .respond(caption)
        .file(FileSource::Bytes {
            name: Some(name.to_string()),
            data,
        })
        .send()
        .await?;
    Ok(())
}

fn back_row(data: String) -> InlineRows {
    vec![vec![InlineButton::inline(static_text("common.back_plain"), data)]]
}

pub async fn request_delete(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let code = data.split(':').nth(1).unwrap_or_default().to_string();
    let back = back_to_service(ctx, sender, &code).await;
    let rows: InlineRows = vec![
        vec![InlineButton::inline(
            static_text("services.yes_button"),
            format!("ConfirmDelete:{code}"),
        )],
        vec![InlineButton::inline(static_text("common.back"), back)],
    ];
    event
        .edit(static_text("services.delete_confirm"))
        .buttons(rows)
        .send()
        .await?;
    set_step(ctx, sender, &format!("DeleteConfirm:{code}")).await;
    Ok(())
}

pub async fn confirm_delete(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let step = get_step(ctx, sender).await.unwrap_or_default();
    if !step.starts_with("DeleteConfirm:") {
        return expired(event).await;
    }
    let code = data.split(':').nth(1).unwrap_or_default().to_string();
    let db = &ctx.app.db;
    let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
        alert(event, static_text("services.service_missing")).await?;
        return Ok(());
    };
    let back_to_list = back_row("BackToServiceList".to_string());
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        services::delete_service(db, service.code).await;
        event
            .edit(static_text("services.deleted_from_db"))
            .buttons(back_to_list)
            .send()
            .await?;
        log_other(
            ctx,
            LogText::t(
                "admin_logs.config_removed_from_db",
                &[("name", &service.username), ("user_id", &sender)],
            ),
        )
        .await;
        set_step(ctx, sender, "ToService").await;
        return Ok(());
    };

    let user_info = fetch_panel_user(&panel, &service).await?;
    if !matches!(user_info.status.as_str(), "disabled" | "expired" | "limited") {
        let back = back_to_service(ctx, sender, &code).await;
        event
            .edit(static_text("services.still_active"))
            .buttons(back_row(back))
            .send()
            .await?;
        set_step(ctx, sender, &format!("ToService:{code}")).await;
        return Ok(());
    }

    pgb_services::billing::panel_tools::panel_client(&panel)
        .remove_user_by_id(require_panel_userid(&service)?)
        .await?;
    services::delete_service(db, service.code).await;
    event
        .edit(static_text("services.deleted"))
        .buttons(back_to_list)
        .send()
        .await?;
    log_other(
        ctx,
        LogText::t(
            "admin_logs.config_deleted",
            &[("name", &service.username), ("user_id", &sender)],
        ),
    )
    .await;
    set_step(ctx, sender, "ToService").await;
    Ok(())
}

fn panel_and_service(data: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    Some((parts[1].to_string(), parts[2].to_string()))
}

pub async fn change_link(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let Some((_, service_code)) = panel_and_service(data) else {
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&service_code).unwrap_or(-1)).await else {
        return Ok(());
    };
    if deny_unless_owner_or_admin(event, &service).await? {
        return Ok(());
    }
    // The button may be older than a move to another panel.
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        return Ok(());
    };
    let revoke = panel_client(&panel)
        .modify_user_by_id(
            require_panel_userid(&service)?,
            &UserModify {
                proxy_settings: Some(ProxyTable::default()),
                ..UserModify::default()
            },
        )
        .await?;

    let back = back_to_service(ctx, sender, &service_code).await;
    event
        .edit(static_text("services.link_changed"))
        .buttons(back_row(back))
        .send()
        .await?;
    set_step(ctx, sender, "LinkChanged").await;
    event
        .answer()
        .message(static_text("services.link_changed_toast"))
        .send()
        .await?;

    let log_url = absolute_url(&panel.base_url, &revoke.subscription_url.unwrap_or_default());
    log_other(
        ctx,
        LogText::t(
            "admin_logs.link_changed",
            &[
                ("user_id", &sender),
                ("date", &date_stamps().0),
                ("jalali_date", &date_stamps().1),
                ("panel_code", &panel.code),
                ("code", &service_code),
                ("link", &log_url),
            ],
        ),
    )
    .await;
    Ok(())
}

pub async fn change_sub(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let Some((_, service_code)) = panel_and_service(data) else {
        return Ok(());
    };
    let Some(service) = find_service(ctx, parse_code(&service_code).unwrap_or(-1)).await else {
        return Ok(());
    };
    if deny_unless_owner_or_admin(event, &service).await? {
        return Ok(());
    }
    // The button may be older than a move to another panel.
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        return Ok(());
    };
    let revoke = panel_client(&panel)
        .revoke_user_subscription_by_username(&service.username)
        .await?;
    let subscription_url = absolute_url(
        &panel.base_url,
        &revoke.subscription_url.clone().unwrap_or_default(),
    );
    let (links_text, _) = format_subscription_links_for_message(
        &panel,
        &subscription_url,
        static_text("services.new_link"),
        static_text("services.new_tunnel_link"),
    );
    let back = back_to_service(ctx, sender, &service_code).await;
    event
        .edit(tr("services.subscription_changed", &[("links", &links_text)]))
        .buttons(back_row(back))
        .send()
        .await?;
    set_step(ctx, sender, "LinkSubChanged").await;
    event
        .answer()
        .message(static_text("services.subscription_changed_toast"))
        .send()
        .await?;

    let log_url = absolute_url(&panel.base_url, &subscription_url);
    log_other(
        ctx,
        LogText::t(
            "admin_logs.subscription_changed",
            &[
                ("user_id", &sender),
                ("date", &date_stamps().0),
                ("jalali_date", &date_stamps().1),
                ("panel_code", &panel.code),
                ("code", &service_code),
                ("link", &log_url),
            ],
        ),
    )
    .await;
    Ok(())
}

pub async fn send_qr_code(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let code = code_from(data, "getQrcode:");
    let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
        return Ok(());
    };
    if deny_unless_owner_or_admin(event, &service).await? {
        return Ok(());
    }
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        return Ok(());
    };
    let user = fetch_panel_user(&panel, &service).await?;
    let subscription_url = absolute_url(
        &panel.base_url,
        user.subscription_url.as_deref().unwrap_or_default(),
    );
    let tunnel = build_tunnel_subscription_url(&subscription_url, panel.tunnel_url.as_deref());
    let (_, _, primary) = resolve_subscription_display_urls(&panel, &subscription_url, tunnel.as_deref());
    let png = pgb_services::billing::media::create_qr_code(&primary)?;
    event
        .respond(tr("services.qr_caption", &[("link", &primary)]))
        .file(FileSource::Bytes {
            name: Some(format!("{code}.png")),
            data: Arc::new(png),
        })
        .send()
        .await?;
    Ok(())
}

pub async fn request_transfer(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let sender = event.sender_id();
    let code = code_from(data, "TransferConfig:");
    let Some(service) = find_service(ctx, parse_code(&code).unwrap_or(-1)).await else {
        return Ok(());
    };
    if deny_unless_owner_or_admin(event, &service).await? {
        return Ok(());
    }
    let back = back_to_service(ctx, sender, &code).await;
    event
        .edit(tr("services.transfer_prompt", &[("code", &code)]))
        .buttons(back_row_with_label(static_text("services.return_button"), back))
        .send()
        .await?;
    set_step(ctx, sender, "whating_send_TransferConfig").await;
    set_data(ctx, sender, "TransferConfig", code.as_str()).await;
    Ok(())
}

fn back_row_with_label(label: &str, data: String) -> InlineRows {
    vec![vec![InlineButton::inline(label, data)]]
}
