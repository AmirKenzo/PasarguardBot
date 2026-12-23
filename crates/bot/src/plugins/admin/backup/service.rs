use pgb_core::i18n::tr;
use pgb_services::Ctx;
use pgb_services::backups::{channel_configured, interval_hours};

use super::states::{BACKUP_MENU, BACKUP_RUN_NOW, BACKUP_SET_INTERVAL};
use crate::keyboards::markup::{InlineButton, InlineRows};

fn menu_text(hours: i64, channel_configured: bool) -> String {
    let interval = if hours == 0 {
        tr("admin_backup.menu_auto_off", &[])
    } else {
        tr("admin_backup.menu_interval", &[("hours", &hours)])
    };
    let channel = if channel_configured {
        tr("admin_backup.menu_channel_set", &[])
    } else {
        tr("admin_backup.menu_channel_missing", &[])
    };
    tr(
        "admin_backup.menu",
        &[("interval", &interval), ("channel", &channel)],
    )
}

fn menu_buttons(hours: i64) -> InlineRows {
    let interval = if hours == 0 {
        tr("admin_backup.button_auto_off", &[])
    } else {
        tr("admin_backup.button_interval", &[("hours", &hours)])
    };
    vec![
        vec![InlineButton::inline(
            tr("admin_backup.run_now_button", &[]),
            BACKUP_RUN_NOW,
        )],
        vec![InlineButton::inline(
            tr("admin_backup.set_interval_button", &[("interval", &interval)]),
            BACKUP_SET_INTERVAL,
        )],
        vec![InlineButton::inline(
            tr("common.back_to_panel", &[]),
            "back_to_admin_panel",
        )],
    ]
}

pub fn back_to_menu() -> InlineRows {
    vec![vec![InlineButton::inline(tr("common.back", &[]), BACKUP_MENU)]]
}

pub async fn backup_menu(ctx: &Ctx, prefix: &str) -> anyhow::Result<(String, InlineRows)> {
    let hours = interval_hours(ctx).await;
    let text = menu_text(hours, channel_configured(ctx).await?);
    let text = if prefix.is_empty() {
        text
    } else {
        format!("{prefix}\n\n{text}")
    };
    Ok((text, menu_buttons(hours)))
}
