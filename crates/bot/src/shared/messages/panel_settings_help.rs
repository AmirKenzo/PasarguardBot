use pgb_core::i18n::tr;
use pgb_domain::models::Panels;

use crate::keyboards::common::glass_inline_button;
use crate::keyboards::markup::InlineRows;

const PANEL_SETTINGS_HELP_PAGES: [&str; 3] = ["panel_help.page_1", "panel_help.page_2", "panel_help.page_3"];

pub fn panel_settings_help_page_count() -> usize {
    PANEL_SETTINGS_HELP_PAGES.len()
}

fn clamp_page(page: i64) -> usize {
    let last = panel_settings_help_page_count() as i64 - 1;
    page.min(last).max(0) as usize
}

pub fn build_panel_settings_help_text(panel: &Panels, page: i64) -> String {
    let body = tr(PANEL_SETTINGS_HELP_PAGES[clamp_page(page)], &[]);
    tr(
        "panel_help.page",
        &[("name", &panel.name), ("code", &panel.code), ("text", &body)],
    )
}

pub fn build_panel_settings_help_buttons(panel_code: &str, page: i64) -> InlineRows {
    let total = panel_settings_help_page_count();
    let page = clamp_page(page);
    let mut rows = InlineRows::new();

    let mut nav = Vec::new();
    if page > 0 {
        nav.push(glass_inline_button(
            &tr("panel_help.prev_button", &[]),
            format!("panel_settings_help:{panel_code}:{}", page - 1),
        ));
    }
    if page < total - 1 {
        nav.push(glass_inline_button(
            &tr("panel_help.next_button", &[]),
            format!("panel_settings_help:{panel_code}:{}", page + 1),
        ));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }

    rows.push(vec![glass_inline_button(
        &tr("panel_help.back_button", &[]),
        format!("panel_info:{panel_code}"),
    )]);
    rows
}
