use pgb_core::i18n::tr;
use pgb_services::migration::{ImportResult, PanelStatus, ResolvedMigration};

fn panel_status_label(status: PanelStatus) -> String {
    match status {
        PanelStatus::Existing => tr("admin_migration.panel_existing", &[]),
        PanelStatus::Ok => tr("admin_migration.panel_login_ok", &[]),
        PanelStatus::LoginFailed => tr("admin_migration.panel_login_failed", &[]),
    }
}

pub fn preview_text(resolved: &ResolvedMigration) -> String {
    let parsed = &resolved.parsed;
    let skipped_panels = if parsed.skipped_panels > 0 {
        tr(
            "admin_migration.preview_skipped_panels",
            &[("count", &parsed.skipped_panels)],
        )
    } else {
        String::new()
    };
    let mut lines = vec![
        tr(
            "admin_migration.preview_title",
            &[("source", &parsed.source_label)],
        ),
        String::new(),
        tr(
            "admin_migration.preview_users",
            &[
                ("users", &parsed.users.len()),
                ("users_new", &resolved.users_new),
                ("users_existing", &resolved.users_existing),
            ],
        ),
        tr(
            "admin_migration.preview_panels",
            &[("count", &parsed.panels.len()), ("skipped", &skipped_panels)],
        ),
        String::new(),
        tr("admin_migration.preview_panel_status_title", &[]),
    ];
    for panel in &resolved.panels {
        let mut line = format!(
            "• {} — {}",
            panel.source_panel.name,
            panel_status_label(panel.status)
        );
        if panel.status == PanelStatus::LoginFailed {
            line.push_str(&format!(" ({})", panel.login_error.as_deref().unwrap_or("None")));
        } else {
            line.push_str(&tr(
                "admin_migration.preview_panel_services",
                &[
                    ("matched", &panel.services_matched_count()),
                    ("total", &panel.services_dump_count()),
                ],
            ));
        }
        lines.push(line);
    }

    lines.push(String::new());
    lines.push(tr(
        "admin_migration.preview_services_total",
        &[("count", &resolved.services_dump_total())],
    ));
    lines.push(tr(
        "admin_migration.preview_services_matched",
        &[("count", &resolved.services_matched_total())],
    ));
    if resolved.services_inactive_in_source > 0 {
        lines.push(tr(
            "admin_migration.preview_services_inactive",
            &[("count", &resolved.services_inactive_in_source)],
        ));
    }
    if parsed.skipped_services > 0 {
        lines.push(tr(
            "admin_migration.preview_services_skipped",
            &[("count", &parsed.skipped_services)],
        ));
    }
    lines.push(String::new());
    lines.push(tr("admin_migration.preview_confirm_hint", &[]));
    lines.join("\n")
}

pub fn result_text(result: &ImportResult) -> String {
    let mut lines = vec![
        if result.issues.is_empty() {
            tr("admin_migration.result_done", &[])
        } else {
            tr("admin_migration.result_done_with_errors", &[])
        },
        String::new(),
        tr("admin_migration.result_users_title", &[]),
        tr(
            "admin_migration.result_added",
            &[("count", &result.users_created)],
        ),
        tr(
            "admin_migration.result_already_present",
            &[("count", &result.users_skipped)],
        ),
        String::new(),
        tr("admin_migration.result_panels_title", &[]),
        tr(
            "admin_migration.result_added",
            &[("count", &result.panels_created)],
        ),
        tr(
            "admin_migration.result_already_present",
            &[("count", &result.panels_skipped_existing)],
        ),
        tr(
            "admin_migration.result_panels_login_failed",
            &[("count", &result.panels_failed_login)],
        ),
        String::new(),
        tr("admin_migration.result_services_title", &[]),
        tr(
            "admin_migration.result_added",
            &[("count", &result.services_created)],
        ),
        tr(
            "admin_migration.result_already_present",
            &[("count", &result.services_skipped_existing)],
        ),
        tr(
            "admin_migration.result_services_not_on_panel",
            &[("count", &result.services_unmatched_on_panel)],
        ),
    ];
    if !result.issues.is_empty() {
        lines.push(String::new());
        lines.push(tr("admin_migration.result_issues_title", &[]));
        let start = result.issues.len().saturating_sub(10);
        lines.extend(result.issues[start..].iter().map(|issue| format!("• {issue}")));
    }
    lines.join("\n")
}
