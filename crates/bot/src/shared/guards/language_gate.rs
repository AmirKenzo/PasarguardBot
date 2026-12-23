use pgb_core::i18n::{I18n, languages};
use pgb_services::Ctx;
use pgb_services::billing::user_state::{delete_data, get_data, set_data};

use crate::framework::{EventCommon, MessageEvent};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::middlewares::channel_join::parse_start_param;

pub const LANGUAGE_PREFIX: &str = "lang.";
pub const LANGUAGE_MENU: &str = "lang.menu";
pub const LANGUAGE_BACK: &str = "user_setting.language_back";
const PENDING_MESSAGE: &str = "language_pending_message";
const LANGUAGES_PER_ROW: usize = 2;

pub fn language_rows() -> InlineRows {
    languages()
        .chunks(LANGUAGES_PER_ROW)
        .map(|row| {
            row.iter()
                .map(|language| {
                    let data = format!("{LANGUAGE_PREFIX}{}", language.code);
                    InlineButton::inline(language.label(), data)
                })
                .collect()
        })
        .collect()
}

fn prompt() -> String {
    let mut lines: Vec<&str> = Vec::new();
    for language in languages() {
        if let Some(line) = I18n::global().translation("language.choice_prompt", language.code)
            && !lines.contains(&line)
        {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// Asks for the language and remembers the message it interrupted, so its referral, gift or
/// purchase link still works afterwards.
pub async fn ask_language(event: &MessageEvent) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    // A plain /start pressed again must not replace the link the user came from.
    if parse_start_param(event.text()).is_some() || pending_message(ctx, user_id).await.is_none() {
        set_data(ctx, user_id, PENDING_MESSAGE, i64::from(event.id())).await;
    }
    event.respond(prompt()).buttons(language_rows()).await?;
    Ok(())
}

async fn pending_message(ctx: &Ctx, user_id: i64) -> Option<i32> {
    let value = get_data(ctx, user_id, PENDING_MESSAGE).await;
    let id = value.as_i64().or_else(|| value.as_str()?.parse().ok())?;
    i32::try_from(id).ok()
}

pub async fn take_pending_message(ctx: &Ctx, user_id: i64) -> Option<i32> {
    let id = pending_message(ctx, user_id).await;
    delete_data(ctx, user_id, PENDING_MESSAGE).await;
    id
}
