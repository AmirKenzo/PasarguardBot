use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::db::json_truthy;
use pgb_domain::language::CHOICE_SETTING;
use pgb_domain::models::Settings;

use super::common::{build_telegram_button_style, styled_callback_button};
use super::home::stored_miniapp_mode;
use super::markup::{InlineButton, InlineRows};
use super::registry::static_text;

pub fn sts_txt(value: bool) -> &'static str {
    if value { "✅" } else { "❌" }
}

pub fn get_api_key_login_mode_text(mode: &str) -> &'static str {
    static_text(match mode {
        "all" => "settings_menu.api_login_all",
        "phone_verified" => "settings_menu.api_login_phone",
        "none" => "settings_menu.api_login_none",
        _ => "settings_menu.api_login_unknown",
    })
}

pub const MINIAPP_MODE_FLOW: [(&str, &str); 3] = [("off", "button"), ("button", "only"), ("only", "off")];

pub fn get_miniapp_mode_text(mode: Option<&str>) -> &'static str {
    static_text(match mode.filter(|mode| !mode.is_empty()).unwrap_or("off") {
        "button" => "settings_menu.miniapp_button",
        "only" => "settings_menu.miniapp_only",
        _ => "settings_menu.miniapp_off",
    })
}

#[derive(Debug, Clone, Copy)]
pub struct SettingsMenuItem {
    label_key: &'static str,
    pub attr: &'static str,
    pub default: bool,
    pub wide: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SettingsMenuSection {
    pub key: &'static str,
    title_key: &'static str,
    description_key: &'static str,
    pub items: &'static [SettingsMenuItem],
    pub columns: usize,
    pub separate_page: bool,
}

impl SettingsMenuItem {
    pub fn label(&self) -> &'static str {
        static_text(self.label_key)
    }
}

impl SettingsMenuSection {
    pub fn title(&self) -> &'static str {
        static_text(self.title_key)
    }

    pub fn description(&self) -> &'static str {
        static_text(self.description_key)
    }
}

const fn item(label_key: &'static str, attr: &'static str) -> SettingsMenuItem {
    SettingsMenuItem {
        label_key,
        attr,
        default: false,
        wide: false,
    }
}

const fn item_with(
    label_key: &'static str,
    attr: &'static str,
    default: bool,
    wide: bool,
) -> SettingsMenuItem {
    SettingsMenuItem {
        label_key,
        attr,
        default,
        wide,
    }
}

pub const SETTINGS_MENU_SECTIONS: [SettingsMenuSection; 7] = [
    SettingsMenuSection {
        key: "core",
        title_key: "settings_menu.core_title",
        description_key: "settings_menu.core_note",
        items: &[
            item_with("settings_menu.bot_mode", "bot_mode", true, false),
            item("settings_menu.sale_mode", "sale_mode"),
            item("settings_menu.single_panel_buy", "single_panel_buy_mode"),
            item("settings_menu.channel_lock", "channel_lock"),
            item_with("settings_menu.games", "games_mode", true, false),
            item_with("settings_menu.language_choice", CHOICE_SETTING, false, true),
            item_with("settings_menu.start_reaction", START_REACTION, true, true),
        ],
        columns: 3,
        separate_page: false,
    },
    SettingsMenuSection {
        key: "payments",
        title_key: "settings_menu.payments_title",
        description_key: "settings_menu.payments_note",
        items: &[
            item("settings_menu.manual_card", "pay_mode"),
            item("settings_menu.auto_card", "auto_cart"),
            item("settings_menu.crypto", "arz_mode"),
            item("settings_menu.stars", "cart_sta"),
            item("settings_menu.tonpays", "tonpays_enabled"),
            item_with("settings_menu.pay_phone", "pay_phone_verify", true, true),
        ],
        columns: 2,
        separate_page: true,
    },
    SettingsMenuSection {
        key: "service_purchase",
        title_key: "settings_menu.purchase_title",
        description_key: "settings_menu.purchase_note",
        items: &[
            item("settings_menu.extra_time", "extension_mode"),
            item("settings_menu.extra_volume", "upg_mode"),
            item("settings_menu.renewal", "tamdid_mode"),
            item("settings_menu.trial", "test_mode"),
            item_with("settings_menu.trial_phone", "test_phone_verify", true, true),
            item_with("settings_menu.admin_trial", "admin_unlimited_trial", false, true),
            item_with(
                "settings_menu.direct_pay_buy",
                "direct_pay_purchase_mode",
                false,
                true,
            ),
            item_with(
                "settings_menu.direct_pay_renew",
                "direct_pay_renew_mode",
                false,
                true,
            ),
        ],
        columns: 3,
        separate_page: true,
    },
    SettingsMenuSection {
        key: "reseller_sales",
        title_key: "settings_menu.reseller_title",
        description_key: "settings_menu.reseller_note",
        items: &[item("settings_menu.reseller_sale", "reseller_sale_mode")],
        columns: 1,
        separate_page: true,
    },
    SettingsMenuSection {
        key: "api_access",
        title_key: "settings_menu.api_title",
        description_key: "settings_menu.api_note",
        items: &[],
        columns: 1,
        separate_page: true,
    },
    SettingsMenuSection {
        key: "home_menu",
        title_key: "settings_menu.home_title",
        description_key: "settings_menu.home_note",
        items: &[
            item_with("settings_menu.profile", "profile_mode", true, false),
            item_with("settings_menu.help", "help_mode", true, false),
            item_with("settings_menu.support", "support_mode", true, false),
            item_with("settings_menu.advanced", "advanced_settings_mode", true, true),
            item_with("settings_menu.inline_home", "home_menu_inline_mode", false, true),
        ],
        columns: 2,
        separate_page: true,
    },
    SettingsMenuSection {
        key: "service_tools",
        title_key: "settings_menu.tools_title",
        description_key: "settings_menu.tools_note",
        items: &[
            item("settings_menu.qr", "qr_mode"),
            item("settings_menu.change_sub", "sub_mode"),
            item("settings_menu.other_links", "other_links_mode"),
            item("settings_menu.clients", "client_list_mode"),
            item("settings_menu.usage_chart", "usage_chart_mode"),
            item("settings_menu.change_link", "change_link_mode"),
            item("settings_menu.copy_link", "copy_link_mode"),
            item("settings_menu.transfer", "transfer_config_mode"),
            item("settings_menu.info", "info_mode"),
            item_with("settings_menu.delete_inactive", "del_service_mode", false, true),
        ],
        columns: 2,
        separate_page: true,
    },
];

