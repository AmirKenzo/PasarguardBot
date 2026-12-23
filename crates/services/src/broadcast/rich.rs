use std::sync::LazyLock;

use pgb_core::i18n::tr;
use pgb_telegram::format::rich::prepare_rich_markdown;
use pgb_telegram::{InlineKeyboard, RichMessage, TelegramClient, TgError};
use regex::{Captures, Regex};

static MARKDOWN_LINK_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(!?)\[([^\]]*)\]\(([^)]+)\)").ok());
static MEDIA_EMBED_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\([^)]+\)").ok());

const URL_INVALID: &str = "RICH_MESSAGE_URL_INVALID";

#[derive(Debug, thiserror::Error)]
pub enum RichSendError {
    #[error("{0}")]
    Rejected(String),
    #[error(transparent)]
    Telegram(#[from] TgError),
}

fn rich_message_user_error() -> String {
    tr("broadcast.rich_failed", &[])
}

fn strip_rich_media_embeds(markdown: &str) -> String {
    let (Some(embed), Some(target)) = (&*MEDIA_EMBED_RE, &*MARKDOWN_LINK_RE) else {
        return markdown.to_string();
    };
    embed
        .replace_all(markdown, |caps: &Captures| {
            let inner = &caps[0];
            match target.captures(inner) {
                None => String::new(),
                Some(link) if !link[2].is_empty() => link[2].to_string(),
                Some(link) => link[3].trim().to_string(),
            }
        })
        .into_owned()
}

fn is_url_error(err: &TgError) -> bool {
    err.to_string().contains(URL_INVALID) || err.rpc_name() == Some(URL_INVALID)
}

async fn send_markdown(
    client: &TelegramClient,
    chat: i64,
    markdown: &str,
    buttons: Option<&InlineKeyboard>,
    rtl: bool,
    noautolink: bool,
) -> Result<(), TgError> {
    client
        .send_rich(
            chat,
            &RichMessage {
                markdown: markdown.to_string(),
                rtl,
                noautolink,
                buttons: buttons.cloned(),
                reply_to: None,
            },
        )
        .await
        .map(|_| ())
}

pub async fn send_rich_message(
    client: &TelegramClient,
    chat: i64,
    markdown: &str,
    buttons: Option<&InlineKeyboard>,
    rtl: bool,
    noautolink: bool,
) -> Result<(), RichSendError> {
    let prepared = prepare_rich_markdown(markdown).map_err(TgError::from)?;
    let first = match send_markdown(client, chat, &prepared, buttons, rtl, noautolink).await {
        Ok(()) => return Ok(()),
        Err(err) if is_rpc(&err) && is_url_error(&err) => err,
        Err(err) => return Err(err.into()),
    };
    let without_media = strip_rich_media_embeds(&prepared);
    if without_media != prepared {
        match send_markdown(client, chat, &without_media, buttons, rtl, noautolink).await {
            Ok(()) => return Ok(()),
            Err(err) if is_rpc(&err) && is_url_error(&err) => {}
            Err(err) => return Err(err.into()),
        }
    }
    tracing::debug!("rich message rejected: {first}");
    Err(RichSendError::Rejected(rich_message_user_error()))
}

fn is_rpc(err: &TgError) -> bool {
    err.rpc_name().is_some()
}
