use pgb_core::i18n::tr;
use pgb_domain::models::BroadcastJob;
use pgb_services::broadcast::payload_format::selectable_types;
use serde_json::Value;

use super::texts::{
    BROADCAST_BATCH_DELAYS_MS, BROADCAST_BATCH_SIZES, BROADCAST_DELAYS_MS, RICH_MESSAGE_DOCS_URL,
    TARGET_MODES, format_batch_delay, mode_settings_label, parse_mode_label,
};
use crate::keyboards::markup::{InlineButton, InlineRows};

fn back(data: impl Into<Vec<u8>>) -> Vec<InlineButton> {
    vec![InlineButton::inline(tr("common.back", &[]), data)]
}

pub fn active_broadcast_buttons(create_mode: &str) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_broadcast.create_button", &[]),
            format!("broadcast_create_new:{create_mode}"),
        )],
        vec![InlineButton::inline(
            tr("admin_broadcast.incomplete_button", &[]),
            "broadcast_incomplete_list",
        )],
        back("broadcast_menu_back"),
    ]
}

pub fn broadcast_menu_buttons(incomplete_count: usize, create_mode: &str) -> InlineRows {
    let mut buttons = vec![vec![InlineButton::inline(
        tr("admin_broadcast.create_button", &[]),
        format!("broadcast_create_new:{create_mode}"),
    )]];
    let label = if incomplete_count > 0 {
        tr(
            "admin_broadcast.incomplete_count_button",
            &[("count", &incomplete_count)],
        )
    } else {
        tr("admin_broadcast.incomplete_button", &[])
    };
    buttons.push(vec![InlineButton::inline(label, "broadcast_incomplete_list")]);
    buttons.push(back("broadcast_menu_back"));
    buttons
}

pub fn confirm_buttons(job_id: i64) -> InlineRows {
    vec![
        vec![
            InlineButton::inline(
                tr("admin_broadcast.confirm_button", &[]),
                format!("broadcast_confirm:{job_id}"),
            ),
            InlineButton::inline(
                tr("admin_broadcast.test_button", &[]),
                format!("broadcast_test:{job_id}"),
            ),
        ],
        vec![
            InlineButton::inline(
                tr("admin_broadcast.settings_button", &[]),
                format!("broadcast_settings:{job_id}"),
            ),
            InlineButton::inline(tr("common.cancel", &[]), format!("broadcast_cancel:{job_id}")),
        ],
    ]
}

pub fn settings_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let batch_delay_str = format_batch_delay(job.batch_delay_ms);
    vec![
        vec![
            InlineButton::inline(
                tr("admin_broadcast.delay_button", &[("delay_ms", &job.delay_ms)]),
                format!("broadcast_set_delay:{job_id}"),
            ),
            InlineButton::inline(
                tr("admin_broadcast.batch_button", &[("batch_size", &job.batch_size)]),
                format!("broadcast_set_batch:{job_id}"),
            ),
        ],
        vec![InlineButton::inline(
            tr(
                "admin_broadcast.batch_delay_button",
                &[("delay", &batch_delay_str)],
            ),
            format!("broadcast_set_batch_delay:{job_id}"),
        )],
        vec![InlineButton::inline(
            tr("admin_broadcast.mode_button", &[]),
            format!("broadcast_set_mode:{job_id}"),
        )],
        vec![InlineButton::inline(
            tr(
                "admin_broadcast.format_button",
                &[("type", &parse_mode_label(job))],
            ),
            format!("broadcast_set_format:{job_id}"),
        )],
        back(format!("broadcast_back:{job_id}")),
    ]
}

fn grid(buttons: Vec<InlineButton>, job_id: i64) -> InlineRows {
    let mut rows: InlineRows = buttons.chunks(3).map(<[InlineButton]>::to_vec).collect();
    rows.push(back(format!("broadcast_settings:{job_id}")));
    rows
}

fn check(selected: bool) -> &'static str {
    if selected { "✅ " } else { "" }
}

pub fn delay_selection_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let buttons = BROADCAST_DELAYS_MS
        .iter()
        .map(|delay| {
            InlineButton::inline(
                format!("{}{delay}ms", check(*delay == job.delay_ms)),
                format!("broadcast_apply_delay:{job_id}:{delay}"),
            )
        })
        .collect();
    grid(buttons, job_id)
}

