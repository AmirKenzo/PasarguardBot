use grammers_tl_types as tl;
use pgb_telegram::{InlineKeyboard, ParseMode, TelegramClient, TgError};

pub type Message = tl::types::Message;

fn reply_markup(buttons: Option<&InlineKeyboard>) -> Option<tl::enums::ReplyMarkup> {
    buttons.map(InlineKeyboard::to_reply_markup)
}

fn input_channel(peer: &tl::enums::InputPeer) -> Option<tl::enums::InputChannel> {
    match peer {
        tl::enums::InputPeer::Channel(channel) => {
            Some(tl::enums::InputChannel::Channel(tl::types::InputChannel {
                channel_id: channel.channel_id,
                access_hash: channel.access_hash,
            }))
        }
        _ => None,
    }
}

fn messages_of(result: tl::enums::messages::Messages) -> Vec<tl::enums::Message> {
    match result {
        tl::enums::messages::Messages::Messages(m) => m.messages,
        tl::enums::messages::Messages::Slice(m) => m.messages,
        tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
        tl::enums::messages::Messages::NotModified(_) => Vec::new(),
    }
}

pub async fn get_messages(
    client: &TelegramClient,
    chat: i64,
    ids: &[i32],
) -> Result<Vec<Option<Message>>, TgError> {
    let peer = client.resolve_peer(chat).await?;
    let id: Vec<tl::enums::InputMessage> = ids
        .iter()
        .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
        .collect();
    let result = match input_channel(&peer) {
        Some(channel) => {
            client
                .invoke(tl::functions::channels::GetMessages { channel, id })
                .await?
        }
        None => client.invoke(tl::functions::messages::GetMessages { id }).await?,
    };
    let fetched = messages_of(result);
    Ok(ids
        .iter()
        .map(|&wanted| {
            fetched.iter().find_map(|message| match message {
                tl::enums::Message::Message(m) if m.id == wanted => Some(m.clone()),
                _ => None,
            })
        })
        .collect())
}

pub fn is_web_page(media: Option<&tl::enums::MessageMedia>) -> bool {
    matches!(media, Some(tl::enums::MessageMedia::WebPage(_)))
}

