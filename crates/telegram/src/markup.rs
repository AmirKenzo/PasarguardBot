use grammers_tl_types as tl;

use crate::buttons::{ButtonError, InlineKeyboard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleColor {
    Primary,
    Danger,
    Success,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub color: Option<StyleColor>,
    pub icon: Option<i64>,
}

impl Style {
    pub fn to_tl(self) -> tl::enums::KeyboardButtonStyle {
        tl::enums::KeyboardButtonStyle::Style(tl::types::KeyboardButtonStyle {
            bg_primary: self.color == Some(StyleColor::Primary),
            bg_danger: self.color == Some(StyleColor::Danger),
            bg_success: self.color == Some(StyleColor::Success),
            icon: self.icon,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ButtonKind {
    Inline(tl::enums::KeyboardInlineButton),
    Reply(tl::enums::KeyboardButton),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub kind: ButtonKind,
    pub resize: Option<bool>,
    pub single_use: Option<bool>,
    pub selective: Option<bool>,
    pub persistent: Option<bool>,
    pub placeholder: Option<String>,
}

impl Button {
    pub fn from_inline(button: tl::enums::KeyboardInlineButton) -> Self {
        Self::wrap(ButtonKind::Inline(button))
    }

    pub fn from_reply(button: tl::enums::KeyboardButton) -> Self {
        Self::wrap(ButtonKind::Reply(button))
    }

    fn wrap(kind: ButtonKind) -> Self {
        Self {
            kind,
            resize: None,
            single_use: None,
            selective: None,
            persistent: None,
            placeholder: None,
        }
    }

    fn inline_of(text: String, kind: tl::enums::InlineButtonType, style: Style) -> Self {
        Self::from_inline(tl::enums::KeyboardInlineButton::Button(
            tl::types::KeyboardInlineButton {
                style: Some(style.to_tl()),
                text,
                r#type: kind,
            },
        ))
    }

    fn reply_of(text: String, kind: tl::enums::ButtonType, style: Style) -> Self {
        Self::from_reply(tl::enums::KeyboardButton::Button(tl::types::KeyboardButton {
            style: Some(style.to_tl()),
            text,
            r#type: kind,
        }))
    }

    pub fn inline(text: impl Into<String>, data: impl Into<Vec<u8>>) -> Result<Self, ButtonError> {
        Self::inline_styled(text, data, Style::default())
    }

    pub fn inline_styled(
        text: impl Into<String>,
        data: impl Into<Vec<u8>>,
        style: Style,
    ) -> Result<Self, ButtonError> {
        let text = text.into();
        let mut data = data.into();
        if data.is_empty() {
            data = text.as_bytes().to_vec();
        }
        if data.len() > 64 {
            return Err(ButtonError::DataTooLong);
        }
        Ok(Self::inline_of(
            text,
            tl::enums::InlineButtonType::Callback(tl::types::InlineButtonTypeCallback {
                requires_password: false,
                data,
            }),
            style,
        ))
    }

    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::url_styled(text, url, Style::default())
    }

    pub fn url_styled(text: impl Into<String>, url: impl Into<String>, style: Style) -> Self {
        let text = text.into();
        let mut url = url.into();
        if url.is_empty() {
            url = text.clone();
        }
        Self::inline_of(
            text,
            tl::enums::InlineButtonType::Url(tl::types::InlineButtonTypeUrl { url }),
            style,
        )
    }

    pub fn switch_inline(text: impl Into<String>, query: impl Into<String>, same_peer: bool) -> Self {
        Self::inline_of(
            text.into(),
            tl::enums::InlineButtonType::SwitchInline(tl::types::InlineButtonTypeSwitchInline {
                same_peer,
                query: query.into(),
                peer_types: None,
            }),
            Style::default(),
        )
    }

    pub fn web_view(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::inline_of(
            text.into(),
            tl::enums::InlineButtonType::WebView(tl::types::InlineButtonTypeWebView { url: url.into() }),
            Style::default(),
        )
    }

    pub fn copy(text: impl Into<String>, copy_text: impl Into<String>) -> Self {
        Self::inline_of(
            text.into(),
            tl::enums::InlineButtonType::Copy(tl::types::InlineButtonTypeCopy {
                copy_text: copy_text.into(),
            }),
            Style::default(),
        )
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::text_styled(text, Style::default())
    }

    pub fn text_styled(text: impl Into<String>, style: Style) -> Self {
        Self::reply_of(text.into(), tl::enums::ButtonType::Default, style)
    }

    pub fn request_phone(text: impl Into<String>) -> Self {
        Self::reply_of(text.into(), tl::enums::ButtonType::RequestPhone, Style::default())
    }

    pub fn simple_web_view(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::reply_of(
            text.into(),
            tl::enums::ButtonType::SimpleWebView(tl::types::ButtonTypeSimpleWebView { url: url.into() }),
            Style::default(),
        )
    }

    pub fn resize(mut self, value: bool) -> Self {
        self.resize = Some(value);
        self
    }

    pub fn single_use(mut self, value: bool) -> Self {
        self.single_use = Some(value);
        self
    }

    pub fn selective(mut self, value: bool) -> Self {
        self.selective = Some(value);
        self
    }

    pub fn persistent(mut self, value: bool) -> Self {
        self.persistent = Some(value);
        self
    }

    pub fn placeholder(mut self, value: impl Into<String>) -> Self {
        self.placeholder = Some(value.into());
        self
    }

    pub fn is_inline(&self) -> bool {
        matches!(self.kind, ButtonKind::Inline(_))
    }
}

pub fn clear_keyboard(selective: bool) -> tl::enums::ReplyMarkup {
    tl::enums::ReplyMarkup::ReplyKeyboardHide(tl::types::ReplyKeyboardHide { selective })
}

pub fn force_reply(single_use: bool, selective: bool, placeholder: Option<String>) -> tl::enums::ReplyMarkup {
    tl::enums::ReplyMarkup::ReplyKeyboardForceReply(tl::types::ReplyKeyboardForceReply {
        single_use,
        selective,
        placeholder,
    })
}

pub fn build_reply_markup(rows: &[Vec<Button>]) -> Result<tl::enums::ReplyMarkup, ButtonError> {
    let mut is_inline = false;
    let mut is_normal = false;
    let mut resize = None;
    let mut single_use = None;
    let mut selective = None;
    let mut persistent = None;
    let mut placeholder = None;
    let mut inline_rows = Vec::new();
    let mut reply_rows = Vec::new();
    for row in rows {
        let mut inline_row = Vec::new();
        let mut reply_row = Vec::new();
        for button in row {
            resize = button.resize.or(resize);
            single_use = button.single_use.or(single_use);
            selective = button.selective.or(selective);
            persistent = button.persistent.or(persistent);
            if button.placeholder.is_some() {
                placeholder.clone_from(&button.placeholder);
            }
            match &button.kind {
                ButtonKind::Inline(inline) => {
                    is_inline = true;
                    inline_row.push(inline.clone());
                }
                ButtonKind::Reply(reply) => {
                    is_normal = true;
                    reply_row.push(reply.clone());
                }
            }
        }
        if !inline_row.is_empty() || !reply_row.is_empty() {
            inline_rows.push(inline_row);
            reply_rows.push(reply_row);
        }
    }
    if is_inline && is_normal {
        return Err(ButtonError::MixedKeyboard);
    }
    if is_inline {
        return Ok(InlineKeyboard(inline_rows).to_reply_markup());
    }
    Ok(tl::enums::ReplyMarkup::ReplyKeyboardMarkup(
        tl::types::ReplyKeyboardMarkup {
            resize: resize.unwrap_or(false),
            single_use: single_use.unwrap_or(false),
            selective: selective.unwrap_or(false),
            persistent: persistent.unwrap_or(false),
            force_reply: false,
            rows: reply_rows
                .into_iter()
                .map(|buttons| tl::enums::KeyboardButtonRow::Row(tl::types::KeyboardButtonRow { buttons }))
                .collect(),
            placeholder,
        },
    ))
}
