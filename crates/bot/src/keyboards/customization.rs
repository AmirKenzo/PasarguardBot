use pgb_core::i18n::{I18n, languages, tr};
use pgb_domain::models::KeyboardButton;
use pgb_domain::repo::keyboards;
use pgb_domain::texts::{ir_gateways, keyboard_button_default};
use pgb_services::Ctx;

use super::common::{keyboard_button_config, styled_callback_button};
use super::markup::{InlineButton, InlineRows};
use super::registry::{
    button_default, button_default_style, button_title, ir_gateway_button_key, style_label,
};

async fn keyboard_admin_button(ctx: &Ctx, key: &str, page: i64) -> InlineButton {
    let (default_style, default_icon) = button_default_style(key);
    let default = button_default(&ctx.app.i18n, key)
        .or_else(|| button_title(key))
        .unwrap_or(key);
    let (text, style) = keyboard_button_config(&ctx.app.db, key, default, default_style, default_icon).await;
    styled_callback_button(text, format!("edit_keyboard:{key}:{page}"), style)
}

fn keyboard_button_config_text(key: &str, button: Option<&KeyboardButton>, text_en: Option<&str>) -> String {
    let pretty = button_title(key).unwrap_or(key);
    let current_text = button
        .map(|b| b.button_text.clone())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| tr("button_editor.not_set", &[]));
    let text_en = match text_en.filter(|text| !text.is_empty()) {
        Some(text) => text.to_string(),
        None => match keyboard_button_default(I18n::global(), key, "en") {
            Some(text) => tr("button_editor.default_text", &[("text", &text)]),
            None => tr("button_editor.not_set", &[]),
        },
    };
    let current_style = style_label(button.and_then(|b| b.button_style.as_deref()))
        .map_or_else(|| tr("common.no_color", &[]), str::to_string);
    let current_icon = button
        .and_then(|b| b.button_icon)
        .filter(|icon| *icon != 0)
        .map_or_else(|| tr("common.none", &[]), |icon| icon.to_string());
    tr(
        "button_editor.config",
        &[
            ("title", &pretty),
            ("text", &current_text),
            ("text_en", &text_en),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn create_keyboard_button_config_submenu(key: &str, page: i64) -> InlineRows {
    // One language per button; a single-language bot keeps the plain wording.
    let single = languages().len() < 2;
    let mut rows: InlineRows = languages()
        .chunks(2)
        .map(|row| {
            row.iter()
                .map(|language| {
                    let title = if single {
                        tr("common.edit_button_text", &[])
                    } else {
                        tr("button_editor.edit_text_in", &[("language", &language.label())])
                    };
                    InlineButton::inline(
                        title,
                        format!("keyboard_btn_edit_text:{key}:{page}:{}", language.code),
                    )
                })
                .collect()
        })
        .collect();
    rows.extend([
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("keyboard_btn_color:{key}:{page}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("keyboard_btn_color:{key}:{page}:success"),
            ),
            InlineButton::inline(
                tr("common.color_red", &[]),
                format!("keyboard_btn_color:{key}:{page}:danger"),
            ),
            InlineButton::inline("—", format!("keyboard_btn_color:{key}:{page}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_emoji_icon", &[]),
            format!("keyboard_btn_icon:{key}:{page}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("keyboard_btn_icon_clear:{key}:{page}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("keyboard_page:{page}"),
        )],
    ]);
    rows
}

pub async fn create_keyboard_button_config_view(ctx: &Ctx, key: &str, page: i64) -> (String, InlineRows) {
    let cache = keyboards::button_cache(&ctx.app.db).await;
    (
        keyboard_button_config_text(key, cache.get(key), cache.label(key, "en")),
        create_keyboard_button_config_submenu(key, page),
    )
}

enum Line {
    Header(&'static str),
    Keys(Vec<String>),
}

fn keys(keys: &[&str]) -> Line {
    Line::Keys(keys.iter().map(|key| key.to_string()).collect())
}

fn header(text: &'static str) -> Line {
    Line::Header(text)
}

fn page_lines(page: i64) -> Vec<Line> {
    match page {
        1 => vec![
            header("button_editor.header_home"),
            keys(&["bt.menu_get_trial"]),
            keys(&["bt.menu_my_services", "bt.menu_buy_service"]),
            keys(&["bt.menu_my_resellers", "bt.menu_buy_reseller"]),
            keys(&["bt.menu_profile", "bt.menu_add_balance"]),
            keys(&["bt.menu_support", "bt.menu_uptime", "bt.menu_help"]),
            keys(&["bt.menu_advanced_settings"]),
            keys(&["bt.menu_admin_panel"]),
            header("button_editor.header_miniapp"),
            keys(&["bt.menu_miniapp"]),
            keys(&["bt.menu_miniapp_open"]),
        ],
        2 => vec![
            header("button_editor.header_services"),
            keys(&["in.ms.change_link", "in.ms.change_sub", "in.ms.copy_link"]),
            keys(&["in.ms.info"]),
            keys(&["in.ms.extra_volume", "in.ms.extend_time"]),
            keys(&["in.ms.extend_service"]),
            keys(&["in.ms.qrcode"]),
            keys(&["in.ms.transfer_config", "in.ms.other_links"]),
            keys(&["in.ms.show_clients"]),
            keys(&["in.ms.usage_chart"]),
            keys(&["in.ms.delete_service"]),
            keys(&["in.ms.back_to_services"]),
            header("button_editor.header_renewal"),
            keys(&["in.ms.renew.discount", "in.ms.renew.confirm"]),
            keys(&["in.ms.renew.back"]),
            header("button_editor.header_sub_links"),
            keys(&["in.ms.sub_links.prev", "in.ms.sub_links.next"]),
            keys(&["in.ms.sub_links.get_all", "in.ms.sub_links.back"]),
        ],
        3 => {
            let mut lines = vec![
                header("button_editor.header_balance"),
                keys(&["in.balance.crypto", "in.balance.manual"]),
                keys(&["in.balance.auto", "in.balance.referral"]),
                keys(&["in.balance.back_home"]),
                keys(&["in.balance.disabled"]),
                header("button_editor.header_gateways"),
                keys(&["in.balance.stars", "in.balance.tonpays"]),
            ];
            for gateway in ir_gateways() {
                lines.push(Line::Keys(vec![ir_gateway_button_key(&gateway.key)]));
            }
            lines.extend([
                header("button_editor.header_crypto"),
                keys(&["in.balance.trx", "in.balance.usdt"]),
                keys(&["in.balance.ton", "in.balance.crypto_back"]),
                header("button_editor.header_manual_card"),
                keys(&["in.balance.send_receipt", "in.balance.flow_cancel"]),
            ]);
            lines
        }
        4 => vec![
            header("button_editor.header_buy"),
            keys(&["in.buy.cancel", "in.buy.back"]),
            keys(&["in.buy.confirm", "in.buy.discount"]),
            keys(&["in.buy.topup"]),
            keys(&["in.buy.default_username", "in.buy.retry_username"]),
            keys(&["in.buy.custom"]),
            keys(&["in.buy.empty_list"]),
        ],
        5 => vec![
            header("button_editor.header_reseller"),
            keys(&["in.rs.show_creds", "in.rs.change_password"]),
            keys(&["in.rs.resume", "in.rs.pause"]),
            keys(&["in.rs.renew", "in.rs.usage_report"]),
            keys(&["in.rs.usage_cap", "in.rs.usage_cap_set"]),
            keys(&["in.rs.usage_cap_clear", "in.rs.delete"]),
            keys(&["in.rs.extra_days", "in.rs.extra_volume"]),
            keys(&["in.rs.buy_user_capacity", "in.rs.buy_random_username"]),
            keys(&["in.rs.delete_confirm", "in.rs.delete_final"]),
            keys(&["in.rs.chpwd_confirm"]),
        ],
        6 => vec![
            header("button_editor.header_bot_reseller"),
            keys(&["in.rs.buy_start"]),
            keys(&["in.brs.entry", "in.brs.my_entry"]),
            keys(&["in.brs.request", "in.brs.open_panel"]),
            keys(&["in.brs.back", "in.brs.back_list"]),
        ],
        _ => Vec::new(),
    }
}

pub async fn create_keyboard_buttons_admin_buttons(ctx: &Ctx, page: i64) -> InlineRows {
    let mut buttons: InlineRows = Vec::new();
    for line in page_lines(page) {
        match line {
            Line::Header(text) => buttons.push(vec![InlineButton::inline(tr(text, &[]), "no_action")]),
            Line::Keys(keys) => {
                let mut row = Vec::new();
                for key in &keys {
                    row.push(keyboard_admin_button(ctx, key, page).await);
                }
                buttons.push(row);
            }
        }
    }
    if (1..=6).contains(&page) {
        let mut navigation = Vec::new();
        if page > 1 {
            navigation.push(InlineButton::inline(
                tr("common.prev_page_button", &[]),
                format!("keyboard_page:{}", page - 1),
            ));
        }
        if page < 6 {
            navigation.push(InlineButton::inline(
                tr("button_editor.next_page_button", &[]),
                format!("keyboard_page:{}", page + 1),
            ));
        }
        buttons.push(navigation);
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        "back_to_admin_panel",
    )]);
    buttons
}
