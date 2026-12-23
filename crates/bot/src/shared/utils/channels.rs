use pgb_core::i18n::tr;
use std::sync::OnceLock;
use std::time::Duration;

use grammers_tl_types as tl;
use pgb_services::Ctx;
use pgb_telegram::TgError;
use regex::Regex;
use serde_json::{Value, json};

pub use pgb_services::channel_gate::check_user_channels;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockChannel {
    pub id: i64,
    pub title: String,
    pub link: String,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

pub fn parse_telegram_message_link(link: &str) -> Option<(i64, i64)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let caps = regex(&RE, r"^https?://t\.me/c/(\d+)/(\d+)/(\d+)").captures(link.trim())?;
    let chat_id = format!("-100{}", &caps[1]).parse().ok()?;
    let topic_id = caps[2].parse().ok()?;
    Some((chat_id, topic_id))
}

fn extract_invite_hash(raw: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    regex(&RE, r"(?:https?://)?t\.me/(?:joinchat/|\+)([A-Za-z0-9_-]+)")
        .captures(raw.trim())
        .map(|caps| caps[1].to_string())
}

pub fn extract_tme_c_chat_id(raw: &str) -> Option<i64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let caps = regex(&RE, r"(?:https?://)?t\.me/c/(\d+)").captures(raw.trim())?;
    format!("-100{}", &caps[1]).parse().ok()
}

fn input_channel(peer: tl::enums::InputPeer) -> Option<tl::enums::InputChannel> {
    match peer {
        tl::enums::InputPeer::Channel(c) => Some(tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id: c.channel_id,
            access_hash: c.access_hash,
        })),
        _ => None,
    }
}

pub async fn check_bot_channel_access(ctx: &Ctx, channel_id: i64) -> (bool, Option<String>) {
    let result: Result<tl::enums::ChannelParticipant, TgError> = async {
        let me = ctx.tg.get_me().await?;
        let peer = ctx.tg.resolve_peer(channel_id).await?;
        let channel = input_channel(peer).ok_or_else(|| {
            TgError::Invalid(format!("Cannot cast {channel_id} to any kind of InputChannel."))
        })?;
        let participant = ctx.tg.resolve_peer(me.id).await?;
        let tl::enums::channels::ChannelParticipant::Participant(found) = ctx
            .tg
            .invoke(tl::functions::channels::GetParticipant { channel, participant })
            .await?;
        Ok(found.participant)
    }
    .await;
    match result {
        Ok(tl::enums::ChannelParticipant::Admin(_) | tl::enums::ChannelParticipant::Creator(_)) => {
            (true, None)
        }
        Ok(tl::enums::ChannelParticipant::Participant(_)) => (true, Some("warning_not_admin".into())),
        Ok(_) => (false, Some("not_member".into())),
        Err(err) if err.rpc_name() == Some("USER_NOT_PARTICIPANT") => (false, Some("not_member".into())),
        Err(err) => {
            tracing::error!("Error checking bot access to channel {channel_id}: {err}");
            (false, Some(format!("error: {}", err.kind())))
        }
    }
}

struct ChannelEntity {
    peer_id: i64,
    title: String,
    username: Option<String>,
}

fn channel_from_chat(chat: &tl::enums::Chat) -> Option<ChannelEntity> {
    match chat {
        tl::enums::Chat::Channel(channel) => Some(ChannelEntity {
            peer_id: -(1_000_000_000_000 + channel.id),
            title: channel.title.clone(),
            username: channel.username.clone(),
        }),
        _ => None,
    }
}

async fn entity_by_id(ctx: &Ctx, marked_id: i64) -> Result<Option<ChannelEntity>, TgError> {
    let peer = ctx.tg.resolve_peer(marked_id).await?;
    let Some(channel) = input_channel(peer) else {
        return Ok(None);
    };
    let chats = match ctx
        .tg
        .invoke(tl::functions::channels::GetChannels { id: vec![channel] })
        .await?
    {
        tl::enums::messages::Chats::Chats(chats) => chats.chats,
        tl::enums::messages::Chats::Slice(chats) => chats.chats,
    };
    Ok(chats.iter().find_map(channel_from_chat))
}

