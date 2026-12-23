use pgb_core::i18n::tr;
use pgb_telegram::TgError;

use crate::framework::CallbackEvent;
use crate::keyboards::common::glass_inline_button;

pub const SESSION_RESTART_CALLBACK: &str = "SessionRestart";

pub async fn notify_session_expired(event: &CallbackEvent) -> Result<(), TgError> {
    let _ = event.answer().send().await;
    let buttons = || {
        vec![vec![glass_inline_button(
            &tr("session.restart_button", &[]),
            SESSION_RESTART_CALLBACK,
        )]]
    };
    if event
        .edit(tr("session.expired", &[]))
        .buttons(buttons())
        .await
        .is_ok()
    {
        return Ok(());
    }
    event
        .respond(tr("session.expired", &[]))
        .buttons(buttons())
        .await?;
    Ok(())
}
