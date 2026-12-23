use crate::keyboards::markup::{InlineButton, InlineRows};
use pgb_core::i18n::tr;

use super::states::{STATS_PREFIX, period_label};

fn inline_btn(label: impl Into<String>, data: String) -> InlineButton {
    InlineButton::inline(label, data)
}

fn period_btn(key: &str, active: &str, section: &str) -> InlineButton {
    let mut label = period_label(key);
    if key == active {
        label = format!("• {label}");
    }
    inline_btn(label, format!("{STATS_PREFIX}{section}:{key}"))
}

pub fn period_buttons(section: &str, active: &str) -> InlineRows {
    let row = |keys: &[&str]| -> Vec<InlineButton> {
        keys.iter().map(|key| period_btn(key, active, section)).collect()
    };
    vec![
        row(&["1d", "2d", "3d", "4d"]),
        row(&["5d", "6d", "7d"]),
        row(&["1m", "2m", "3m", "all"]),
        vec![inline_btn(tr("common.back", &[]), format!("{STATS_PREFIX}main"))],
    ]
}

pub fn main_menu_buttons() -> InlineRows {
    let p = STATS_PREFIX;
    vec![
        vec![
            inline_btn(tr("admin_stats.revenue_button", &[]), format!("{p}revenue:1d")),
            inline_btn(tr("admin_stats.top_button", &[]), format!("{p}top:today")),
        ],
        vec![inline_btn(
            tr("admin_stats.services_button", &[]),
            format!("{p}services:1d"),
        )],
        vec![inline_btn(
            tr("admin_stats.system_button", &[]),
            format!("{p}system"),
        )],
        vec![inline_btn(
            tr("admin_stats.refresh_button", &[]),
            format!("{p}refresh"),
        )],
    ]
}

pub fn top_buttons(view: &str) -> InlineRows {
    let p = STATS_PREFIX;
    let row = |views: &[&str]| -> Vec<InlineButton> {
        views
            .iter()
            .map(|key| {
                let mark = if *key == view { "• " } else { "" };
                let title = tr(&format!("admin_stats.tab_{key}"), &[]);
                inline_btn(format!("{mark}{title}"), format!("{p}top:{key}"))
            })
            .collect()
    };
    vec![
        row(&["today", "spend"]),
        row(&["recharge", "config"]),
        vec![inline_btn(tr("common.back", &[]), format!("{p}main"))],
    ]
}

pub fn system_buttons() -> InlineRows {
    let p = STATS_PREFIX;
    vec![vec![
        inline_btn(
            tr("admin_stats.refresh_button", &[]),
            format!("{p}system:refresh"),
        ),
        inline_btn(tr("common.back", &[]), format!("{p}main")),
    ]]
}
