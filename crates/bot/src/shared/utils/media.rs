use pgb_telegram::{FileSource, TgError};

pub use pgb_services::billing::media::{
    TELEGRAM_CAPTION_LIMIT, TELEGRAM_MESSAGE_LIMIT, send_photo_and_text, split_telegram_text,
};

use crate::framework::{CallbackEvent, IntoMarkup, MessageEvent, SendBuilder};

pub trait Respond {
    fn respond_with(&self, text: &str) -> SendBuilder;
}

impl Respond for MessageEvent {
    fn respond_with(&self, text: &str) -> SendBuilder {
        self.respond(text)
    }
}

impl Respond for CallbackEvent {
    fn respond_with(&self, text: &str) -> SendBuilder {
        self.respond(text)
    }
}

pub async fn respond_with_photo_and_text<E: Respond>(
    event: &E,
    file: FileSource,
    text: &str,
    short_caption: &str,
    buttons: Option<impl IntoMarkup>,
) -> Result<(), TgError> {
    let respond = |message: &str| event.respond_with(message);
    let fits = text.chars().count() <= TELEGRAM_CAPTION_LIMIT;
    let mut first = respond(if fits { text } else { short_caption }).file(file);
    if let Some(buttons) = buttons {
        first = first.buttons(buttons);
    }
    first.await?;
    if fits {
        return Ok(());
    }
    for chunk in split_telegram_text(text, TELEGRAM_MESSAGE_LIMIT) {
        respond(&chunk).await?;
    }
    Ok(())
}