fn parse_username(raw: &str) -> (Option<String>, bool) {
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    static JOIN: OnceLock<Regex> = OnceLock::new();
    static VALID: OnceLock<Regex> = OnceLock::new();
    let mut username = raw.trim().to_string();
    let prefix = regex(
        &PREFIX,
        r"^(?:@|(?:https?://)?(?:www\.)?(?:telegram\.(?:me|dog)|t\.me)/(@|\+|joinchat/)?)",
    );
    let join = regex(&JOIN, r"^tg://(join)\?invite=");
    let matched = prefix
        .captures(&username)
        .or_else(|| join.captures(&username))
        .map(|caps| (caps.get(0).map_or(0, |m| m.end()), caps.get(1).is_some()));
    if let Some((end, is_invite)) = matched {
        let rest = username[end..].to_string();
        if is_invite {
            return (Some(rest), true);
        }
        username = rest.trim_end_matches('/').to_string();
    }
    let valid = regex(&VALID, r"(?i)^[a-z][a-z0-9_]{1,30}[a-z0-9]$");
    if valid.is_match(&username) && !username.contains("__") {
        (Some(username.to_lowercase()), false)
    } else {
        (None, false)
    }
}

async fn entity_by_reference(ctx: &Ctx, raw: &str) -> Result<Option<ChannelEntity>, TgError> {
    match parse_username(raw) {
        (Some(hash), true) => {
            match ctx
                .tg
                .invoke(tl::functions::messages::CheckChatInvite { hash })
                .await?
            {
                tl::enums::ChatInvite::Already(already) => Ok(channel_from_chat(&already.chat)),
                _ => Err(TgError::Invalid(format!(
                    "Cannot get entity from a channel (or group) that you are not part of. Join the group and retry: {raw}"
                ))),
            }
        }
        (Some(username), false) => {
            let tl::enums::contacts::ResolvedPeer::Peer(resolved) = ctx
                .tg
                .invoke(tl::functions::contacts::ResolveUsername {
                    username,
                    referer: None,
                })
                .await?;
            let tl::enums::Peer::Channel(peer) = resolved.peer else {
                return Ok(None);
            };
            Ok(resolved
                .chats
                .iter()
                .filter(|chat| matches!(chat, tl::enums::Chat::Channel(c) if c.id == peer.channel_id))
                .find_map(channel_from_chat))
        }
        (None, _) => Err(TgError::Invalid(format!(
            "Cannot find any entity corresponding to \"{raw}\""
        ))),
    }
}

