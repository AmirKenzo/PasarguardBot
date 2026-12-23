use std::collections::HashMap;

use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::consts::bot_reseller::{
    GRANT_APPROVED, GRANT_PENDING, RESELLER_FROZEN, RESELLER_SUSPENDED,
};
use pgb_domain::repo::bot_reseller as repo;
use pgb_services::Ctx;
use pgb_services::bot_reseller::core::min_start_balance;
use pgb_services::bot_reseller::requests::{already_pending_message, request_service, sale_open};
use pgb_services::bot_reseller::users::{ResellerError, load_context};

use crate::framework::{AnyEvent, CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::reseller as rs;
use crate::plugins::PluginContext;
use crate::plugins::user::reseller::helpers::{
    Rows, fmt_commas, open_panel_row, reseller_flow_edit, reseller_text, to_button,
};

fn fmt_commas_i64(value: i64) -> String {
    fmt_commas(value)
}

pub const CB_SERVICES: &str = "BotReseller_services";
pub const CB_SERVICE: &str = "BotReseller_service:";
pub const CB_REQUEST: &str = "BotReseller_request:";
pub const CB_HOME: &str = "BotReseller_home";

pub async fn entry_rows(ctx: &Ctx) -> Rows {
    if !sale_open(ctx).await {
        return Vec::new();
    }
    vec![vec![to_button(rs::brs_entry_button(ctx, CB_SERVICES).await)]]
}

pub async fn my_rows(ctx: &Ctx, user_id: i64) -> Rows {
    if !repo::has_approved_grant(&ctx.app.db, user_id)
        .await
        .unwrap_or(false)
    {
        return Vec::new();
    }
    let reseller = repo::get_reseller_by_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten();
    let suffix = match reseller.as_ref().map(|r| r.status.as_str()) {
        Some(RESELLER_FROZEN) => " · ⛔️",
        Some(RESELLER_SUSPENDED) => " · ⏸",
        _ => "",
    };
    vec![vec![to_button(
        rs::brs_my_entry_button(ctx, CB_HOME, suffix).await,
    )]]
}

async fn grant_status(ctx: &Ctx, user_id: i64) -> HashMap<i64, String> {
    let Ok(Some(reseller)) = repo::get_reseller_by_user(&ctx.app.db, user_id).await else {
        return HashMap::new();
    };
    repo::list_grants(&ctx.app.db, Some(reseller.id), None, None)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|grant| (grant.service_id, grant.status))
        .collect()
}

async fn bot_text(ctx: &Ctx, key: &str, user_id: i64, values: &[(&str, String)]) -> String {
    reseller_text(ctx, key, Some(user_id), values).await
}

async fn show_services(event: &CallbackEvent, ctx: &Ctx) -> HandlerResult {
    let user_id = event.sender_id();
    let services = repo::list_services(&ctx.app.db, None, true)
        .await
        .unwrap_or_default();
    if services.is_empty() {
        event
            .answer_alert(reseller_text(ctx, "bot_reseller_no_services", Some(user_id), &[]).await)
            .await?;
        return Ok(());
    }
    let statuses = grant_status(ctx, user_id).await;
    let mut rows: Rows = Vec::new();
    for service in &services {
        let label = match statuses.get(&service.id).map(String::as_str) {
            Some(GRANT_APPROVED) => format!("✅ {}", service.name),
            Some(GRANT_PENDING) => format!("⏳ {}", service.name),
            _ => format!(
                "📦 {} · {} / GB",
                service.name,
                fmt_commas_i64(service.price_per_gb)
            ),
        };
        rows.push(vec![to_button(rs::brs_plain_button(
            &label,
            &format!("{CB_SERVICE}{}", service.id),
        ))]);
    }
    rows.push(vec![to_button(
        rs::brs_back_button(ctx, "ResellerBuy_back_panels").await,
    )]);
    let text = bot_text(ctx, "bot_reseller_intro", user_id, &[]).await;
    reseller_flow_edit(&AnyEvent::Callback(event.clone()), &text, rows).await
}

fn limit_text(value: f64) -> String {
    if value != 0.0 {
        format!("{value}")
    } else {
        "∞".to_string()
    }
}

