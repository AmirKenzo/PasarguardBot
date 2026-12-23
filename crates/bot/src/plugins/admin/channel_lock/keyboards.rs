use pgb_core::i18n::tr;
use pgb_domain::models::Channel;

use super::states;
use crate::keyboards::common::{glass_inline_button, glass_url_button};
use crate::keyboards::markup::InlineRows;
use crate::shared::utils::channels::LockChannel;

pub fn main_menu_buttons() -> InlineRows {
    vec![
        vec![
            glass_inline_button(
                &tr("admin_channel_lock.list_button", &[]),
                states::LOCK_CHANNELS_LIST,
            ),
            glass_inline_button(
                &tr("admin_channel_lock.add_button", &[]),
                states::LOCK_CHANNELS_ADD,
            ),
        ],
        vec![glass_inline_button(
            &tr("language.back", &[]),
            states::LOCK_CHANNELS_BACK,
        )],
    ]
}

pub fn back_to_menu_button() -> InlineRows {
    vec![vec![glass_inline_button(
        &tr("language.back", &[]),
        states::LOCK_CHANNELS_BACK_TO_MENU,
    )]]
}

pub fn channel_list_buttons(channels: &[Channel]) -> InlineRows {
    let mut buttons: InlineRows = channels
        .iter()
        .map(|channel| {
            let mut title = channel.title.clone();
            if title.chars().count() > 30 {
                title = format!("{}...", title.chars().take(27).collect::<String>());
            }
            vec![glass_inline_button(
                &format!("📢 {title}"),
                format!("{}{}", states::LOCK_CHANNELS_VIEW_PREFIX, channel.id),
            )]
        })
        .collect();
    buttons.push(vec![glass_inline_button(
        &tr("language.back", &[]),
        states::LOCK_CHANNELS_BACK_TO_MENU,
    )]);
    buttons
}

pub fn channel_detail_buttons(channel_info: &LockChannel) -> InlineRows {
    let channel_id = channel_info.id;
    vec![
        vec![glass_url_button(
            &tr("admin_channel_lock.open_button", &[]),
            channel_info.link.clone(),
        )],
        vec![
            glass_inline_button(
                &tr("admin_channel_lock.edit_link_button", &[]),
                format!("{}{channel_id}", states::LOCK_CHANNELS_EDIT_LINK_PREFIX),
            ),
            glass_inline_button(
                &tr("admin_channel_lock.edit_title_button", &[]),
                format!("{}{channel_id}", states::LOCK_CHANNELS_EDIT_TITLE_PREFIX),
            ),
        ],
        vec![glass_inline_button(
            &tr("admin_channel_lock.delete_button", &[]),
            format!("{}{channel_id}", states::LOCK_CHANNELS_DELETE_PREFIX),
        )],
        vec![glass_inline_button(
            &tr("admin_channel_lock.back_to_list_button", &[]),
            states::LOCK_CHANNELS_BACK_TO_LIST,
        )],
        vec![glass_inline_button(
            &tr("admin_channel_lock.back_to_menu_button", &[]),
            states::LOCK_CHANNELS_BACK_TO_MENU,
        )],
    ]
}

pub fn edit_link_back_button(channel_id: i64) -> InlineRows {
    vec![vec![glass_inline_button(
        &tr("common.back", &[]),
        format!("{}{channel_id}", states::LOCK_CHANNELS_VIEW_PREFIX),
    )]]
}

pub fn edit_title_back_button(channel_id: i64) -> InlineRows {
    edit_link_back_button(channel_id)
}

pub fn delete_confirm_buttons(channel_id: i64) -> InlineRows {
    vec![
        vec![glass_inline_button(
            &tr("admin_channel_lock.confirm_delete_button", &[]),
            format!("{}{channel_id}", states::LOCK_CHANNELS_CONFIRM_DELETE_PREFIX),
        )],
        vec![glass_inline_button(
            &tr("admin_channel_lock.decline_delete_button", &[]),
            format!("{}{channel_id}", states::LOCK_CHANNELS_VIEW_PREFIX),
        )],
    ]
}

pub fn add_channel_back_button() -> InlineRows {
    vec![vec![glass_inline_button(
        &tr("common.back", &[]),
        states::LOCK_CHANNELS_BACK_TO_MENU,
    )]]
}
