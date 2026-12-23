use pgb_core::i18n::{fa_with, tr};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Display;

use pgb_core::Db;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::models::KeyboardButton;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::{keyboards, plans};

use crate::keyboards::common::{
    icon_display_label, stored_button_style, style_display_label, styled_callback_button,
};
use crate::keyboards::markup::{InlineButton, InlineRows};

pub fn duration_keyboard_key(panel_code: impl Display + Sync, duration: i64) -> String {
    format!("in.duration:{panel_code}:{duration}")
}

pub fn duration_keyboard_key_prefix(panel_code: impl Display + Sync) -> String {
    format!("in.duration:{panel_code}:")
}

pub fn parse_duration_from_keyboard_key(button_key: &str, panel_code: impl Display + Sync) -> Option<i64> {
    let prefix = duration_keyboard_key_prefix(panel_code);
    let suffix = button_key.strip_prefix(prefix.as_str())?;
    pgb_telegram::format::pystr::py_int_str(suffix)
}

pub async fn get_orphan_duration_values(
    db: &Db,
    panel_code: i64,
    active_durations: Option<&HashSet<i64>>,
) -> Vec<i64> {
    let fetched;
    let active_durations = match active_durations {
        Some(active) => active,
        None => {
            fetched = plans::get_unique_durations(db, panel_code)
                .await
                .into_iter()
                .collect::<HashSet<i64>>();
            &fetched
        }
    };
    let stored = keyboards::get_buttons_by_key_prefix(db, &duration_keyboard_key_prefix(panel_code)).await;
    stored
        .iter()
        .filter_map(|button| parse_duration_from_keyboard_key(&button.button_key, panel_code))
        .filter(|duration| !active_durations.contains(duration))
        .collect::<BTreeSet<i64>>()
        .into_iter()
        .collect()
}

pub async fn cleanup_duration_button_after_plan_delete(db: &Db, panel_code: i64, duration: i64) -> bool {
    let remaining = plans::get_unique_durations(db, panel_code).await;
    if remaining.contains(&duration) {
        return false;
    }
    keyboards::delete_button(db, &duration_keyboard_key(panel_code, duration)).await
}

pub async fn cleanup_all_orphan_duration_buttons(db: &Db, panel_code: i64) -> i64 {
    let mut deleted = 0;
    for duration in get_orphan_duration_values(db, panel_code, None).await {
        if keyboards::delete_button(db, &duration_keyboard_key(panel_code, duration)).await {
            deleted += 1;
        }
    }
    deleted
}

pub async fn build_manage_duration_buttons_view(db: &Db, panel_code: i64) -> (String, InlineRows) {
    let active_durations = plans::get_unique_durations(db, panel_code).await;
    let active_set: HashSet<i64> = active_durations.iter().copied().collect();
    let orphan_durations = get_orphan_duration_values(db, panel_code, Some(&active_set)).await;

    let mut lines = vec![
        tr("duration_buttons.title", &[("code", &panel_code)]),
        String::new(),
    ];
    let mut rows: InlineRows = Vec::new();

    if active_durations.is_empty() {
        lines.push(tr("duration_buttons.no_plans", &[]));
    } else {
        lines.push(tr("duration_buttons.with_plans", &[]));
        for &duration in &active_durations {
            rows.push(vec![
                build_duration_inline_button(
                    db,
                    panel_code,
                    duration,
                    format!("edit_duration_display:{panel_code}:{duration}"),
                    "buy",
                )
                .await,
            ]);
        }
    }

    if !orphan_durations.is_empty() {
        lines.push(String::new());
        lines.push(tr(
            "duration_buttons.without_plans",
            &[("count", &orphan_durations.len())],
        ));
        for &duration in &orphan_durations {
            let button = keyboards::get_button(db, &duration_keyboard_key(panel_code, duration)).await;
            let label = match &button {
                Some(button) if !button.button_text.is_empty() => py_strip(&button.button_text).to_string(),
                _ => tr("duration_buttons.days_label", &[("days", &duration)]),
            };
            rows.push(vec![InlineButton::inline(
                tr("duration_buttons.delete_button", &[("label", &label)]),
                format!("delete_orphan_duration:{panel_code}:{duration}"),
            )]);
        }
        rows.push(vec![InlineButton::inline(
            tr("duration_buttons.cleanup_button", &[]),
            format!("CleanupOrphanDurationButtons_{panel_code}"),
        )]);
    }

    lines.push(String::new());
    lines.push(tr("duration_buttons.hint", &[]));
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("ManagePlans_{panel_code}"),
    )]);
    (lines.join("\n"), rows)
}

