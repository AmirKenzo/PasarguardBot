use pgb_core::i18n::tr;
use pgb_domain::models::BroadcastJob;
use pgb_domain::pyfmt::{fmt_fixed, fmt_int_commas};
use pgb_services::broadcast::payload_format::format_label;
use serde_json::Value;

pub const RICH_MESSAGE_DOCS_URL: &str = "https://core.telegram.org/bots/api#rich-message-formatting-options";

pub const TARGET_MODES: [&str; 5] = [
    "active",
    "users_with_active_service",
    "reseller_users",
    "blocked_users",
    "banned_users",
];

const STATUSES: [&str; 6] = [
    "draft",
    "pending_confirm",
    "queued",
    "running",
    "paused",
    "failed",
];

fn name_or(known: &[&str], prefix: &str, name: &str) -> String {
    if known.contains(&name) {
        tr(&format!("admin_broadcast.{prefix}_{name}"), &[])
    } else {
        name.to_string()
    }
}

pub fn mode_label(mode: &str) -> String {
    name_or(&TARGET_MODES, "mode", mode)
}

pub fn mode_settings_label(mode: &str) -> String {
    name_or(&TARGET_MODES, "mode_settings", mode)
}

pub fn mode_plain_label(mode: &str) -> String {
    name_or(&TARGET_MODES, "mode_plain", mode)
}

pub fn status_label(status: &str) -> String {
    name_or(&STATUSES, "status", status)
}

pub const BROADCAST_DELAYS_MS: [i64; 7] = [0, 100, 200, 300, 500, 1000, 2000];
pub const BROADCAST_BATCH_SIZES: [i64; 6] = [10, 20, 30, 50, 100, 200];
pub const BROADCAST_BATCH_DELAYS_MS: [i64; 6] = [0, 1000, 2000, 3000, 5000, 10000];

pub fn create_new_prompt_text() -> String {
    tr(
        "admin_broadcast.message_prompt",
        &[("url", &RICH_MESSAGE_DOCS_URL)],
    )
}

pub fn calculate_estimated_time(
    total_users: i64,
    delay_ms: i64,
    batch_size: i64,
    batch_delay_ms: i64,
) -> i64 {
    if total_users == 0 {
        return 0;
    }
    let time_per_user = delay_ms as f64 / 1000.0;
    let batch_size = batch_size.max(1);
    let num_batches = (total_users + batch_size - 1).div_euclid(batch_size);
    let time_for_messages = total_users as f64 * time_per_user;
    let time_for_batch_delays = if num_batches > 1 {
        (num_batches - 1) as f64 * (batch_delay_ms as f64 / 1000.0)
    } else {
        0.0
    };
    (time_for_messages + time_for_batch_delays) as i64
}

pub fn format_duration(seconds: i64) -> String {
    if seconds < 60 {
        return tr("admin_broadcast.seconds", &[("seconds", &seconds)]);
    }
    if seconds < 3600 {
        let minutes = seconds / 60;
        let secs = seconds % 60;
        if secs == 0 {
            return tr("format.minutes", &[("count", &minutes)]);
        }
        return tr(
            "admin_broadcast.minutes_seconds",
            &[("minutes", &minutes), ("seconds", &secs)],
        );
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if minutes == 0 && secs == 0 {
        return tr("format.hours", &[("count", &hours)]);
    }
    if secs == 0 {
        return tr(
            "admin_broadcast.hours_minutes",
            &[("hours", &hours), ("minutes", &minutes)],
        );
    }
    tr(
        "admin_broadcast.hours_minutes_seconds",
        &[("hours", &hours), ("minutes", &minutes), ("seconds", &secs)],
    )
}

pub fn format_batch_delay(batch_delay_ms: i64) -> String {
    if batch_delay_ms > 0 {
        format!("{}s", fmt_fixed(batch_delay_ms as f64 / 1000.0, 1))
    } else {
        "0s".into()
    }
}

pub fn format_floodwait_time(floodwait_time: f64) -> String {
    if floodwait_time <= 0.0 {
        return tr("admin_broadcast.seconds", &[("seconds", &0)]);
    }
    if floodwait_time < 60.0 {
        return tr(
            "admin_broadcast.seconds",
            &[("seconds", &fmt_fixed(floodwait_time, 0))],
        );
    }
    if floodwait_time < 3600.0 {
        return tr(
            "admin_broadcast.floodwait_minutes",
            &[
                ("minutes", &fmt_fixed(floodwait_time / 60.0, 1)),
                ("seconds", &fmt_fixed(floodwait_time, 0)),
            ],
        );
    }
    let hours = floodwait_time / 3600.0;
    tr(
        "admin_broadcast.floodwait_hours",
        &[
            ("hours", &fmt_fixed(hours, 1)),
            ("seconds", &fmt_fixed(floodwait_time, 0)),
        ],
    )
}

pub fn status_int(status: &Value, key: &str) -> i64 {
    match status.get(key) {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::Bool(flag)) => i64::from(*flag),
        _ => 0,
    }
}