async fn show_service(event: &CallbackEvent, ctx: &Ctx, service_id: i64) -> HandlerResult {
    let user_id = event.sender_id();
    let service = repo::get_service(&ctx.app.db, service_id).await.ok().flatten();
    let Some(service) = service.filter(|s| s.sale_enabled) else {
        event
            .answer_alert(reseller_text(ctx, "bot_reseller_no_services", Some(user_id), &[]).await)
            .await?;
        return Ok(());
    };
    let status = grant_status(ctx, user_id).await.remove(&service.id);
    let mut text = bot_text(
        ctx,
        "bot_reseller_service_detail",
        user_id,
        &[
            ("service", service.name.clone()),
            ("price", fmt_commas_i64(service.price_per_gb)),
            ("max_users", limit_text(service.max_users as f64)),
            ("max_gb", limit_text(service.max_user_gb)),
            ("max_days", limit_text(service.max_user_days as f64)),
            ("description", service.description.clone().unwrap_or_default()),
        ],
    )
    .await;
    let minimum = min_start_balance(ctx).await;
    if minimum > 0 {
        let rule = bot_text(
            ctx,
            "bot_reseller_min_start",
            user_id,
            &[("amount", fmt_commas_i64(minimum))],
        )
        .await;
        text = format!("{text}\n\n{rule}");
    }
    let mut rows: Rows = Vec::new();
    match status.as_deref() {
        Some(GRANT_APPROVED) => {
            rows.extend(open_panel_row(ctx).await.unwrap_or_default());
        }
        Some(GRANT_PENDING) => {
            event.answer_text(already_pending_message()).await?;
        }
        _ => {
            rows.push(vec![to_button(
                rs::brs_request_button(ctx, &format!("{CB_REQUEST}{}", service.id)).await,
            )]);
        }
    }
    rows.push(vec![to_button(rs::brs_back_button(ctx, CB_SERVICES).await)]);
    reseller_flow_edit(&AnyEvent::Callback(event.clone()), &text, rows).await
}

async fn request(event: &CallbackEvent, ctx: &Ctx, service_id: i64) -> HandlerResult {
    let user_id = event.sender_id();
    match request_service(ctx, user_id, service_id).await {
        Ok(grant) => {
            let service = repo::get_service(&ctx.app.db, grant.service_id)
                .await
                .ok()
                .flatten();
            let name = service.map(|s| s.name).unwrap_or_else(|| "-".into());
            let text = bot_text(ctx, "bot_reseller_request_sent", user_id, &[("service", name)]).await;
            reseller_flow_edit(
                &AnyEvent::Callback(event.clone()),
                &text,
                vec![vec![to_button(rs::brs_back_button(ctx, CB_SERVICES).await)]],
            )
            .await
        }
        Err(ResellerError::Refused(message)) => {
            event.answer_alert(message).await?;
            Ok(())
        }
        Err(ResellerError::Internal(err)) => Err(err),
    }
}

async fn show_home(event: &CallbackEvent, ctx: &Ctx) -> HandlerResult {
    let user_id = event.sender_id();
    let context = match load_context(ctx, user_id, true).await {
        Ok(context) => context,
        Err(ResellerError::Refused(message)) => {
            event.answer_alert(message).await?;
            return Ok(());
        }
        Err(ResellerError::Internal(err)) => return Err(err),
    };
    let db = &ctx.app.db;
    let balance = repo::balances(db, &[user_id])
        .await
        .ok()
        .and_then(|map| map.get(&user_id).copied())
        .unwrap_or(0);
    let counts = repo::count_users(db, context.reseller.id)
        .await
        .unwrap_or_default();
    let since = chrono::Utc::now().timestamp() - 86_400;
    let (used, spent) = repo::usage_totals(db, since, Some(context.reseller.id))
        .await
        .ok()
        .and_then(|map| map.get(&context.reseller.id).copied())
        .unwrap_or((0, 0.0));
    let services = context
        .approved()
        .iter()
        .map(|grant| {
            let name = context
                .services
                .get(&grant.service_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            format!("{name} ({})", counts.get(&grant.service_id).copied().unwrap_or(0))
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let status = match context.reseller.status.as_str() {
        RESELLER_FROZEN => "⛔️",
        RESELLER_SUSPENDED => "⏸",
        _ => "✅",
    };
    let text = bot_text(
        ctx,
        "bot_reseller_home",
        user_id,
        &[
            ("balance", fmt_commas_i64(balance)),
            (
                "services",
                if services.is_empty() { "-".into() } else { services },
            ),
            ("users", counts.values().sum::<i64>().to_string()),
            (
                "today",
                format!(
                    "{} · {}",
                    format_size(Some(PyNum::Int(used)), 0),
                    fmt_commas_i64(spent.round() as i64)
                ),
            ),
            ("status", status.to_string()),
        ],
    )
    .await;
    let mut rows: Rows = open_panel_row(ctx).await.unwrap_or_default();
    rows.push(vec![to_button(rs::brs_back_list_button(ctx).await)]);
    event.edit(text).buttons(rows).await?;
    Ok(())
}

async fn bot_reseller_callback(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = event.data_str();

    if data == CB_HOME {
        return show_home(&event, ctx).await;
    }

    if !sale_open(ctx).await {
        event
            .answer_alert(reseller_text(ctx, "bot_reseller_no_services", Some(user_id), &[]).await)
            .await?;
        return Ok(());
    }
    if data == CB_SERVICES {
        show_services(&event, ctx).await?;
    } else if let Some(raw) = data.strip_prefix(CB_SERVICE) {
        show_service(&event, ctx, raw.parse()?).await?;
    } else if let Some(raw) = data.strip_prefix(CB_REQUEST) {
        request(&event, ctx, raw.parse()?).await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().pattern(r"^BotReseller_"),
        bot_reseller_callback,
    )?;
    Ok(())
}