pub async fn ensure_duration_button_record(db: &Db, panel_code: impl Display + Sync, duration: i64) {
    let key = duration_keyboard_key(&panel_code, duration);
    if keyboards::get_button(db, &key).await.is_none() {
        keyboards::set_button_text(
            db,
            &key,
            &build_default_duration_button_text(duration, "buy"),
            Some(&fa_with(
                "duration_buttons.record_note",
                &[("days", &duration), ("code", &panel_code)],
            )),
        )
        .await;
    }
}

pub fn build_default_duration_button_text(duration: i64, context: &str) -> String {
    let prefix = if context == "buy" { "📅" } else { "⏰" };
    tr(
        "duration_buttons.default_text",
        &[("prefix", &prefix), ("days", &duration)],
    )
}

async fn duration_button_config(
    db: &Db,
    panel_code: impl Display + Sync,
    duration: i64,
    context: &str,
) -> (String, Option<ButtonStyle>) {
    let key = duration_keyboard_key(panel_code, duration);
    let button = keyboards::get_button(db, &key).await;
    let default = build_default_duration_button_text(duration, context);
    let text = keyboards::get_button_text(db, &key, Some(&default)).await;
    (text, stored_button_style(button.as_ref()))
}

pub async fn build_duration_inline_button(
    db: &Db,
    panel_code: impl Display + Sync,
    duration: i64,
    callback_data: impl Into<Vec<u8>>,
    context: &str,
) -> InlineButton {
    let (text, style) = duration_button_config(db, panel_code, duration, context).await;
    styled_callback_button(text, callback_data, style)
}

pub async fn build_duration_selection_button_rows(
    db: &Db,
    panel_code: impl Display + Sync,
    group_durations: &[i64],
    context: &str,
    make_callback: &(dyn Fn(i64) -> String + Sync),
    back_row: Vec<InlineButton>,
) -> InlineRows {
    let mut durations = group_durations.to_vec();
    durations.sort();
    let mut rows: InlineRows = Vec::new();
    for chunk in durations.chunks(2) {
        let mut row = Vec::with_capacity(chunk.len());
        for &duration in chunk {
            row.push(
                build_duration_inline_button(db, &panel_code, duration, make_callback(duration), context)
                    .await,
            );
        }
        rows.push(row);
    }
    rows.push(back_row);
    rows
}

pub fn duration_display_config_text(
    panel_code: impl Display + Sync,
    duration: i64,
    button_obj: Option<&KeyboardButton>,
) -> String {
    let current_text = match button_obj {
        Some(button) if !button.button_text.is_empty() => button.button_text.clone(),
        _ => build_default_duration_button_text(duration, "buy"),
    };
    let current_style = style_display_label(button_obj.and_then(|button| button.button_style.as_deref()));
    let current_icon = icon_display_label(button_obj.and_then(|button| button.button_icon));
    tr(
        "duration_buttons.display_config",
        &[
            ("code", &panel_code),
            ("days", &duration),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn create_duration_display_config_submenu(panel_code: impl Display + Sync, duration: i64) -> InlineRows {
    let id = format!("{panel_code}:{duration}");
    vec![
        vec![InlineButton::inline(
            tr("common.edit_button_text", &[]),
            format!("duration_btn_edit_text:{id}"),
        )],
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("duration_btn_color:{id}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("duration_btn_color:{id}:success"),
            ),
            InlineButton::inline(
                tr("common.color_red", &[]),
                format!("duration_btn_color:{id}:danger"),
            ),
            InlineButton::inline("—", format!("duration_btn_color:{id}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_emoji_icon", &[]),
            format!("duration_btn_icon:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("duration_btn_icon_clear:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.reset_settings", &[]),
            format!("duration_btn_display_reset:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("ManageDurationButtons_{panel_code}"),
        )],
    ]
}
