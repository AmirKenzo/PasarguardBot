use pgb_core::i18n::tr;
use pgb_core::i18n::{language_label, languages};
use pgb_domain::repo::bot_texts;
use pgb_domain::texts::default_bot_text;
use pgb_services::Ctx;
use pgb_services::theme::catalog::{catalog_entry, text_keys_config, text_sections};
use pgb_telegram::format::{custom, html};
use serde_json::Value;

use super::markup::{InlineButton, InlineRows};

pub fn render_stored_text_html(value: Option<&str>) -> String {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return String::new();
    };
    custom::parse(value)
        .and_then(|(text, entities)| html::unparse(&text, &entities))
        .unwrap_or_else(|_| value.to_string())
}

fn section_label(key: &str) -> (String, String) {
    text_sections()
        .iter()
        .find(|section| section.key == key)
        .map_or_else(
            || (key.to_string(), "📝".to_string()),
            |section| {
                (
                    section.name.clone().unwrap_or_default(),
                    section.icon.clone().unwrap_or_default(),
                )
            },
        )
}

fn page_count(total: usize, per_page: usize) -> i64 {
    total.div_ceil(per_page.max(1)) as i64
}

fn page_slice<T>(items: &[T], page: i64, per_page: usize) -> &[T] {
    let start = usize::try_from(page - 1).unwrap_or(0).saturating_mul(per_page);
    let start = start.min(items.len());
    let end = start.saturating_add(per_page).min(items.len());
    &items[start..end]
}

pub fn create_text_sections_buttons(page: i64, per_page: usize) -> InlineRows {
    let sections = text_sections();
    let num_pages = page_count(sections.len(), per_page);
    let mut buttons = vec![vec![InlineButton::inline(
        tr("text_editor.sections_header", &[]),
        "no_action",
    )]];
    for section in page_slice(sections, page, per_page) {
        buttons.push(vec![InlineButton::inline(
            format!(
                "{} {}",
                section.icon.as_deref().unwrap_or_default(),
                section.name.as_deref().unwrap_or_default()
            ),
            format!("text_section:{}:1", section.key),
        )]);
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(InlineButton::inline(
            tr("common.prev_page_button", &[]),
            format!("text_sections_page:{}", page - 1),
        ));
    }
    if page < num_pages {
        navigation.push(InlineButton::inline(
            tr("common.next_page_button", &[]),
            format!("text_sections_page:{}", page + 1),
        ));
    }
    if !navigation.is_empty() {
        buttons.push(navigation);
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        "back_to_admin_panel",
    )]);
    buttons
}

pub fn create_text_keys_buttons(section: &str, page: i64, per_page: usize, sections_page: i64) -> InlineRows {
    if !text_sections().iter().any(|s| s.key == section) {
        return vec![vec![InlineButton::inline(
            tr("text_editor.invalid_section", &[]),
            format!("text_sections_page:{sections_page}"),
        )]];
    }
    let keys = text_keys_config(section);
    let num_pages = page_count(keys.len(), per_page);
    let (name, icon) = section_label(section);
    let mut buttons = vec![vec![InlineButton::inline(
        format!("{icon} ━━━━ {name} ━━━━"),
        "no_action",
    )]];
    for definition in page_slice(keys, page, per_page) {
        buttons.push(vec![InlineButton::inline(
            format!("✏️ {}", definition.title.as_deref().unwrap_or_default()),
            format!("edit_text:{}", definition.key),
        )]);
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(InlineButton::inline(
            tr("common.prev_page_button", &[]),
            format!("text_keys_page:{section}:{}:{sections_page}", page - 1),
        ));
    }
    if page < num_pages {
        navigation.push(InlineButton::inline(
            tr("common.next_page_button", &[]),
            format!("text_keys_page:{section}:{}:{sections_page}", page + 1),
        ));
    }
    if !navigation.is_empty() {
        buttons.push(navigation);
    }
    buttons.push(vec![InlineButton::inline(
        tr("text_editor.back_to_sections", &[]),
        format!("text_sections_page:{sections_page}"),
    )]);
    buttons
}

