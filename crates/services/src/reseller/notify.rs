use pgb_core::send_queue::Button;
use pgb_telegram::{ParseMode, TextMessage, TgError};

use crate::Ctx;

pub async fn send_markdown(
    ctx: &Ctx,
    chat: i64,
    text: &str,
    buttons: Option<Vec<Vec<Button>>>,
) -> anyhow::Result<()> {
    let mut message = TextMessage::new(text, ParseMode::from_name("markdown")?);
    if let Some(rows) = buttons {
        message.buttons = pgb_telegram::buttons::from_buttons(&rows)?;
    }
    ctx.tg.send_message(chat, &message).await?;
    Ok(())
}

pub async fn notify_user(ctx: &Ctx, telegram_id: i64, text: &str, context: &str) -> bool {
    match send_markdown(ctx, telegram_id, text, None).await {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!("{context} notify failed user={telegram_id}: {err}");
            matches!(
                err.downcast_ref::<TgError>(),
                Some(TgError::UserIsBlocked | TgError::InputUserDeactivated)
            )
        }
    }
}
