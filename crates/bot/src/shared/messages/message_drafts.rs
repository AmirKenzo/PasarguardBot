use std::time::Duration;

use grammers_tl_types as tl;
use pgb_telegram::{ParseMode, TelegramClient};
use rand::Rng;

fn progressive_message_parts(message: &str, max_parts: usize) -> Vec<String> {
    let lines: Vec<&str> = message.lines().collect();
    if lines.len() <= 1 {
        return vec![message.to_string()];
    }
    let total = lines.len();
    let mut parts: Vec<String> = Vec::new();
    for index in 1..=max_parts {
        let end = pgb_domain::pyfmt::py_round(total as f64 * index as f64 / max_parts as f64).max(1) as usize;
        let part = pgb_domain::pyfmt::py_strip(&lines[..end.min(total)].join("\n")).to_string();
        if !part.is_empty() && parts.last() != Some(&part) {
            parts.push(part);
        }
    }
    if parts.last().map(String::as_str) != Some(message) {
        parts.push(message.to_string());
    }
    parts
}

fn text_with_entities(message: &str, parse_mode: Option<ParseMode>) -> tl::enums::TextWithEntities {
    let (text, entities) = match parse_mode {
        None => (message.to_string(), Vec::new()),
        Some(mode) => match mode.parse(message) {
            Ok((text, entities)) => (text, entities.iter().filter_map(|e| e.to_tl().ok()).collect()),
            Err(_) => (message.to_string(), Vec::new()),
        },
    };
    tl::enums::TextWithEntities::Entities(tl::types::TextWithEntities { text, entities })
}

pub async fn send_message_draft(
    client: &TelegramClient,
    chat_id: i64,
    message: &str,
    parse_mode: Option<ParseMode>,
    delay: Duration,
    max_parts: usize,
) -> bool {
    let draft_id = match rand::rng().random::<u64>() >> 1 {
        0 => 1,
        id => id as i64,
    };
    let peer = match client.resolve_peer(chat_id).await {
        Ok(peer) => peer,
        Err(err) => {
            tracing::debug!("Could not stream message draft: {err}");
            return false;
        }
    };
    for part in progressive_message_parts(message, max_parts) {
        let action =
            tl::enums::SendMessageAction::SendMessageTextDraftAction(tl::types::SendMessageTextDraftAction {
                can_stop: false,
                keep_on_stop: false,
                random_id: draft_id,
                text: text_with_entities(&part, parse_mode),
            });
        let request = tl::functions::messages::SetTyping {
            peer: peer.clone(),
            top_msg_id: None,
            action,
        };
        if let Err(err) = client.invoke(request).await {
            tracing::debug!("Could not stream message draft: {err}");
            return false;
        }
        tokio::time::sleep(delay).await;
    }
    true
}
