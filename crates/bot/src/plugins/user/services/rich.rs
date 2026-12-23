use grammers_tl_types as tl;
use pgb_services::Ctx;

use crate::framework::{CallbackEvent, EventCommon};
use crate::keyboards::markup::{InlineButton, InlineKind, InlineRows, inline_markup};

pub fn rt(text: &str) -> tl::enums::RichText {
    tl::enums::RichText::TextPlain(tl::types::TextPlain {
        text: text.to_string(),
    })
}

pub fn rt_bold(text: &str) -> tl::enums::RichText {
    tl::enums::RichText::TextBold(Box::new(tl::types::TextBold { text: rt(text) }))
}

pub fn rt_concat(texts: Vec<tl::enums::RichText>) -> tl::enums::RichText {
    tl::enums::RichText::TextConcat(tl::types::TextConcat { texts })
}

pub fn paragraph(text: tl::enums::RichText) -> tl::enums::PageBlock {
    tl::enums::PageBlock::Paragraph(tl::types::PageBlockParagraph { text })
}

pub fn divider() -> tl::enums::PageBlock {
    tl::enums::PageBlock::Divider
}

pub fn button_row(buttons: Vec<tl::enums::PageButton>, align_center: bool) -> tl::enums::PageBlock {
    tl::enums::PageBlock::ButtonRow(tl::types::PageBlockButtonRow {
        align_left: false,
        align_center,
        align_right: false,
        buttons,
    })
}

pub fn details(title: &str, open: bool, blocks: Vec<tl::enums::PageBlock>) -> tl::enums::PageBlock {
    tl::enums::PageBlock::Details(tl::types::PageBlockDetails {
        open,
        blocks,
        title: rt(title),
    })
}

pub fn table(rows: Vec<Vec<(String, bool)>>) -> tl::enums::PageBlock {
    let rows = rows
        .into_iter()
        .map(|cells| {
            tl::enums::PageTableRow::Row(tl::types::PageTableRow {
                cells: cells
                    .into_iter()
                    .map(|(text, header)| {
                        tl::enums::PageTableCell::Cell(tl::types::PageTableCell {
                            header,
                            align_center: false,
                            align_right: false,
                            valign_middle: false,
                            valign_bottom: false,
                            text: Some(rt(&text)),
                            colspan: None,
                            rowspan: None,
                        })
                    })
                    .collect(),
            })
        })
        .collect();
    tl::enums::PageBlock::Table(tl::types::PageBlockTable {
        bordered: true,
        striped: false,
        compact: true,
        title: rt(""),
        rows,
    })
}

fn rich_style(button: &InlineButton) -> Option<tl::enums::RichButtonStyle> {
    let style = button.style.as_ref()?;
    Some(tl::enums::RichButtonStyle::Style(tl::types::RichButtonStyle {
        bg_primary: style.bg_primary,
        bg_danger: style.bg_danger,
        bg_success: style.bg_success,
        link: false,
    }))
}

pub fn page_button(button: &InlineButton) -> tl::enums::PageButton {
    let kind = match &button.kind {
        InlineKind::Callback(data) => {
            tl::enums::InlineButtonType::Callback(tl::types::InlineButtonTypeCallback {
                requires_password: false,
                data: data.clone(),
            })
        }
        InlineKind::Url(url) => {
            tl::enums::InlineButtonType::Url(tl::types::InlineButtonTypeUrl { url: url.clone() })
        }
        InlineKind::WebView(url) => {
            tl::enums::InlineButtonType::WebView(tl::types::InlineButtonTypeWebView { url: url.clone() })
        }
        InlineKind::Copy(copy_text) => tl::enums::InlineButtonType::Copy(tl::types::InlineButtonTypeCopy {
            copy_text: copy_text.clone(),
        }),
        InlineKind::SwitchInline { query, same_peer } => {
            tl::enums::InlineButtonType::SwitchInline(tl::types::InlineButtonTypeSwitchInline {
                same_peer: *same_peer,
                query: query.clone(),
                peer_types: None,
            })
        }
    };
    tl::enums::PageButton::Button(tl::types::PageButton {
        text: rt(&button.text),
        r#type: kind,
        style: rich_style(button),
    })
}

pub async fn edit_rich_message(
    ctx: &Ctx,
    event: &CallbackEvent,
    blocks: Vec<tl::enums::PageBlock>,
    buttons: Option<InlineRows>,
) -> anyhow::Result<()> {
    let peer = ctx.tg.resolve_peer(event.chat_id()).await?;
    let reply_markup = buttons
        .filter(|rows| !rows.is_empty())
        .map(|rows| inline_markup(&rows));
    let request = tl::functions::messages::EditMessage {
        no_webpage: false,
        invert_media: false,
        peer,
        id: event.message_id(),
        message: Some(String::new()),
        media: None,
        reply_markup,
        entities: None,
        schedule_date: None,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: Some(tl::enums::InputRichMessage::Message(
            tl::types::InputRichMessage {
                rtl: true,
                noautolink: true,
                blocks,
                photos: None,
                documents: None,
                users: None,
            },
        )),
    };
    ctx.tg.invoke(request).await?;
    Ok(())
}
