use pgb_core::i18n::tr;
use pgb_domain::models::Panels;
use pgb_panel::PanelType;
use pgb_services::panels::config_import::{self, ImportRow, ImportView, MAX_DAYS};
use pgb_telegram::format::escape_html;

use super::service::{ignore_not_modified, load_panel};
use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::{InlineButton, InlineRows};

const PER_PAGE: usize = 10;
const NAMES_SHOWN: usize = 5;

fn row_line(row: &ImportRow) -> String {
    let owner = if !row.started {
        tr("config_import.not_started", &[])
    } else {
        match &row.name {
            Some(name) => escape_html(&name.chars().take(32).collect::<String>()),
            None => tr("config_import.started", &[]),
        }
    };
    let key = if row.config.approved {
        "config_import.row_approved"
    } else {
        "config_import.row_new"
    };
    tr(
        key,
        &[
            ("config", &escape_html(&row.config.username)),
            ("id", &row.config.telegram_id),
            ("owner", &owner),
        ],
    )
}

fn names(all: &[String]) -> String {
    let shown = all
        .iter()
        .take(NAMES_SHOWN)
        .map(|name| format!("<code>{}</code>", escape_html(name)))
        .collect::<Vec<_>>()
        .join(", ");
    if all.len() > NAMES_SHOWN {
        format!("{shown}, …")
    } else {
        shown
    }
}

fn view_text(panel: &Panels, view: &ImportView) -> String {
    let report = &view.report;
    let status = if view.enabled {
        "config_import.on"
    } else {
        "config_import.off"
    };
    let how_it_works = match panel.kind() {
        PanelType::Xui => "config_import.xui_how_it_works",
        _ => "config_import.how_it_works",
    };
    let mut lines = vec![tr(
        "config_import.summary",
        &[
            ("panel", &escape_html(&panel.name)),
            ("status", &tr(status, &[])),
            ("total", &report.total),
            ("in_bot", &report.in_bot),
            ("new", &view.new),
            ("waiting", &view.waiting),
        ],
    )];
    let mut note = |key: &str, count: usize, list: &[String]| {
        if count > 0 {
            lines.push(tr(key, &[("count", &count), ("names", &names(list))]));
        }
    };
    note("config_import.without_id", report.without_id, &[]);
    note("config_import.bad_id", report.bad_id.len(), &report.bad_id);
    note(
        "config_import.other_owner",
        report.other_owner.len(),
        &report.other_owner,
    );
    note("config_import.expired", report.expired, &[]);
    note("config_import.unusable_name", report.unusable_name, &[]);
    if !view.rows.is_empty() {
        lines.push(String::new());
        lines.extend(view.rows.iter().map(row_line));
    }
    lines.push(String::new());
    lines.push(if view.new > 0 {
        tr("config_import.check_first", &[])
    } else {
        tr(how_it_works, &[("days", &MAX_DAYS)])
    });
    lines.join("\n")
}

fn view_buttons(code: i64, view: &ImportView) -> InlineRows {
    let mut rows: InlineRows = Vec::new();
    if view.new > 0 {
        rows.push(vec![InlineButton::inline(
            tr("config_import.approve_button", &[("count", &view.new)]),
            format!("panel_config_import_ok:{code}:{}", view.last_id),
        )]);
    } else if !view.enabled {
        rows.push(vec![InlineButton::inline(
            tr("config_import.start_button", &[]),
            format!("panel_config_import_ok:{code}:0"),
        )]);
    }
    let mut pages = Vec::new();
    if view.page > 0 {
        pages.push(InlineButton::inline(
            "◀️",
            format!("panel_config_import:{code}:{}", view.page - 1),
        ));
    }
    if view.pages > 1 {
        pages.push(InlineButton::inline(
            format!("{}/{}", view.page + 1, view.pages),
            format!("panel_config_import:{code}:{}", view.page),
        ));
    }
    if view.page + 1 < view.pages {
        pages.push(InlineButton::inline(
            "▶️",
            format!("panel_config_import:{code}:{}", view.page + 1),
        ));
    }
    if !pages.is_empty() {
        rows.push(pages);
    }
    let mut actions = vec![InlineButton::inline(
        tr("config_import.refresh_button", &[]),
        format!("panel_config_import:{code}"),
    )];
    if view.enabled {
        actions.push(InlineButton::inline(
            tr("config_import.stop_button", &[]),
            format!("panel_config_import_off:{code}"),
        ));
    }
    rows.push(actions);
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("panel_info:{code}"),
    )]);
    rows
}

pub async fn show_config_import(event: &CallbackEvent, panel: &Panels, page: usize) -> HandlerResult {
    if !panel.kind().supports_config_import() {
        return Ok(());
    }
    match config_import::view(event.ctx(), panel, page, PER_PAGE).await {
        Ok(view) => {
            let buttons = view_buttons(panel.code, &view);
            ignore_not_modified(event.edit(view_text(panel, &view)).html().buttons(buttons).await)?;
        }
        Err(err) => {
            tracing::warn!("config import view of panel {} failed: {err:#}", panel.code);
            event.answer_alert(tr("config_import.panel_failed", &[])).await?;
        }
    }
    Ok(())
}

pub async fn approve_config_import(event: &CallbackEvent, panel: &Panels, last_id: i64) -> HandlerResult {
    if !panel.kind().supports_config_import() {
        return Ok(());
    }
    let text = match config_import::approve(event.ctx(), panel, last_id).await {
        Ok(added) => tr("config_import.approved", &[("count", &added)]),
        Err(err) => {
            tracing::warn!("config import of panel {} is tried again: {err:#}", panel.code);
            tr("config_import.panel_failed", &[])
        }
    };
    event.answer_alert(text).await?;
    show_updated(event, panel.code).await
}

pub async fn stop_config_import(event: &CallbackEvent, panel: &Panels) -> HandlerResult {
    config_import::stop(event.ctx(), panel.code).await?;
    event.answer_alert(tr("config_import.stopped", &[])).await?;
    show_updated(event, panel.code).await
}

async fn show_updated(event: &CallbackEvent, code: i64) -> HandlerResult {
    if let Some(panel) = load_panel(event.ctx(), code).await? {
        show_config_import(event, &panel, 0).await?;
    }
    Ok(())
}
