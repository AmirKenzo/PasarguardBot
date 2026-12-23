use std::sync::OnceLock;

use pgb_domain::models::Panels;
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_panel::PanelError;
use pgb_services::webapp::usernames::{UsernameLookupError, generate_username, panel_user_exists};
use regex::Regex;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::buy::{buy_cancel_button, buy_retry_username_button};
use crate::state::set_step;

pub const PANEL_USERNAME_CONFLICT_CODES: [u16; 3] = [409, 400, 422];

pub fn is_valid_username(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_]{1,30}[A-Za-z0-9]$").expect("valid regex"))
        .is_match(name)
}

pub async fn generate_unique_username(panel: &Panels) -> Result<String, UsernameLookupError> {
    let mut username = generate_username();
    for _ in 0..5 {
        if !panel_user_exists(panel, &username).await? {
            break;
        }
        username = generate_username();
    }
    Ok(username)
}

pub fn is_panel_username_conflict(err: &PanelError) -> bool {
    matches!(err, PanelError::Status(status) if PANEL_USERNAME_CONFLICT_CODES.contains(&status.status))
}

pub async fn handle_buy_username_conflict(event: &CallbackEvent, username: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let i18n = &ctx.app.i18n;
    let alert_default = default_bot_text(i18n, "buy_username_conflict_alert", None).unwrap_or_default();
    let alert = get_bot_text(db, "buy_username_conflict_alert", &alert_default, None).await;
    let message_default = default_bot_text(i18n, "buy_username_conflict_message", None).unwrap_or_default();
    let message = get_bot_text(db, "buy_username_conflict_message", &message_default, None).await;
    event.answer_alert(alert.replace("{username}", username)).await?;
    event
        .edit(message.replace("{username}", username))
        .buttons(vec![
            vec![buy_retry_username_button(ctx).await],
            vec![buy_cancel_button(ctx, "DataCancel").await],
        ])
        .link_preview(false)
        .await?;
    set_step(ctx, event.sender_id(), "enter_username").await;
    Ok(())
}