pub const START_REACTION: &str = "start_reaction";

/// The start reaction switch lives in Redis, so it travels next to the settings row.
#[derive(Clone, Copy)]
pub struct SettingsView<'a> {
    pub settings: Option<&'a Settings>,
    pub start_reaction: bool,
}

fn primary() -> Option<ButtonStyle> {
    build_telegram_button_style(Some("primary"), None)
}

fn state_style(enabled: bool) -> Option<ButtonStyle> {
    build_telegram_button_style(Some(if enabled { "success" } else { "danger" }), None)
}

fn settings_header(title: &str) -> InlineButton {
    styled_callback_button(format!("━━ {title} ━━"), "no_action", primary())
}

pub fn get_settings_menu_section(section_key: Option<&str>) -> Option<&'static SettingsMenuSection> {
    let key = section_key.filter(|key| !key.is_empty())?;
    SETTINGS_MENU_SECTIONS.iter().find(|section| section.key == key)
}

pub fn get_settings_menu_item(attr: Option<&str>) -> Option<&'static SettingsMenuItem> {
    let attr = attr.filter(|attr| !attr.is_empty())?;
    SETTINGS_MENU_SECTIONS
        .iter()
        .flat_map(|section| section.items.iter())
        .find(|item| item.attr == attr)
}

pub fn get_settings_section_key_for_attr(attr: Option<&str>) -> Option<&'static str> {
    let attr = attr.filter(|attr| !attr.is_empty())?;
    let page_of = |key: &str| {
        get_settings_menu_section(Some(key))
            .filter(|section| section.separate_page)
            .map(|section| section.key)
    };
    match attr {
        "api_key_login_mode" => page_of("api_access"),
        _ => SETTINGS_MENU_SECTIONS
            .iter()
            .find(|section| section.items.iter().any(|item| item.attr == attr))
            .and_then(|section| section.separate_page.then_some(section.key)),
    }
}

pub fn get_settings_menu_text(section_key: Option<&str>) -> String {
    let Some(section) = get_settings_menu_section(section_key) else {
        return tr("settings_menu.menu", &[]);
    };
    tr(
        "settings_menu.section",
        &[("title", &section.title()), ("note", &section.description())],
    )
}

fn item_value(view: SettingsView<'_>, item: &SettingsMenuItem) -> bool {
    if item.attr == START_REACTION {
        return view.start_reaction;
    }
    view.settings
        .and_then(|settings| settings.get(item.attr))
        .map_or(item.default, |value| json_truthy(&value))
}

fn api_key_login_mode(settings: Option<&Settings>) -> String {
    settings
        .and_then(|settings| settings.get_str("api_key_login_mode"))
        .unwrap_or_else(|| "none".to_string())
}

fn miniapp_mode_label(settings: Option<&Settings>) -> String {
    tr(
        "settings_menu.miniapp_state",
        &[(
            "mode",
            &get_miniapp_mode_text(Some(stored_miniapp_mode(settings))),
        )],
    )
}

