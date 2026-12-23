use pgb_core::i18n::tr;
use pgb_domain::format::{DateInput, relative_time};
use pgb_domain::models::Panels;
use pgb_services::billing::panel_tools::panel_webhook_notifications_enabled;
use pgb_services::panels::webhooks::{last_event, webhook_url};

use super::service::ignore_not_modified;
use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::{InlineButton, InlineRows};

pub async fn show_webhook_setup(event: &CallbackEvent, panel: &Panels) -> HandlerResult {
    let code = panel.code;
    let enabled = panel_webhook_notifications_enabled(panel);
    let url = webhook_url(&event.ctx().app.config.webapp_url, panel);
    let mut rows: InlineRows = Vec::new();
    let text = match &url {
        Some(url) => {
            let last = match last_event(event.ctx(), code).await {
                Some(at) => relative_time(Some(DateInput::Timestamp(at as f64))),
                None => tr("panel_webhook.nothing_yet", &[]),
            };
            let status = if enabled {
                "panel_webhook.on"
            } else {
                "panel_webhook.off"
            };
            let events = panel
                .kind()
                .webhook_events()
                .iter()
                .map(|event| format!("• <code>{event}</code>"))
                .collect::<Vec<_>>()
                .join("\n");
            tr(
                "panel_webhook.setup",
                &[
                    ("status", &tr(status, &[])),
                    ("last", &last),
                    ("url", url),
                    ("events", &events),
                ],
            )
        }
        None => tr("panel_webhook.no_https", &[]),
    };
    if enabled || url.is_some() {
        let toggle = if enabled {
            "panel_webhook.turn_off"
        } else {
            "panel_webhook.turn_on"
        };
        rows.push(vec![
            InlineButton::inline(tr(toggle, &[]), format!("panel_webhook_notifications:{code}")),
            InlineButton::inline(
                tr("panel_webhook.refresh", &[]),
                format!("panel_webhook_setup:{code}"),
            ),
        ]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("panel_info:{code}"),
    )]);
    ignore_not_modified(event.edit(text).html().link_preview(false).buttons(rows).await)?;
    Ok(())
}