pub fn status_float(status: &Value, key: &str) -> f64 {
    match status.get(key) {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn active_broadcast_info_text(
    admin_mention: &str,
    mode_name: &str,
    progress: f64,
    sent: i64,
    total: i64,
    sent_ok: i64,
    sent_fail: i64,
    queue_count: i64,
    broadcast_label: &str,
) -> String {
    let mut info_text = tr(
        "admin_broadcast.active",
        &[
            ("label", &broadcast_label),
            ("admin_mention", &admin_mention),
            ("mode", &mode_name),
            ("progress", &fmt_fixed(progress, 1)),
            ("sent", &sent),
            ("total", &total),
            ("sent_ok", &sent_ok),
            ("sent_fail", &sent_fail),
        ],
    );
    if queue_count > 0 {
        info_text.push_str(&tr("admin_broadcast.queue_count", &[("count", &queue_count)]));
    }
    info_text.push_str(&tr("admin_broadcast.choose", &[]));
    info_text
}

pub fn broadcast_menu_text(title: &str) -> String {
    tr("admin_broadcast.menu", &[("title", &title)])
}

pub struct PreviewInfo<'a> {
    pub is_forward: bool,
    pub target_count: i64,
    pub mode_name: &'a str,
    pub delay_ms: i64,
    pub batch_size: i64,
    pub batch_delay_str: &'a str,
    pub estimated_time_str: &'a str,
    pub format_name: Option<&'a str>,
}

pub fn preview_text(info: &PreviewInfo<'_>) -> String {
    let title = tr(
        if info.is_forward {
            "admin_broadcast.preview_forward_title"
        } else {
            "admin_broadcast.preview_title"
        },
        &[],
    );
    let format_line = match info.format_name.filter(|name| !name.is_empty()) {
        Some(name) => tr("admin_broadcast.preview_format", &[("name", &name)]),
        None => String::new(),
    };
    tr(
        "admin_broadcast.preview",
        &[
            ("title", &title),
            ("count", &info.target_count),
            ("mode", &info.mode_name),
            ("format_line", &format_line),
            ("delay", &info.delay_ms),
            ("batch", &info.batch_size),
            ("batch_delay", &info.batch_delay_str),
            ("duration", &info.estimated_time_str),
        ],
    )
}

pub fn parse_mode_label(job: &BroadcastJob) -> String {
    format_label(job.payload_json.get("parse_mode").and_then(Value::as_str)).to_string()
}

pub fn settings_text(job: &BroadcastJob) -> String {
    let batch_delay_str = format_batch_delay(job.batch_delay_ms);
    tr(
        "admin_broadcast.settings",
        &[
            ("delay", &job.delay_ms),
            ("batch", &job.batch_size),
            ("batch_delay", &batch_delay_str),
            ("mode", &mode_settings_label(&job.target_mode)),
            ("type", &parse_mode_label(job)),
        ],
    )
}

pub fn resumed_monitor_header(job: &BroadcastJob) -> String {
    tr(
        "admin_broadcast.resumed",
        &[
            ("id", &job.id),
            ("status", &status_label(&job.status)),
            ("mode", &mode_label(&job.target_mode)),
        ],
    )
}

pub fn queue_status_text(
    job_id: i64,
    job_mode: &str,
    job_targets: i64,
    queue_position: i64,
    active: Option<(&str, f64)>,
) -> String {
    let mut text = tr("admin_broadcast.queued", &[]);
    match active {
        Some((active_mode, active_progress)) => text.push_str(&tr(
            "admin_broadcast.queued_active",
            &[
                ("mode", &active_mode),
                ("progress", &fmt_fixed(active_progress, 1)),
            ],
        )),
        None => text.push_str(&tr("admin_broadcast.queued_finishing", &[])),
    }
    text.push_str(&tr(
        "admin_broadcast.queued_details",
        &[
            ("job_id", &job_id),
            ("mode", &job_mode),
            ("targets", &fmt_int_commas(job_targets)),
            ("position", &queue_position),
        ],
    ));
    text
}

fn completed(status: &Value) -> i64 {
    status_int(status, "sent_ok")
        + status_int(status, "sent_fail")
        + status_int(status, "blocked")
        + status_int(status, "deleted")
}

fn counters_block(status: &Value) -> String {
    let floodwait_str = format_floodwait_time(status_float(status, "total_floodwait_seconds"));
    tr(
        "admin_broadcast.counters",
        &[
            ("total", &status_int(status, "total_targets")),
            ("ok", &status_int(status, "sent_ok")),
            ("blocked", &status_int(status, "blocked")),
            ("deleted", &status_int(status, "deleted")),
            ("failed", &status_int(status, "sent_fail")),
            ("floodwaits", &status_int(status, "floodwait_count")),
            ("floodwait", &floodwait_str),
        ],
    )
}

pub fn running_status_text(status: &Value, just_started: bool) -> String {
    let header = if just_started {
        tr("admin_broadcast.started", &[])
    } else {
        tr("admin_broadcast.in_progress", &[])
    };
    tr(
        "admin_broadcast.running",
        &[
            ("header", &header),
            ("counters", &counters_block(status)),
            (
                "progress",
                &fmt_fixed(status_float(status, "progress_percent"), 1),
            ),
            ("completed", &completed(status)),
            ("total", &status_int(status, "total_targets")),
        ],
    )
}

pub fn final_status_text(status: &Value) -> String {
    let header = match status.get("status").and_then(Value::as_str) {
        Some("done") => tr("admin_broadcast.finished", &[]),
        Some("canceled") => tr("admin_broadcast.canceled_header", &[]),
        _ => tr("admin_broadcast.stopped", &[]),
    };
    let total = status_int(status, "total_targets");
    let success = if total > 0 {
        status_int(status, "sent_ok") as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    tr(
        "admin_broadcast.finished_details",
        &[
            ("header", &header),
            ("counters", &counters_block(status)),
            ("success", &fmt_fixed(success, 1)),
            ("completed", &completed(status)),
            ("total", &total),
        ],
    )
}

pub fn job_sent(job: &BroadcastJob) -> i64 {
    job.sent_ok + job.sent_fail + job.blocked + job.deleted
}

pub fn job_detail_text(job: &BroadcastJob) -> String {
    let sent = job_sent(job);
    let remaining = job.total_targets - sent;
    tr(
        "admin_broadcast.details",
        &[
            ("id", &job.id),
            ("status", &status_label(&job.status)),
            ("mode", &mode_label(&job.target_mode)),
            ("total", &fmt_int_commas(job.total_targets)),
            ("ok", &fmt_int_commas(job.sent_ok)),
            ("failed", &fmt_int_commas(job.sent_fail)),
            ("blocked", &fmt_int_commas(job.blocked)),
            ("deleted", &fmt_int_commas(job.deleted)),
            ("sent", &fmt_int_commas(sent)),
            ("remaining", &fmt_int_commas(remaining)),
        ],
    )
}