pub fn create_language_select_buttons(
    key: &str,
    sections_page: i64,
    section_key: Option<&str>,
) -> InlineRows {
    let back = match section_key.filter(|key| !key.is_empty()) {
        Some(section) => format!("text_section:{section}:1:{sections_page}"),
        None => format!("text_sections_page:{sections_page}"),
    };
    let mut rows: InlineRows = languages()
        .iter()
        .map(|language| {
            vec![InlineButton::inline(
                language.label(),
                format!("edit_text:{key}:{}:{sections_page}", language.code),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(tr("common.back", &[]), back)]);
    rows
}

pub async fn build_edit_text_view(
    ctx: &Ctx,
    key: &str,
    lang_code: &str,
    sections_page: i64,
    current_value: Option<String>,
) -> (String, InlineRows) {
    let stored = bot_texts::get_bot_text(&ctx.app.db, key, Some(lang_code)).await;
    let current_value = current_value.or_else(|| stored.as_ref().map(|row| row.value.clone()));
    let banner_url = stored.as_ref().and_then(|row| row.banner_url.clone());
    let banner_position = stored.as_ref().and_then(|row| row.banner_position.clone());

    let entry = catalog_entry(key);
    let pretty = entry.map_or(key, |entry| entry.title.as_str());
    let section_key = entry.map(|entry| entry.section.as_str());

    let placeholder_info = match entry.map(|entry| &entry.placeholders) {
        Some(placeholders) if !placeholders.is_empty() => {
            let list = placeholders
                .iter()
                .map(|(name, desc)| {
                    let desc = match desc {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    format!("• <code>{{{name}}}</code>: {desc}")
                })
                .collect::<Vec<_>>()
                .join("\n");
            tr("text_editor.placeholders", &[("list", &list)])
        }
        _ => tr("text_editor.no_placeholders", &[]),
    };

    let banner_info = match banner_url.as_deref().filter(|url| !url.is_empty()) {
        Some(url) => {
            let position = match banner_position.as_deref() {
                Some("top") => tr("text_editor.banner_top", &[]),
                Some("bottom") => tr("text_editor.banner_bottom", &[]),
                _ => tr("text_editor.banner_unset", &[]),
            };
            tr("text_editor.banner", &[("url", &url), ("position", &position)])
        }
        None => tr("text_editor.no_banner", &[]),
    };

    let lang_label = language_label(lang_code);
    let ask = tr("text_editor.ask", &[("title", &pretty)]);
    let preview = match current_value.filter(|value| !value.is_empty()) {
        Some(value) => tr(
            "text_editor.current",
            &[
                ("language", &lang_label),
                ("text", &render_stored_text_html(Some(&value))),
                ("banner", &banner_info),
                ("placeholders", &placeholder_info),
                ("ask", &ask),
            ],
        ),
        None => match default_bot_text(&ctx.app.i18n, key, Some(lang_code)).filter(|value| !value.is_empty())
        {
            Some(default) => tr(
                "text_editor.default_shown",
                &[
                    ("language", &lang_label),
                    ("text", &render_stored_text_html(Some(&default))),
                    ("banner", &banner_info),
                    ("placeholders", &placeholder_info),
                    ("ask", &ask),
                ],
            ),
            None => tr(
                "text_editor.nothing_set",
                &[
                    ("banner", &banner_info),
                    ("placeholders", &placeholder_info),
                    ("ask", &ask),
                ],
            ),
        },
    };

    let back = match section_key {
        Some(section) => format!("text_section:{section}:1:{sections_page}"),
        None => format!("text_sections_page:{sections_page}"),
    };
    let buttons = vec![
        vec![InlineButton::inline(
            tr("text_editor.change_banner_button", &[]),
            format!("edit_banner_url:{key}:{lang_code}:{sections_page}"),
        )],
        vec![InlineButton::inline(
            tr("text_editor.reset_button", &[]),
            format!("reset_text:{key}:{lang_code}:{sections_page}"),
        )],
        vec![InlineButton::inline(tr("common.back", &[]), back)],
    ];
    (preview, buttons)
}
