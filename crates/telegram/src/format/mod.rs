pub mod custom;
pub mod html;
mod html5_entities;
pub mod markdown;
pub mod pystr;
pub mod rich;

use grammers_tl_types as tl;

pub use pystr::FormatError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    pub offset: i64,
    pub length: i64,
    pub kind: EntityKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Pre { language: String },
    TextUrl { url: String },
    Url,
    Email,
    Blockquote { collapsed: bool },
    Spoiler,
    CustomEmoji { document_id: i64 },
    MentionName { user_id: i64 },
}

impl Entity {
    pub fn new(offset: i64, length: i64, kind: EntityKind) -> Self {
        Self { offset, length, kind }
    }

    pub fn to_tl(&self) -> Result<tl::enums::MessageEntity, FormatError> {
        let offset = i32::try_from(self.offset)
            .map_err(|_| FormatError("struct.error: entity offset out of range".into()))?;
        let length = i32::try_from(self.length)
            .map_err(|_| FormatError("struct.error: entity length out of range".into()))?;
        use tl::enums::MessageEntity as E;
        use tl::types as t;
        Ok(match &self.kind {
            EntityKind::Bold => E::Bold(t::MessageEntityBold { offset, length }),
            EntityKind::Italic => E::Italic(t::MessageEntityItalic { offset, length }),
            EntityKind::Underline => E::Underline(t::MessageEntityUnderline { offset, length }),
            EntityKind::Strike => E::Strike(t::MessageEntityStrike { offset, length }),
            EntityKind::Code => E::Code(t::MessageEntityCode { offset, length }),
            EntityKind::Pre { language } => E::Pre(t::MessageEntityPre {
                offset,
                length,
                language: language.clone(),
            }),
            EntityKind::TextUrl { url } => E::TextUrl(t::MessageEntityTextUrl {
                offset,
                length,
                url: url.clone(),
            }),
            EntityKind::Url => E::Url(t::MessageEntityUrl { offset, length }),
            EntityKind::Email => E::Email(t::MessageEntityEmail { offset, length }),
            EntityKind::Blockquote { collapsed } => E::Blockquote(t::MessageEntityBlockquote {
                collapsed: *collapsed,
                offset,
                length,
            }),
            EntityKind::Spoiler => E::Spoiler(t::MessageEntitySpoiler { offset, length }),
            EntityKind::CustomEmoji { document_id } => E::CustomEmoji(t::MessageEntityCustomEmoji {
                offset,
                length,
                document_id: *document_id,
            }),
            EntityKind::MentionName { user_id } => E::MentionName(t::MessageEntityMentionName {
                offset,
                length,
                user_id: *user_id,
            }),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseMode {
    Plain,
    CustomMarkdown,
    Markdown,
    Html,
}

impl ParseMode {
    pub fn from_name(name: &str) -> Result<Self, FormatError> {
        if name.is_empty() {
            return Ok(Self::Plain);
        }
        match name.to_lowercase().as_str() {
            "md" | "markdown" => Ok(Self::CustomMarkdown),
            "htm" | "html" => Ok(Self::Html),
            _ => Err(FormatError(format!("Unknown parse mode {name}"))),
        }
    }

    pub fn parse(self, text: &str) -> Result<(String, Vec<Entity>), FormatError> {
        match self {
            Self::Plain => Ok((text.to_string(), Vec::new())),
            Self::CustomMarkdown => custom::parse(text),
            Self::Markdown => markdown::parse(text),
            Self::Html => html::parse(text),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionTarget {
    UserId(i64),
    Name(String),
}

pub fn mention_target(url: &str) -> Option<Result<MentionTarget, FormatError>> {
    if url.starts_with('@') || url.starts_with('+') {
        return Some(Ok(MentionTarget::Name(url.to_string())));
    }
    let rest = url.strip_prefix("tg://user?id=")?;
    let digits: Vec<u32> = rest
        .chars()
        .map(u32::from)
        .take_while(|&c| pystr::decimal_value(c).is_some())
        .collect();
    if digits.is_empty() {
        return None;
    }
    Some(
        pystr::py_int(&digits)
            .map(MentionTarget::UserId)
            .ok_or_else(|| FormatError("ValueError: invalid user id".into())),
    )
}

pub fn parse_message_text(mode: ParseMode, message: &str) -> Result<(String, Vec<Entity>), FormatError> {
    if mode == ParseMode::Plain {
        return Ok((message.to_string(), Vec::new()));
    }
    let (text, mut entities) = mode.parse(message)?;
    if !message.is_empty() && text.is_empty() && entities.is_empty() {
        return Err(FormatError("ValueError: Failed to parse message".into()));
    }
    entities.retain(|e| e.length != 0);
    Ok((text, entities))
}

impl Entity {
    pub fn from_tl(entity: &tl::enums::MessageEntity) -> Option<Self> {
        use tl::enums::MessageEntity as E;
        let (offset, length, kind) = match entity {
            E::Bold(e) => (e.offset, e.length, EntityKind::Bold),
            E::Italic(e) => (e.offset, e.length, EntityKind::Italic),
            E::Underline(e) => (e.offset, e.length, EntityKind::Underline),
            E::Strike(e) => (e.offset, e.length, EntityKind::Strike),
            E::Code(e) => (e.offset, e.length, EntityKind::Code),
            E::Pre(e) => (
                e.offset,
                e.length,
                EntityKind::Pre {
                    language: e.language.clone(),
                },
            ),
            E::TextUrl(e) => (e.offset, e.length, EntityKind::TextUrl { url: e.url.clone() }),
            E::Url(e) => (e.offset, e.length, EntityKind::Url),
            E::Email(e) => (e.offset, e.length, EntityKind::Email),
            E::Blockquote(e) => (
                e.offset,
                e.length,
                EntityKind::Blockquote {
                    collapsed: e.collapsed,
                },
            ),
            E::Spoiler(e) => (e.offset, e.length, EntityKind::Spoiler),
            E::CustomEmoji(e) => (
                e.offset,
                e.length,
                EntityKind::CustomEmoji {
                    document_id: e.document_id,
                },
            ),
            E::MentionName(e) => (e.offset, e.length, EntityKind::MentionName { user_id: e.user_id }),
            _ => return None,
        };
        Some(Self::new(i64::from(offset), i64::from(length), kind))
    }
}

pub fn guess_extension(mime_type: &str) -> String {
    let known = match mime_type {
        "image/jpeg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/gif" => Some(".gif"),
        "image/webp" => Some(".webp"),
        "video/mp4" => Some(".mp4"),
        "audio/mpeg" => Some(".mp3"),
        "audio/ogg" => Some(".oga"),
        "application/zip" => Some(".zip"),
        "application/json" => Some(".json"),
        "application/pdf" => Some(".pdf"),
        "text/plain" => Some(".txt"),
        "application/x-tgsticker" => Some(".tgs"),
        _ => None,
    };
    if let Some(ext) = known {
        return ext.to_string();
    }
    mime_guess::get_mime_extensions_str(mime_type)
        .and_then(|exts| exts.first())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default()
}

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}