fn api_key_login_label(raw_mode: &str) -> String {
    tr(
        "settings_menu.api_login_state",
        &[("mode", &get_api_key_login_mode_text(raw_mode))],
    )
}

fn section_button(section: &SettingsMenuSection) -> InlineButton {
    styled_callback_button(
        section.title(),
        format!("settings_menu:{}", section.key),
        primary(),
    )
}

fn home_button() -> InlineButton {
    styled_callback_button(
        tr("settings_menu.sections_button", &[]),
        "settings_menu:home",
        primary(),
    )
}

fn page_neighbours(section_key: &str) -> Option<(Option<&'static str>, Option<&'static str>)> {
    let pages: Vec<&SettingsMenuSection> = SETTINGS_MENU_SECTIONS
        .iter()
        .filter(|section| section.separate_page)
        .collect();
    let index = pages.iter().position(|section| section.key == section_key)?;
    let previous = index.checked_sub(1).map(|i| pages[i].key);
    let next = pages.get(index + 1).map(|section| section.key);
    Some((previous, next))
}

fn nav_buttons(section_key: &str) -> Vec<InlineButton> {
    let Some((previous, next)) = page_neighbours(section_key) else {
        return vec![home_button()];
    };
    let mut row = Vec::new();
    if let Some(previous) = previous {
        row.push(styled_callback_button(
            tr("settings_menu.prev_section", &[]),
            format!("settings_menu:{previous}"),
            primary(),
        ));
    }
    row.push(home_button());
    if let Some(next) = next {
        row.push(styled_callback_button(
            tr("settings_menu.next_section", &[]),
            format!("settings_menu:{next}"),
            primary(),
        ));
    }
    row
}

fn toggle_button(view: SettingsView<'_>, item: &SettingsMenuItem) -> InlineButton {
    styled_callback_button(
        item.label(),
        format!("settings.{}", item.attr),
        state_style(item_value(view, item)),
    )
}

fn api_key_login_button(settings: Option<&Settings>) -> InlineButton {
    let raw_mode = api_key_login_mode(settings);
    styled_callback_button(
        api_key_login_label(&raw_mode),
        "settings.api_key_login_mode",
        state_style(raw_mode != "none"),
    )
}

fn miniapp_mode_button(settings: Option<&Settings>) -> InlineButton {
    styled_callback_button(
        miniapp_mode_label(settings),
        "settings.miniapp_mode",
        state_style(stored_miniapp_mode(settings) != "off"),
    )
}

