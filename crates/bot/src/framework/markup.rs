use grammers_tl_types as tl;
use pgb_telegram::InlineKeyboard;
use pgb_telegram::markup::{Button, build_reply_markup};

use crate::keyboards::{InlineButton, Markup, ReplyKeyboard};

pub trait IntoMarkup {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup>;
}

impl IntoMarkup for tl::enums::ReplyMarkup {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        Some(self)
    }
}

impl<T: IntoMarkup> IntoMarkup for Option<T> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        self.and_then(IntoMarkup::into_markup)
    }
}

impl IntoMarkup for InlineKeyboard {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        Some(self.to_reply_markup())
    }
}

impl IntoMarkup for &InlineKeyboard {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        Some(self.to_reply_markup())
    }
}

impl IntoMarkup for Markup {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        (&self).into_markup()
    }
}

impl IntoMarkup for &Markup {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        match self {
            Markup::Inline(rows) => rows.into_markup(),
            Markup::Reply(keyboard) => Some(keyboard.to_tl()),
        }
    }
}

impl IntoMarkup for ReplyKeyboard {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        Some(self.to_tl())
    }
}

// Rows without a single button still produce a (empty) reply keyboard, like Telethon.
impl IntoMarkup for &Vec<Vec<InlineButton>> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        let rows: Vec<Vec<tl::enums::KeyboardInlineButton>> = self
            .iter()
            .filter(|row| !row.is_empty())
            .map(|row| row.iter().map(InlineButton::to_tl).collect())
            .collect();
        if rows.is_empty() {
            return build_reply_markup(&[]).ok();
        }
        Some(InlineKeyboard(rows).to_reply_markup())
    }
}

impl IntoMarkup for Vec<Vec<InlineButton>> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        (&self).into_markup()
    }
}

impl IntoMarkup for Vec<InlineButton> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        vec![self].into_markup()
    }
}

impl IntoMarkup for InlineButton {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        vec![vec![self]].into_markup()
    }
}

impl IntoMarkup for Vec<Vec<Button>> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        match build_reply_markup(&self) {
            Ok(markup) => Some(markup),
            Err(err) => {
                tracing::error!("invalid keyboard: {err}");
                None
            }
        }
    }
}

impl IntoMarkup for Vec<Button> {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        vec![self].into_markup()
    }
}

impl IntoMarkup for Button {
    fn into_markup(self) -> Option<tl::enums::ReplyMarkup> {
        vec![vec![self]].into_markup()
    }
}
