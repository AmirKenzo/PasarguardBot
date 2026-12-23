use pgb_core::i18n::tr;
use std::fmt::Display;

use crate::shared::utils::channels::LockChannel;

pub fn main_menu_text(channel_count: usize) -> String {
    tr("admin_channel_lock.menu", &[("channel_count", &channel_count)])
}

pub fn list_text(channel_count: usize) -> String {
    tr("admin_channel_lock.list", &[("channel_count", &channel_count)])
}

pub fn channel_detail_text(channel_info: &LockChannel) -> String {
    tr(
        "admin_channel_lock.details",
        &[
            ("id", &channel_info.id),
            ("title", &channel_info.title),
            ("link", &channel_info.link),
        ],
    )
}

pub fn delete_confirm_text(channel_info: &LockChannel) -> String {
    tr(
        "admin_channel_lock.confirm_delete",
        &[("title", &channel_info.title), ("id", &channel_info.id)],
    )
}

pub fn bot_no_access_text(access_error: &str, private_hint: bool) -> String {
    let mut text = tr("admin_channel_lock.no_access", &[("access_error", &access_error)]);
    if private_hint {
        text.push_str(&tr("admin_channel_lock.no_access_private_hint", &[]));
    }
    text
}

pub fn invite_link_error_text(invite_error: &str) -> String {
    tr(
        "admin_channel_lock.invite_link_failed_forward",
        &[("invite_error", &invite_error)],
    )
}

pub fn invite_link_error_simple_text(invite_error: &str) -> String {
    tr(
        "admin_channel_lock.invite_link_failed",
        &[("invite_error", &invite_error)],
    )
}

pub fn forward_process_error_text(error: &(dyn Display + Sync)) -> String {
    tr("admin_channel_lock.forward_failed", &[("error", &error)])
}

pub fn channel_resolve_error_text(error: &(dyn Display + Sync)) -> String {
    tr("admin_channel_lock.info_failed", &[("error", &error)])
}

pub fn invite_link_warning_text(invite_error: &str, current_link: &str) -> String {
    tr(
        "admin_channel_lock.invite_link_warning",
        &[("invite_error", &invite_error), ("current_link", &current_link)],
    )
}

pub fn add_channel_success_text(channel_info: &LockChannel) -> String {
    tr(
        "admin_channel_lock.added",
        &[
            ("id", &channel_info.id),
            ("title", &channel_info.title),
            ("link", &channel_info.link),
        ],
    )
}

pub fn save_channel_error_text(error: &(dyn Display + Sync)) -> String {
    tr("admin_channel_lock.save_failed", &[("error", &error)])
}

pub fn channel_not_found_text(error_display: &str) -> String {
    tr(
        "admin_channel_lock.not_found",
        &[("error_display", &error_display)],
    )
}

pub fn edit_link_success_text(channel_id: i64, title: &str, link: &str) -> String {
    tr(
        "admin_channel_lock.link_updated",
        &[("channel_id", &channel_id), ("title", &title), ("link", &link)],
    )
}

pub fn edit_title_success_text(channel_id: i64, title: &str, link: &str) -> String {
    tr(
        "admin_channel_lock.title_updated",
        &[("channel_id", &channel_id), ("title", &title), ("link", &link)],
    )
}

pub fn legacy_channel_added_text(channel_id: &str, channel_link: &str, channel_name: &str) -> String {
    tr(
        "admin_channel_lock.legacy_added",
        &[
            ("channel_id", &channel_id),
            ("channel_link", &channel_link),
            ("channel_name", &channel_name),
        ],
    )
}

pub fn auto_removed_channel_text(channel_id: i64, title: &str, link: &str) -> String {
    tr(
        "admin_channel_lock.auto_removed",
        &[("channel_id", &channel_id), ("title", &title), ("link", &link)],
    )
}