pub fn batch_selection_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let buttons = BROADCAST_BATCH_SIZES
        .iter()
        .map(|batch| {
            InlineButton::inline(
                format!("{}{batch}", check(*batch == job.batch_size)),
                format!("broadcast_apply_batch:{job_id}:{batch}"),
            )
        })
        .collect();
    grid(buttons, job_id)
}

pub fn mode_selection_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let mut buttons: InlineRows = TARGET_MODES
        .iter()
        .map(|mode_key| {
            vec![InlineButton::inline(
                format!(
                    "{}{}",
                    check(*mode_key == job.target_mode),
                    mode_settings_label(mode_key)
                ),
                format!("broadcast_apply_mode:{job_id}:{mode_key}"),
            )]
        })
        .collect();
    buttons.push(back(format!("broadcast_settings:{job_id}")));
    buttons
}

pub fn format_selection_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let payload = &job.payload_json;
    let current = payload.get("parse_mode").and_then(Value::as_str);
    let mut buttons: InlineRows = selectable_types(payload)
        .iter()
        .map(|mode| {
            let label = if *mode == "rich" {
                "✨ Rich"
            } else {
                &tr("admin_broadcast.format_normal", &[])
            };
            let selected = (current == Some("rich")) == (*mode == "rich");
            vec![InlineButton::inline(
                format!("{}{label}", check(selected)),
                format!("broadcast_apply_format:{job_id}:{mode}"),
            )]
        })
        .collect();
    buttons.push(vec![InlineButton::url(
        tr("admin_broadcast.rich_guide_button", &[]),
        RICH_MESSAGE_DOCS_URL,
    )]);
    buttons.push(back(format!("broadcast_settings:{job_id}")));
    buttons
}

pub fn batch_delay_selection_buttons(job_id: i64, job: &BroadcastJob) -> InlineRows {
    let buttons = BROADCAST_BATCH_DELAYS_MS
        .iter()
        .map(|delay_ms| {
            InlineButton::inline(
                format!(
                    "{}{}",
                    check(*delay_ms == job.batch_delay_ms),
                    format_batch_delay(*delay_ms)
                ),
                format!("broadcast_apply_batch_delay:{job_id}:{delay_ms}"),
            )
        })
        .collect();
    grid(buttons, job_id)
}

pub fn job_detail_buttons(job_id: i64, status: &str) -> InlineRows {
    let mut buttons = vec![vec![InlineButton::inline(
        tr("admin_broadcast.get_message_button", &[]),
        format!("broadcast_job_get_msg:{job_id}"),
    )]];
    match status {
        "running" => buttons.push(vec![InlineButton::inline(
            tr("admin_broadcast.pause_button", &[]),
            format!("broadcast_pause:{job_id}"),
        )]),
        "paused" => buttons.push(vec![InlineButton::inline(
            tr("admin_broadcast.resume_button", &[]),
            format!("broadcast_resume:{job_id}"),
        )]),
        "pending_confirm" | "queued" | "failed" => buttons.push(vec![InlineButton::inline(
            tr("admin_broadcast.continue_button", &[]),
            format!("broadcast_job_resend:{job_id}"),
        )]),
        _ => {}
    }
    if status != "running" {
        buttons.push(vec![InlineButton::inline(
            tr("admin_broadcast.delete_button", &[]),
            format!("broadcast_job_delete:{job_id}"),
        )]);
    }
    buttons.push(back("broadcast_incomplete_list"));
    buttons
}

pub fn monitor_status_buttons(job_id: i64, paused: bool) -> InlineRows {
    let first = if paused {
        InlineButton::inline(
            tr("admin_broadcast.resume_button", &[]),
            format!("broadcast_resume:{job_id}"),
        )
    } else {
        InlineButton::inline(
            tr("admin_broadcast.pause_button", &[]),
            format!("broadcast_pause:{job_id}"),
        )
    };
    vec![
        vec![first],
        vec![InlineButton::inline(
            tr("admin_broadcast.stop_button", &[]),
            format!("broadcast_cancel:{job_id}"),
        )],
    ]
}