pub fn webpage_url(message: &Message) -> String {
    match &message.media {
        Some(tl::enums::MessageMedia::WebPage(page)) => match &page.webpage {
            tl::enums::WebPage::Page(page) => {
                if page.url.is_empty() {
                    page.display_url.clone()
                } else {
                    page.url.clone()
                }
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

pub fn input_media(media: &tl::enums::MessageMedia) -> Result<tl::enums::InputMedia, TgError> {
    use tl::enums::MessageMedia as M;
    match media {
        M::Photo(photo) => match &photo.photo {
            Some(tl::enums::Photo::Photo(p)) => {
                Ok(tl::enums::InputMedia::Photo(tl::types::InputMediaPhoto {
                    spoiler: photo.spoiler,
                    live_photo: false,
                    id: tl::enums::InputPhoto::Photo(tl::types::InputPhoto {
                        id: p.id,
                        access_hash: p.access_hash,
                        file_reference: p.file_reference.clone(),
                    }),
                    ttl_seconds: photo.ttl_seconds,
                    video: None,
                }))
            }
            _ => Err(TgError::Invalid("Cannot use an empty photo as file".into())),
        },
        M::Document(document) => match &document.document {
            Some(tl::enums::Document::Document(d)) => {
                Ok(tl::enums::InputMedia::Document(tl::types::InputMediaDocument {
                    spoiler: document.spoiler,
                    id: tl::enums::InputDocument::Document(tl::types::InputDocument {
                        id: d.id,
                        access_hash: d.access_hash,
                        file_reference: d.file_reference.clone(),
                    }),
                    video_cover: None,
                    video_timestamp: None,
                    ttl_seconds: document.ttl_seconds,
                    query: None,
                }))
            }
            _ => Err(TgError::Invalid("Cannot use an empty document as file".into())),
        },
        M::Geo(geo) => {
            let geo_point = match &geo.geo {
                tl::enums::GeoPoint::Point(point) => {
                    tl::enums::InputGeoPoint::Point(tl::types::InputGeoPoint {
                        lat: point.lat,
                        long: point.long,
                        accuracy_radius: point.accuracy_radius,
                    })
                }
                tl::enums::GeoPoint::Empty => tl::enums::InputGeoPoint::Empty,
            };
            Ok(tl::enums::InputMedia::GeoPoint(tl::types::InputMediaGeoPoint {
                geo_point,
            }))
        }
        M::Contact(contact) => Ok(tl::enums::InputMedia::Contact(tl::types::InputMediaContact {
            phone_number: contact.phone_number.clone(),
            first_name: contact.first_name.clone(),
            last_name: contact.last_name.clone(),
            vcard: contact.vcard.clone(),
        })),
        other => Err(TgError::Invalid(format!("Cannot use {other:?} as file"))),
    }
}

async fn entities_for(
    client: &TelegramClient,
    text: &str,
    entities: Option<Vec<tl::enums::MessageEntity>>,
) -> Result<(String, Vec<tl::enums::MessageEntity>), TgError> {
    match entities {
        Some(entities) => Ok((text.to_string(), entities)),
        None => client.prepare_text(text, ParseMode::CustomMarkdown).await,
    }
}

pub async fn send_text(
    client: &TelegramClient,
    chat: i64,
    text: &str,
    entities: Option<Vec<tl::enums::MessageEntity>>,
    buttons: Option<&InlineKeyboard>,
    link_preview: bool,
) -> Result<(), TgError> {
    let peer = client.resolve_peer(chat).await?;
    let (message, entities) = entities_for(client, text, entities).await?;
    if message.is_empty() {
        return Err(TgError::Invalid(
            "The message cannot be empty unless a file is provided".into(),
        ));
    }
    client
        .invoke(tl::functions::messages::SendMessage {
            no_webpage: !link_preview,
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            message,
            random_id: rand::random(),
            reply_markup: reply_markup(buttons),
            entities: Some(entities),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: None,
        })
        .await?;
    Ok(())
}

pub async fn send_media(
    client: &TelegramClient,
    chat: i64,
    media: tl::enums::InputMedia,
    caption: &str,
    entities: Option<Vec<tl::enums::MessageEntity>>,
    buttons: Option<&InlineKeyboard>,
) -> Result<(), TgError> {
    let peer = client.resolve_peer(chat).await?;
    let (message, entities) = entities_for(client, caption, entities).await?;
    client
        .invoke(tl::functions::messages::SendMedia {
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            media,
            message,
            random_id: rand::random(),
            reply_markup: reply_markup(buttons),
            entities: Some(entities),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        })
        .await?;
    Ok(())
}

pub async fn send_album(
    client: &TelegramClient,
    chat: i64,
    media: Vec<tl::enums::InputMedia>,
    caption: &str,
    entities: Option<Vec<tl::enums::MessageEntity>>,
) -> Result<(), TgError> {
    let peer = client.resolve_peer(chat).await?;
    let (first_caption, first_entities) = entities_for(client, caption, entities).await?;
    let mut first = Some((first_caption, first_entities));
    let multi_media = media
        .into_iter()
        .map(|media| {
            let (message, entities) = first.take().unwrap_or_default();
            tl::enums::InputSingleMedia::Media(tl::types::InputSingleMedia {
                media,
                random_id: rand::random(),
                message,
                entities: (!entities.is_empty()).then_some(entities),
            })
        })
        .collect();
    client
        .invoke(tl::functions::messages::SendMultiMedia {
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            multi_media,
            schedule_date: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
        })
        .await?;
    Ok(())
}

pub async fn forward(
    client: &TelegramClient,
    to_chat: i64,
    from_chat: i64,
    ids: &[i32],
    drop_author: bool,
) -> Result<(), TgError> {
    let to_peer = client.resolve_peer(to_chat).await?;
    let from_peer = client.resolve_peer(from_chat).await?;
    for chunk in ids.chunks(100) {
        client
            .invoke(tl::functions::messages::ForwardMessages {
                silent: false,
                background: false,
                with_my_score: false,
                drop_author,
                drop_media_captions: false,
                noforwards: false,
                allow_paid_floodskip: false,
                from_ephemeral: false,
                from_peer: from_peer.clone(),
                id: chunk.to_vec(),
                random_id: chunk.iter().map(|_| rand::random()).collect(),
                to_peer: to_peer.clone(),
                top_msg_id: None,
                reply_to: None,
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                video_timestamp: None,
                allow_paid_stars: None,
                suggested_post: None,
            })
            .await?;
    }
    Ok(())
}

pub async fn send_rich_input(
    client: &TelegramClient,
    chat: i64,
    rich: tl::enums::InputRichMessage,
) -> Result<(), TgError> {
    let peer = client.resolve_peer(chat).await?;
    client
        .invoke(tl::functions::messages::SendMessage {
            no_webpage: false,
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            message: String::new(),
            random_id: (rand::random::<u64>() >> 1) as i64,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: Some(rich),
        })
        .await?;
    Ok(())
}
