use grammers_tl_types as tl;
use pgb_core::send_queue::ButtonStyle;
use pgb_telegram::InlineKeyboard;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineKind {
    Callback(Vec<u8>),
    Url(String),
    WebView(String),
    Copy(String),
    SwitchInline { query: String, same_peer: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineButton {
    pub text: String,
    pub kind: InlineKind,
    pub style: Option<ButtonStyle>,
}

pub type InlineRows = Vec<Vec<InlineButton>>;

impl InlineButton {
    pub fn inline(text: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            text: text.into(),
            kind: InlineKind::Callback(data.into()),
            style: Some(ButtonStyle::default()),
        }
    }

    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        let text = text.into();
        let mut url = url.into();
        if url.is_empty() {
            url = text.clone();
        }
        Self {
            text,
            kind: InlineKind::Url(url),
            style: Some(ButtonStyle::default()),
        }
    }

    pub fn callback_data(&self) -> Option<&[u8]> {
        match &self.kind {
            InlineKind::Callback(data) => Some(data),
            _ => None,
        }
    }

    pub fn to_tl(&self) -> tl::enums::KeyboardInlineButton {
        use tl::enums::InlineButtonType as T;
        use tl::types as t;
        let kind = match &self.kind {
            InlineKind::Callback(data) => T::Callback(t::InlineButtonTypeCallback {
                requires_password: false,
                data: data.clone(),
            }),
            InlineKind::Url(url) => T::Url(t::InlineButtonTypeUrl { url: url.clone() }),
            InlineKind::WebView(url) => T::WebView(t::InlineButtonTypeWebView { url: url.clone() }),
            InlineKind::Copy(copy_text) => T::Copy(t::InlineButtonTypeCopy {
                copy_text: copy_text.clone(),
            }),
            InlineKind::SwitchInline { query, same_peer } => {
                T::SwitchInline(t::InlineButtonTypeSwitchInline {
                    same_peer: *same_peer,
                    query: query.clone(),
                    peer_types: None,
                })
            }
        };
        tl::enums::KeyboardInlineButton::Button(tl::types::KeyboardInlineButton {
            style: self.style.as_ref().map(style_to_tl),
            text: self.text.clone(),
            r#type: kind,
        })
    }
}

pub fn style_to_tl(style: &ButtonStyle) -> tl::enums::KeyboardButtonStyle {
    tl::enums::KeyboardButtonStyle::Style(tl::types::KeyboardButtonStyle {
        bg_primary: style.bg_primary,
        bg_danger: style.bg_danger,
        bg_success: style.bg_success,
        icon: style.icon,
    })
}

pub fn to_inline_keyboard(rows: &[Vec<InlineButton>]) -> InlineKeyboard {
    InlineKeyboard(
        rows.iter()
            .map(|row| row.iter().map(InlineButton::to_tl).collect())
            .collect(),
    )
}

pub fn inline_markup(rows: &[Vec<InlineButton>]) -> tl::enums::ReplyMarkup {
    to_inline_keyboard(rows).to_reply_markup()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyKind {
    Text,
    RequestPhone,
    SimpleWebView(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReplyButton {
    pub text: String,
    pub kind: ReplyKind,
    pub style: Option<ButtonStyle>,
}

impl ReplyButton {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: ReplyKind::Text,
            style: Some(ButtonStyle::default()),
        }
    }

    pub fn request_phone(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: ReplyKind::RequestPhone,
            style: Some(ButtonStyle::default()),
        }
    }

    pub fn to_tl(&self) -> tl::enums::KeyboardButton {
        let kind = match &self.kind {
            ReplyKind::Text => tl::enums::ButtonType::Default,
            ReplyKind::RequestPhone => tl::enums::ButtonType::RequestPhone,
            ReplyKind::SimpleWebView(url) => {
                tl::enums::ButtonType::SimpleWebView(tl::types::ButtonTypeSimpleWebView { url: url.clone() })
            }
        };
        tl::enums::KeyboardButton::Button(tl::types::KeyboardButton {
            style: self.style.as_ref().map(style_to_tl),
            text: self.text.clone(),
            r#type: kind,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReplyKeyboard {
    pub rows: Vec<Vec<ReplyButton>>,
    pub resize: bool,
}

impl ReplyKeyboard {
    pub fn resized(rows: Vec<Vec<ReplyButton>>) -> Self {
        Self { rows, resize: true }
    }

    pub fn to_tl(&self) -> tl::enums::ReplyMarkup {
        tl::enums::ReplyMarkup::ReplyKeyboardMarkup(tl::types::ReplyKeyboardMarkup {
            resize: self.resize,
            single_use: false,
            selective: false,
            persistent: false,
            force_reply: false,
            rows: self
                .rows
                .iter()
                .map(|row| {
                    tl::enums::KeyboardButtonRow::Row(tl::types::KeyboardButtonRow {
                        buttons: row.iter().map(ReplyButton::to_tl).collect(),
                    })
                })
                .collect(),
            placeholder: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Markup {
    Inline(InlineRows),
    Reply(ReplyKeyboard),
}

impl Markup {
    pub fn to_tl(&self) -> tl::enums::ReplyMarkup {
        match self {
            Self::Inline(rows) => inline_markup(rows),
            Self::Reply(keyboard) => keyboard.to_tl(),
        }
    }
}

impl From<InlineRows> for Markup {
    fn from(rows: InlineRows) -> Self {
        Self::Inline(rows)
    }
}

impl From<ReplyKeyboard> for Markup {
    fn from(keyboard: ReplyKeyboard) -> Self {
        Self::Reply(keyboard)
    }
}
