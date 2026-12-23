use pgb_core::i18n::tr;
use std::collections::BTreeMap;

use pgb_domain::models::{Panels, Service};
use pgb_services::panels::bulk_increase::{
    BulkState, Strategy, format_signed_days_delta, format_signed_size_delta, job_valid_count, panel_label,
    shorten,
};

use super::states::MAX_ERROR_DETAILS;
use crate::shared::utils::pytext::digits_to_i64;

pub fn preflight_checking_text(panel_text: &str, volume_text: &str, time_text: &str) -> String {
    tr(
        "admin_bulk.checking_access",
        &[
            ("panel_text", &panel_text),
            ("volume_text", &volume_text),
            ("time_text", &time_text),
        ],
    )
}

pub fn parse_day_amount(raw: &str) -> Option<i64> {
    let value = pgb_domain::pyfmt::py_strip(raw);
    let first = value.chars().next()?;
    let (sign, unsigned) = match first {
        '+' => (1, &value[1..]),
        '-' => (-1, &value[1..]),
        _ => (1, value),
    };
    digits_to_i64(unsigned).map(|amount| sign * amount)
}

pub fn panel_text_from_code(panel_code_str: Option<&str>) -> String {
    match panel_code_str {
        Some("all") => tr("admin_bulk.all_panels", &[]),
        other => tr("admin_bulk.panel_name", &[("name", &other.unwrap_or("None"))]),
    }
}

pub fn panel_scope_text(panel_code_str: Option<&str>, panel_count: usize) -> String {
    match panel_code_str {
        Some("all") => tr("admin_bulk.panel_count", &[("panel_count", &panel_count)]),
        other => tr("admin_bulk.panel_name", &[("name", &other.unwrap_or("None"))]),
    }
}

pub fn settings_menu_text(panel_code_str: Option<&str>, volume_text: &str, time_text: &str) -> String {
    let panel_text = panel_text_from_code(panel_code_str);
    tr(
        "admin_bulk.settings_menu",
        &[
            ("panel_text", &panel_text),
            ("volume_text", &volume_text),
            ("time_text", &time_text),
        ],
    )
}

pub fn initial_settings_menu_text(panel_code_str: Option<&str>) -> String {
    settings_menu_text(
        panel_code_str,
        &tr("admin_bulk.not_set", &[]),
        &tr("admin_bulk.not_set", &[]),
    )
}

fn can_bulk(strategies: &BTreeMap<i64, Strategy>, code: i64) -> bool {
    strategies.get(&code).is_some_and(|s| s.can_bulk)
}

pub fn target_services(jobs: &[(Panels, Vec<Service>)], strategies: &BTreeMap<i64, Strategy>) -> i64 {
    jobs.iter()
        .map(|(panel, services)| job_valid_count(services, can_bulk(strategies, panel.code)))
        .sum()
}

pub fn build_preflight_message(
    panels: &[Panels],
    jobs: &[(Panels, Vec<Service>)],
    strategies: &BTreeMap<i64, Strategy>,
    volume_text: &str,
    time_text: &str,
    panel_text: &str,
) -> String {
    let total_services: i64 = jobs.iter().map(|(_, services)| services.len() as i64).sum();
    let target = target_services(jobs, strategies);
    let skipped_services = total_services - target;
    let bulk_panels = strategies.values().filter(|s| s.can_bulk).count();
    let manual_panels = panels.len() as i64 - bulk_panels as i64;

    let mode_text = if bulk_panels == panels.len() {
        tr("admin_bulk.mode_all_bulk", &[])
    } else if bulk_panels > 0 {
        tr(
            "admin_bulk.mode_mixed",
            &[("bulk_panels", &bulk_panels), ("manual_panels", &manual_panels)],
        )
    } else {
        tr("admin_bulk.mode_manual", &[])
    };

    let mut lines = vec![tr(
        "admin_bulk.preflight",
        &[
            ("panel_text", &panel_text),
            ("volume_text", &volume_text),
            ("time_text", &time_text),
            ("target", &target),
            ("skipped_services", &skipped_services),
            ("mode_text", &mode_text),
        ],
    )];

    if manual_panels != 0 {
        lines.extend([String::new(), tr("admin_bulk.bulk_permissions_needed", &[])]);
    }

    lines.push(String::new());
    lines.push(tr("admin_bulk.panels_header", &[]));
    for (panel, _) in jobs.iter().take(10) {
        let strategy = strategies.get(&panel.code);
        let mode = if strategy.is_some_and(|s| s.can_bulk) {
            "bulk".to_string()
        } else {
            tr("admin_bulk.manual_mode", &[])
        };
        let unknown = tr("admin_bulk.unknown", &[]);
        let reason = shorten(strategy.map_or(unknown.as_str(), |s| s.reason.as_str()), 160);
        lines.push(format!("• {}: {mode} - {reason}", panel_label(panel)));
    }
    if jobs.len() > 10 {
        lines.push(tr("admin_bulk.more_panels", &[("count", &(jobs.len() - 10))]));
    }

    let closing = if target <= 0 {
        "admin_bulk.nothing_to_apply"
    } else {
        "admin_bulk.press_to_start"
    };
    lines.extend([String::new(), tr(closing, &[])]);
    lines.join("\n")
}

fn issue_lines(lines: &mut Vec<String>, issues: &[String]) {
    if issues.is_empty() {
        return;
    }
    lines.extend([String::new(), tr("admin_bulk.last_issues", &[])]);
    let start = issues.len().saturating_sub(MAX_ERROR_DETAILS);
    lines.extend(issues[start..].iter().map(|issue| format!("• {issue}")));
}

pub fn build_progress_message(state: &BulkState, issues: &[String]) -> String {
    let total = state.total;
    let processed = state.processed;
    let percent = if total != 0 {
        processed as f64 / total as f64 * 100.0
    } else {
        100.0
    };
    let mut lines = vec![tr(
        "admin_bulk.progress",
        &[
            ("panel_text", &state.panel_text),
            ("volume_text", &state.volume_text),
            ("time_text", &state.time_text),
            ("mode_text", &state.mode_text),
            ("processed", &processed),
            ("total", &total),
            ("percent", &format!("{percent:.1}")),
            ("success", &state.success),
            ("failed", &state.failed),
            ("skipped", &state.skipped),
            ("current_panel", &state.current_panel),
        ],
    )];
    issue_lines(&mut lines, issues);
    lines.join("\n")
}

pub fn build_result_message(state: &BulkState, issues: &[String]) -> String {
    let title = if state.failed != 0 {
        "admin_bulk.finished_with_errors"
    } else {
        "admin_bulk.finished"
    };
    let mut lines = vec![
        tr(title, &[]),
        String::new(),
        tr(
            "admin_bulk.result_details",
            &[
                ("panels", &state.panel_count),
                ("mode_text", &state.mode_text),
                ("volume_text", &state.volume_text),
                ("time_text", &state.time_text),
                ("total", &state.total),
                ("success", &state.success),
                ("failed", &state.failed),
                ("skipped", &state.skipped),
                ("users", &state.affected_users.len()),
                (
                    "volume_change",
                    &format_signed_size_delta(state.total_volume_added),
                ),
                ("time_change", &format_signed_days_delta(state.total_time_added)),
            ],
        ),
    ];
    issue_lines(&mut lines, issues);
    lines.join("\n")
}