fn grid<T>(section: &SettingsMenuSection, mut make: impl FnMut(&SettingsMenuItem) -> T) -> Vec<Vec<T>> {
    let columns = section.columns.max(1);
    let mut rows = Vec::new();
    let mut current = Vec::new();
    for item in section.items {
        let button = make(item);
        if item.wide {
            if !current.is_empty() {
                rows.push(std::mem::take(&mut current));
            }
            rows.push(vec![button]);
            continue;
        }
        current.push(button);
        if current.len() == columns {
            rows.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

fn append_section(rows: &mut InlineRows, view: SettingsView<'_>, section: &SettingsMenuSection) {
    rows.push(vec![settings_header(section.title())]);
    rows.extend(grid(section, |item| toggle_button(view, item)));
}

fn append_section_extras(rows: &mut InlineRows, view: SettingsView<'_>, key: &str) {
    match key {
        "core" => rows.push(vec![miniapp_mode_button(view.settings)]),
        "api_access" => rows.push(vec![api_key_login_button(view.settings)]),
        _ => {}
    }
}

pub fn create_buttons_settings(view: SettingsView<'_>, section_key: Option<&str>) -> InlineRows {
    tracing::debug!("Creating settings buttons");
    let mut buttons = Vec::new();
    if let Some(section) = get_settings_menu_section(section_key) {
        append_section(&mut buttons, view, section);
        append_section_extras(&mut buttons, view, section.key);
        buttons.push(nav_buttons(section.key));
        return buttons;
    }
    for section in &SETTINGS_MENU_SECTIONS {
        if section.separate_page {
            buttons.push(vec![section_button(section)]);
            continue;
        }
        append_section(&mut buttons, view, section);
        append_section_extras(&mut buttons, view, section.key);
    }
    buttons
}

fn rt(text: &str) -> tl::enums::RichText {
    let text: String = text.chars().filter(|c| !matches!(c, '*' | '`')).collect();
    tl::enums::RichText::TextPlain(tl::types::TextPlain { text })
}

fn rt_bold(text: &str) -> tl::enums::RichText {
    tl::enums::RichText::TextBold(Box::new(tl::types::TextBold { text: rt(text) }))
}

fn paragraph(text: tl::enums::RichText) -> tl::enums::PageBlock {
    tl::enums::PageBlock::Paragraph(tl::types::PageBlockParagraph { text })
}

fn divider() -> tl::enums::PageBlock {
    tl::enums::PageBlock::Divider
}

fn rich_style(primary: bool, danger: bool, success: bool) -> tl::enums::RichButtonStyle {
    tl::enums::RichButtonStyle::Style(tl::types::RichButtonStyle {
        bg_primary: primary,
        bg_danger: danger,
        bg_success: success,
        link: false,
    })
}

fn state_rich_style(enabled: bool) -> tl::enums::RichButtonStyle {
    rich_style(false, !enabled, enabled)
}

fn page_button(
    text: impl AsRef<str>,
    data: &str,
    style: tl::enums::RichButtonStyle,
) -> tl::enums::PageButton {
    tl::enums::PageButton::Button(tl::types::PageButton {
        text: rt(text.as_ref()),
        r#type: tl::enums::InlineButtonType::Callback(tl::types::InlineButtonTypeCallback {
            requires_password: false,
            data: data.as_bytes().to_vec(),
        }),
        style: Some(style),
    })
}

fn button_row(buttons: Vec<tl::enums::PageButton>) -> tl::enums::PageBlock {
    tl::enums::PageBlock::ButtonRow(tl::types::PageBlockButtonRow {
        align_left: false,
        align_center: false,
        align_right: false,
        buttons,
    })
}

fn rich_section_rows(view: SettingsView<'_>, section: &SettingsMenuSection) -> Vec<tl::enums::PageBlock> {
    grid(section, |item| {
        page_button(
            item.label(),
            &format!("settings.{}", item.attr),
            state_rich_style(item_value(view, item)),
        )
    })
    .into_iter()
    .map(button_row)
    .collect()
}

fn rich_extras(view: SettingsView<'_>, key: &str, blocks: &mut Vec<tl::enums::PageBlock>) {
    match key {
        "core" => blocks.push(button_row(vec![page_button(
            miniapp_mode_label(view.settings),
            "settings.miniapp_mode",
            state_rich_style(stored_miniapp_mode(view.settings) != "off"),
        )])),
        "api_access" => {
            let raw_mode = api_key_login_mode(view.settings);
            blocks.push(button_row(vec![page_button(
                api_key_login_label(&raw_mode),
                "settings.api_key_login_mode",
                state_rich_style(raw_mode != "none"),
            )]));
        }
        _ => {}
    }
}

fn rich_home_button() -> tl::enums::PageButton {
    page_button(
        tr("settings_menu.sections_button", &[]),
        "settings_menu:home",
        rich_style(true, false, false),
    )
}

fn rich_nav_rows(section_key: &str) -> Vec<tl::enums::PageBlock> {
    let Some((previous, next)) = page_neighbours(section_key) else {
        return vec![button_row(vec![rich_home_button()])];
    };
    let mut row = Vec::new();
    if let Some(previous) = previous {
        row.push(page_button(
            tr("settings_menu.prev_section", &[]),
            &format!("settings_menu:{previous}"),
            rich_style(true, false, false),
        ));
    }
    row.push(rich_home_button());
    if let Some(next) = next {
        row.push(page_button(
            tr("settings_menu.next_section", &[]),
            &format!("settings_menu:{next}"),
            rich_style(true, false, false),
        ));
    }
    vec![button_row(row)]
}

pub fn settings_menu_rich_blocks(
    view: SettingsView<'_>,
    section_key: Option<&str>,
) -> Vec<tl::enums::PageBlock> {
    let status_line = tr("settings_menu.states", &[]);

    if let Some(section) = get_settings_menu_section(section_key) {
        let mut blocks = vec![
            paragraph(rt_bold(section.title())),
            paragraph(rt(section.description())),
            paragraph(rt(&tr("settings_menu.section_hint", &[("states", &status_line)]))),
            divider(),
        ];
        blocks.extend(rich_section_rows(view, section));
        rich_extras(view, section.key, &mut blocks);
        blocks.push(divider());
        blocks.extend(rich_nav_rows(section.key));
        return blocks;
    }

    let mut blocks = vec![
        paragraph(rt_bold(&tr("settings_menu.title", &[]))),
        paragraph(rt(&tr("settings_menu.intro", &[]))),
        paragraph(rt(&status_line)),
        divider(),
    ];
    for section in &SETTINGS_MENU_SECTIONS {
        if section.separate_page {
            blocks.push(button_row(vec![page_button(
                section.title(),
                &format!("settings_menu:{}", section.key),
                rich_style(true, false, false),
            )]));
            continue;
        }
        blocks.push(paragraph(rt_bold(section.title())));
        blocks.extend(rich_section_rows(view, section));
        rich_extras(view, section.key, &mut blocks);
        blocks.push(divider());
    }
    blocks
}
