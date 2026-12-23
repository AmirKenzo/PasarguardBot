use grammers_tl_types as tl;
use pgb_services::Ctx;

pub use crate::plugins::user::services::rich::{divider, paragraph, rt, rt_bold, rt_concat};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    Primary,
    Success,
    Danger,
}

pub struct Cell {
    text: String,
    header: bool,
    colspan: Option<i32>,
}

pub fn cell(text: impl Into<String>) -> Cell {
    Cell {
        text: text.into(),
        header: false,
        colspan: None,
    }
}

pub fn header(text: impl Into<String>) -> Cell {
    Cell {
        header: true,
        ..cell(text)
    }
}

pub fn span(text: impl Into<String>, colspan: i32) -> Cell {
    Cell {
        colspan: Some(colspan),
        ..cell(text)
    }
}

pub fn table(title: &str, rows: Vec<Vec<Cell>>) -> tl::enums::PageBlock {
    let rows = rows
        .into_iter()
        .map(|cells| {
            tl::enums::PageTableRow::Row(tl::types::PageTableRow {
                cells: cells
                    .into_iter()
                    .map(|cell| {
                        tl::enums::PageTableCell::Cell(tl::types::PageTableCell {
                            header: cell.header,
                            align_center: false,
                            align_right: false,
                            valign_middle: false,
                            valign_bottom: false,
                            text: Some(rt(&cell.text)),
                            colspan: cell.colspan,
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
        title: rt(title),
        rows,
    })
}

pub fn kv_table(title: &str, rows: Vec<(String, String)>) -> tl::enums::PageBlock {
    table(
        title,
        rows.into_iter()
            .map(|(label, value)| vec![cell(label), cell(value)])
            .collect(),
    )
}

pub fn page_button(text: tl::enums::RichText, data: Option<String>, style: Style) -> tl::enums::PageButton {
    let kind = match data {
        Some(data) => tl::enums::InlineButtonType::Callback(tl::types::InlineButtonTypeCallback {
            requires_password: false,
            data: data.into_bytes(),
        }),
        None => tl::enums::InlineButtonType::Disabled,
    };
    let style = (style != Style::Plain).then(|| {
        tl::enums::RichButtonStyle::Style(tl::types::RichButtonStyle {
            bg_primary: style == Style::Primary,
            bg_danger: style == Style::Danger,
            bg_success: style == Style::Success,
            link: false,
        })
    });
    tl::enums::PageButton::Button(tl::types::PageButton {
        text,
        r#type: kind,
        style,
    })
}

pub fn callback_button(label: &str, data: impl Into<String>, style: Style) -> tl::enums::PageButton {
    page_button(rt(label), Some(data.into()), style)
}

pub fn button_row(buttons: Vec<tl::enums::PageButton>) -> tl::enums::PageBlock {
    crate::plugins::user::services::rich::button_row(buttons, false)
}

pub fn footer(text: tl::enums::RichText) -> tl::enums::PageBlock {
    tl::enums::PageBlock::Footer(tl::types::PageBlockFooter { text })
}

fn input_rich(blocks: Vec<tl::enums::PageBlock>) -> tl::enums::InputRichMessage {
    tl::enums::InputRichMessage::Message(tl::types::InputRichMessage {
        rtl: true,
        noautolink: true,
        blocks,
        photos: None,
        documents: None,
        users: None,
    })
}

pub async fn send_rich_blocks(
    ctx: &Ctx,
    chat_id: i64,
    blocks: Vec<tl::enums::PageBlock>,
) -> anyhow::Result<()> {
    pgb_services::broadcast::tg::send_rich_input(&ctx.tg, chat_id, input_rich(blocks)).await?;
    Ok(())
}
