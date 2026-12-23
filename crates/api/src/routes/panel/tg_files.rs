use grammers_client::media::Downloadable;
use grammers_tl_types as tl;
use pgb_services::Ctx;

pub struct Source {
    pub location: tl::enums::InputFileLocation,
    pub dc_id: Option<i32>,
    pub size: Option<usize>,
}

impl Downloadable for Source {
    fn to_raw_input_location(&self) -> Option<tl::enums::InputFileLocation> {
        Some(self.location.clone())
    }

    fn size(&self) -> Option<usize> {
        self.size
    }

    fn dc_id(&self) -> Option<i32> {
        self.dc_id
    }
}

pub fn iter(ctx: &Ctx, source: &Source) -> grammers_client::client::DownloadIter {
    ctx.tg.raw().iter_download(source)
}

fn photo_size_bytes(size: &tl::enums::PhotoSize) -> Option<(i64, String)> {
    match size {
        tl::enums::PhotoSize::Size(size) => Some((i64::from(size.size), size.r#type.clone())),
        tl::enums::PhotoSize::PhotoCachedSize(size) => Some((size.bytes.len() as i64, size.r#type.clone())),
        tl::enums::PhotoSize::Progressive(size) => Some((
            size.sizes.iter().copied().max().map_or(0, i64::from),
            size.r#type.clone(),
        )),
        _ => None,
    }
}

pub fn media_source(media: &tl::enums::MessageMedia) -> Option<Source> {
    match media {
        tl::enums::MessageMedia::Photo(media) => match media.photo.as_ref()? {
            tl::enums::Photo::Photo(photo) => {
                let (size, kind) = photo
                    .sizes
                    .iter()
                    .filter_map(photo_size_bytes)
                    .max_by_key(|(size, _)| *size)?;
                Some(Source {
                    location: tl::enums::InputFileLocation::InputPhotoFileLocation(
                        tl::types::InputPhotoFileLocation {
                            id: photo.id,
                            access_hash: photo.access_hash,
                            file_reference: photo.file_reference.clone(),
                            thumb_size: kind,
                        },
                    ),
                    dc_id: Some(photo.dc_id),
                    size: usize::try_from(size).ok().filter(|size| *size > 0),
                })
            }
            tl::enums::Photo::Empty(_) => None,
        },
        tl::enums::MessageMedia::Document(media) => match media.document.as_ref()? {
            tl::enums::Document::Document(document) => Some(Source {
                location: tl::enums::InputFileLocation::InputDocumentFileLocation(
                    tl::types::InputDocumentFileLocation {
                        id: document.id,
                        access_hash: document.access_hash,
                        file_reference: document.file_reference.clone(),
                        thumb_size: String::new(),
                    },
                ),
                dc_id: Some(document.dc_id),
                size: usize::try_from(document.size).ok(),
            }),
            tl::enums::Document::Empty(_) => None,
        },
        _ => None,
    }
}

pub async fn message_media(
    ctx: &Ctx,
    chat_id: i64,
    message_id: i64,
) -> anyhow::Result<Option<tl::enums::MessageMedia>> {
    let Ok(id) = i32::try_from(message_id) else {
        return Ok(None);
    };
    let ids = vec![tl::enums::InputMessage::Id(tl::types::InputMessageId { id })];
    let result = match ctx.tg.resolve_peer(chat_id).await? {
        tl::enums::InputPeer::Channel(channel) => {
            ctx.tg
                .invoke(tl::functions::channels::GetMessages {
                    channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                        channel_id: channel.channel_id,
                        access_hash: channel.access_hash,
                    }),
                    id: ids,
                })
                .await?
        }
        _ => {
            ctx.tg
                .invoke(tl::functions::messages::GetMessages { id: ids })
                .await?
        }
    };
    let messages = match result {
        tl::enums::messages::Messages::Messages(m) => m.messages,
        tl::enums::messages::Messages::Slice(m) => m.messages,
        tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
        tl::enums::messages::Messages::NotModified(_) => Vec::new(),
    };
    Ok(messages.into_iter().find_map(|message| match message {
        tl::enums::Message::Message(message) => message.media,
        _ => None,
    }))
}
