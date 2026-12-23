use pgb_core::i18n::tr;
use std::fmt::Display;

use pgb_domain::models::LogChannel;

use super::states::{ALL_LOG_TYPES, SET_ALL_LOG_TYPE};

pub fn log_type_label(log_type: &str) -> String {
    if log_type == SET_ALL_LOG_TYPE {
        return tr("admin_log_channels.all_logs", &[]);
    }
    if ALL_LOG_TYPES.contains(&log_type) {
        return tr(&format!("admin_log_channels.type_{log_type}"), &[]);
    }
    log_type.to_string()
}

pub fn log_language_text(language: &str) -> String {
    let label = tr(&format!("log_language.{language}"), &[]);
    tr("admin_log_channels.language", &[("label", &label)])
}

pub fn destination_menu_text(log_type: &str) -> String {
    let label = log_type_label(log_type);
    tr("admin_log_channels.destination", &[("label", &label)])
}

pub fn channel_setup_text(log_type: &str) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr("admin_log_channels.channel_prompt_all", &[("label", &label)]);
    }
    tr("admin_log_channels.channel_prompt", &[("label", &label)])
}

pub fn supergroup_setup_text(log_type: &str) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr("admin_log_channels.supergroup_prompt_all", &[("label", &label)]);
    }
    tr("admin_log_channels.supergroup_prompt", &[("label", &label)])
}

pub fn status_line(log: &LogChannel) -> String {
    let label = log_type_label(&log.log_type);
    if log.is_active {
        if let Some(topic_id) = log.topic_id.filter(|id| *id != 0) {
            return tr(
                "admin_log_channels.status_supergroup",
                &[
                    ("label", &label),
                    ("chat_id", &log.chat_id),
                    ("topic_id", &topic_id),
                ],
            );
        }
        return tr(
            "admin_log_channels.status_channel",
            &[("label", &label), ("chat_id", &log.chat_id)],
        );
    }
    tr("admin_log_channels.status_inactive", &[("label", &label)])
}

pub fn test_success_text(log_type: &str) -> String {
    let label = log_type_label(log_type);
    tr("admin_log_channels.test_done", &[("label", &label)])
}

pub fn test_all_success_text() -> String {
    tr("admin_log_channels.test_done_all", &[])
}

pub fn channel_configured_text(log_type: &str, chat_id: i64) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr("admin_log_channels.channel_set_all", &[("chat_id", &chat_id)]);
    }
    tr(
        "admin_log_channels.channel_set",
        &[("label", &label), ("chat_id", &chat_id)],
    )
}

pub fn channel_test_error_text(error: &(dyn Display + Sync)) -> String {
    tr("admin_log_channels.channel_test_failed", &[("error", &error)])
}

pub fn supergroup_configured_text(
    log_type: &str,
    chat_id: &(dyn Display + Sync),
    topic_id: &(dyn Display + Sync),
) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr(
            "admin_log_channels.supergroup_set_all",
            &[("chat_id", &chat_id), ("topic_id", &topic_id)],
        );
    }
    tr(
        "admin_log_channels.supergroup_set",
        &[("label", &label), ("chat_id", &chat_id), ("topic_id", &topic_id)],
    )
}

pub fn supergroup_configured_warning_text(
    log_type: &str,
    chat_id: i64,
    topic_id: i64,
    error: &(dyn Display + Sync),
) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr(
            "admin_log_channels.supergroup_set_all_test_failed",
            &[("chat_id", &chat_id), ("topic_id", &topic_id), ("error", &error)],
        );
    }
    tr(
        "admin_log_channels.supergroup_set_test_failed",
        &[
            ("label", &label),
            ("chat_id", &chat_id),
            ("topic_id", &topic_id),
            ("error", &error),
        ],
    )
}

pub fn log_setup_error_text(error: &(dyn Display + Sync)) -> String {
    tr("admin_log_channels.supergroup_failed", &[("error", &error)])
}

pub fn topic_prompt_text(log_type: &str) -> String {
    let label = log_type_label(log_type);
    let extra = if log_type == SET_ALL_LOG_TYPE {
        tr("admin_log_channels.topic_for_all", &[])
    } else {
        String::new()
    };
    tr(
        "admin_log_channels.topic_prompt",
        &[("label", &label), ("extra", &extra)],
    )
}

pub fn topic_test_fallback_text(topic_id: i64, log_type: &str) -> String {
    let label = log_type_label(log_type);
    if log_type == SET_ALL_LOG_TYPE {
        return tr(
            "admin_log_channels.topic_test_done_all",
            &[("topic_id", &topic_id)],
        );
    }
    tr(
        "admin_log_channels.topic_test_done",
        &[("topic_id", &topic_id), ("label", &label)],
    )
}