fn private_link(channel_id: i64) -> String {
    format!("https://t.me/c/{}", channel_id.abs() - 1_000_000_000_000)
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

pub async fn resolve_lock_channel_from_input(ctx: &Ctx, raw: &str) -> (Option<LockChannel>, Option<String>) {
    let raw = raw.trim();
    if raw.chars().count() < 3 {
        return (None, Some("empty_input".into()));
    }
    let mut errors: Vec<String> = Vec::new();

    let cleaned = raw.trim_start_matches('-');
    if !cleaned.is_empty()
        && cleaned.chars().all(|c| c.is_ascii_digit())
        && let Ok(channel_id) = raw.parse::<i64>()
        && channel_id < 0
    {
        match entity_by_id(ctx, channel_id).await {
            Ok(Some(entity)) => {
                let title = entity.title.trim();
                let title = if title.is_empty() {
                    tr("channel_gate.channel_by_id", &[("id", &channel_id)])
                } else {
                    title.to_string()
                };
                let link = match entity.username.filter(|name| !name.is_empty()) {
                    Some(username) => format!("https://t.me/{username}"),
                    None => match botapi_create_invite_link(ctx, channel_id, "KK Lock").await {
                        (Some(link), _) => link,
                        (None, _) => private_link(channel_id),
                    },
                };
                return (
                    Some(LockChannel {
                        id: entity.peer_id,
                        title,
                        link,
                    }),
                    None,
                );
            }
            Ok(None) => {}
            Err(_) => {
                let title = tr("channel_gate.channel_by_id", &[("id", &channel_id)]);
                if let (Some(link), _) = botapi_create_invite_link(ctx, channel_id, "KK Lock").await {
                    return (
                        Some(LockChannel {
                            id: channel_id,
                            title,
                            link,
                        }),
                        Some("id_parsed_with_botapi_link".into()),
                    );
                }
                return (
                    Some(LockChannel {
                        id: channel_id,
                        title,
                        link: private_link(channel_id),
                    }),
                    Some("id_parsed_no_entity".into()),
                );
            }
        }
    }

    let raw = match raw.strip_prefix('@') {
        Some(name) => format!("https://t.me/{name}"),
        None => raw.to_string(),
    };

    let mut resolved: Option<Option<ChannelEntity>> = match entity_by_reference(ctx, &raw).await {
        Ok(entity) => Some(entity),
        Err(err) => {
            errors.push(format!(
                "get_entity failed: {}: {}",
                err.kind(),
                truncate(&err.to_string(), 180)
            ));
            None
        }
    };

    if resolved.is_none() && extract_invite_hash(&raw).is_some() {
        // Bots cannot list their dialogs, so an unresolved invite link cannot be checked.
        return (
            None,
            Some("bot_cannot_check_invite_link_use_id_or_ensure_bot_is_member".into()),
        );
    }

    if resolved.is_none()
        && let Some(chat_id) = extract_tme_c_chat_id(&raw)
    {
        match entity_by_id(ctx, chat_id).await {
            Ok(entity) => resolved = Some(entity),
            Err(_) => {
                return (
                    Some(LockChannel {
                        id: chat_id,
                        title: tr("admin_channel_lock.private_channel", &[]),
                        link: raw,
                    }),
                    Some("tme_c_parsed_no_entity".into()),
                );
            }
        }
    }

    let Some(Some(entity)) = resolved else {
        let err = if errors.is_empty() {
            "not_a_channel_or_unresolvable".to_string()
        } else {
            let start = errors.len().saturating_sub(3);
            errors[start..].join(" | ")
        };
        return (None, Some(err));
    };

    let title = entity.title.trim();
    let title = if title.is_empty() {
        entity.peer_id.to_string()
    } else {
        title.to_string()
    };
    let link = match entity.username.filter(|name| !name.is_empty()) {
        Some(username) => format!("https://t.me/{username}"),
        None => raw,
    };
    (
        Some(LockChannel {
            id: entity.peer_id,
            title,
            link,
        }),
        None,
    )
}

pub async fn botapi_create_invite_link(
    ctx: &Ctx,
    chat_id: i64,
    name: &str,
) -> (Option<String>, Option<String>) {
    let token = ctx.app.config.bot_token.expose();
    if token.is_empty() {
        return (None, Some("missing_bot_token".into()));
    }
    let url = format!("https://api.telegram.org/bot{token}/createChatInviteLink");
    let response: Result<Value, reqwest::Error> = async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?;
        client
            .post(url)
            .json(&json!({"chat_id": chat_id, "name": name}))
            .send()
            .await?
            .json::<Value>()
            .await
    }
    .await;
    let data = match response {
        Ok(data) => data,
        Err(err) => {
            // The request error can embed the URL, which carries the bot token.
            let kind = if err.is_timeout() {
                "TimeoutException"
            } else {
                "HTTPError"
            };
            let text = err.without_url().to_string();
            return (
                None,
                Some(format!("botapi_exception: {}: {}", kind, truncate(&text, 180))),
            );
        }
    };
    if !data.get("ok").is_some_and(|ok| ok.as_bool() == Some(true)) {
        let desc = match data.get("description") {
            Some(Value::String(text)) if !text.is_empty() => text.clone(),
            _ => data.to_string(),
        };
        return (None, Some(format!("botapi_error: {desc}")));
    }
    match data
        .get("result")
        .and_then(|result| result.get("invite_link"))
        .and_then(Value::as_str)
        .filter(|link| !link.is_empty())
    {
        Some(link) => (Some(link.to_string()), None),
        None => (None, Some("botapi_no_invite_link".into())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelEntityInfo {
    pub peer_id: i64,
    pub title: String,
    pub username: Option<String>,
}

pub async fn get_channel_entity(ctx: &Ctx, marked_id: i64) -> Result<Option<ChannelEntityInfo>, TgError> {
    Ok(entity_by_id(ctx, marked_id)
        .await?
        .map(|entity| ChannelEntityInfo {
            peer_id: entity.peer_id,
            title: entity.title,
            username: entity.username,
        }))
}
