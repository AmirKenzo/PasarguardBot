use pgb_core::i18n::tr;
use pgb_domain::models::Panels;
use pgb_services::Ctx;
use pgb_services::panels::feature_settings::{
    LOCATIONS_MODE_AUTO, LOCATIONS_MODE_HIDDEN, LOCATIONS_MODE_MANUAL, LOCATIONS_TEXT_MAX_LENGTH,
    get_manual_locations_text, locations_mode_label, plain_location,
};
use pgb_services::webapp::panel_settings::{
    panel_locations_mode, panel_node_prefixes, panel_show_prefixes_in_locations,
};
use pgb_telegram::format::escape_html;

use crate::keyboards::{InlineButton, InlineRows};

const PREVIEW_CHARS: usize = 600;

pub const DEFAULT_NODE_PREFIXES: [&str; 3] = ["LT -", "HYB -", "UL -"];

const MODE_BUTTONS: [(&str, &str); 3] = [
    (LOCATIONS_MODE_AUTO, "admin_panels.locations_auto_button"),
    (LOCATIONS_MODE_MANUAL, "admin_panels.locations_manual_button"),
    (LOCATIONS_MODE_HIDDEN, "admin_panels.locations_hidden_button"),
];

pub async fn build_locations_view(ctx: &Ctx, panel: &Panels) -> (String, InlineRows) {
    let code = panel.code;
    let mode = panel_locations_mode(panel);
    let manual = get_manual_locations_text(ctx, panel).await.trim().to_string();
    let manual_html = if manual.is_empty() {
        tr("admin_panels.locations_text_empty", &[])
    } else {
        let mut preview = plain_location(&manual);
        if preview.chars().count() > PREVIEW_CHARS {
            preview = format!("{}…", preview.chars().take(PREVIEW_CHARS).collect::<String>());
        }
        format!("<blockquote expandable>{}</blockquote>", escape_html(&preview))
    };
    let text = tr(
        "admin_panels.locations_menu",
        &[
            ("name", &escape_html(&panel.name)),
            ("mode", &locations_mode_label(&mode)),
            ("manual_text", &manual_html),
        ],
    );
    let mode_row = MODE_BUTTONS
        .iter()
        .map(|(key, label_key)| {
            let mark = if *key == mode { "✅ " } else { "" };
            InlineButton::inline(
                format!("{mark}{}", tr(label_key, &[])),
                format!("panel_locations_mode:{code}:{key}"),
            )
        })
        .collect();
    let mut buttons = vec![
        mode_row,
        vec![InlineButton::inline(
            tr("admin_panels.edit_locations_button", &[]),
            format!("panel_locations_edit:{code}"),
        )],
    ];
    if !manual.is_empty() {
        buttons.push(vec![
            InlineButton::inline(
                tr("admin_panels.preview_button", &[]),
                format!("panel_locations_preview:{code}"),
            ),
            InlineButton::inline(
                tr("admin_panels.clear_text_button", &[]),
                format!("panel_locations_clear:{code}"),
            ),
        ]);
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("panel_info:{code}"),
    )]);
    (text, buttons)
}

pub fn locations_edit_prompt(panel: &Panels) -> (String, InlineRows) {
    let text = tr(
        "admin_panels.locations_prompt",
        &[("name", &panel.name), ("max_length", &LOCATIONS_TEXT_MAX_LENGTH)],
    );
    (
        text,
        vec![vec![InlineButton::inline(
            tr("common.cancel", &[]),
            format!("panel_locations:{}", panel.code),
        )]],
    )
}

pub fn node_prefix_options(panel: &Panels) -> Vec<String> {
    let mut options: Vec<String> = DEFAULT_NODE_PREFIXES
        .iter()
        .map(|prefix| (*prefix).to_string())
        .collect();
    for prefix in panel_node_prefixes(panel) {
        if !options.contains(&prefix) {
            options.push(prefix);
        }
    }
    options
}

pub fn build_node_prefixes_view(panel: &Panels) -> (String, InlineRows) {
    let code = panel.code;
    let current = panel_node_prefixes(panel);
    let mut buttons: InlineRows = node_prefix_options(panel)
        .iter()
        .enumerate()
        .map(|(index, prefix)| {
            let mark = if current.contains(prefix) { "✅" } else { "☐" };
            vec![InlineButton::inline(
                format!("{mark} {prefix}"),
                format!("panel_node_prefix_toggle:{code}:{index}"),
            )]
        })
        .collect();
    buttons.push(vec![InlineButton::inline(
        tr("admin_panels.add_prefix_button", &[]),
        format!("panel_node_prefix_add_custom:{code}"),
    )]);
    let show_prefixes = panel_show_prefixes_in_locations(panel);
    buttons.push(vec![InlineButton::inline(
        if show_prefixes {
            tr("admin_panels.prefixes_shown_button", &[])
        } else {
            tr("admin_panels.prefixes_hidden_button", &[])
        },
        format!("panel_toggle_show_prefixes:{code}"),
    )]);
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("panel_info:{code}"),
    )]);

    let prefix_list = if current.is_empty() {
        tr("admin_panels.no_prefix_selected", &[])
    } else {
        current.join(", ")
    };
    let prefix_status = if show_prefixes {
        tr("admin_panels.prefixes_on", &[])
    } else {
        tr("admin_panels.prefixes_off", &[])
    };
    let text = tr(
        "admin_panels.node_prefixes",
        &[
            ("name", &panel.name),
            ("prefixes", &prefix_list),
            ("status", &prefix_status),
        ],
    );
    (text, buttons)
}

pub fn resolve_prefix_token(panel: &Panels, token: &str) -> Option<String> {
    let options = node_prefix_options(panel);
    if !token.is_empty()
        && token.chars().all(|c| c.is_ascii_digit())
        && let Ok(index) = token.parse::<usize>()
        && index < options.len()
    {
        return Some(options[index].clone());
    }
    (!token.is_empty()).then(|| token.to_string())
}
