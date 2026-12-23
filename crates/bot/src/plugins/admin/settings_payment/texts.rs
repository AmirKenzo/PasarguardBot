use pgb_core::i18n::tr;
use pgb_domain::models::{ManualAutoApproveRule, ManualCard, Settings};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_services::payments::support::{py_int, py_str, setting};

pub fn sval(settings: &Settings, key: &str) -> String {
    py_str(&setting(settings, key))
}

pub fn sint(settings: &Settings, key: &str) -> i64 {
    py_int(&setting(settings, key)).unwrap_or(0)
}

fn active_label(settings: &Settings, key: &str) -> String {
    if settings.flag(key) {
        tr("admin_payment.enabled", &[])
    } else {
        tr("admin_payment.disabled", &[])
    }
}

pub fn mask_secret(value: Option<&str>) -> String {
    let key: Vec<char> = value.unwrap_or_default().trim().chars().collect();
    if key.is_empty() {
        return String::new();
    }
    if key.len() <= 8 {
        return "***".to_string();
    }
    let head: String = key[..4].iter().collect();
    let tail: String = key[key.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

pub const CARD_VISIBILITY_ALL: &str = "all";
pub const CARD_VISIBILITY_SAFE_MODE: &str = "safe_mode";

pub fn manual_card_safe_mode_only(settings: Option<&Settings>) -> bool {
    settings
        .and_then(|settings| settings.get_str("manual_card_visibility"))
        .as_deref()
        == Some(CARD_VISIBILITY_SAFE_MODE)
}

pub fn auto_card_safe_mode_only(settings: &Settings) -> bool {
    settings.get_str("auto_card_visibility").as_deref() != Some(CARD_VISIBILITY_ALL)
}

fn manual_card_status_lines(settings: &Settings, random_mode_status: &str) -> String {
    let audience = if manual_card_safe_mode_only(Some(settings)) {
        tr("admin_payment.audience_safe_mode", &[])
    } else {
        tr("admin_payment.audience_everyone", &[])
    };
    let hint = if settings.flag("pay_mode") {
        String::new()
    } else {
        tr("admin_payment.manual_card_button_off_hint", &[])
    };
    tr(
        "admin_payment.manual_card_status",
        &[
            ("button_status", &active_label(settings, "pay_mode")),
            ("random_mode", &random_mode_status),
            ("audience", &audience),
            ("hint", &hint),
        ],
    )
}

pub fn gateway_settings_message(manual_info: &str, random_mode_status: &str, settings: &Settings) -> String {
    tr(
        "admin_payment.gateway_menu",
        &[
            ("card", &manual_info),
            (
                "card_status",
                &manual_card_status_lines(settings, random_mode_status),
            ),
        ],
    )
}

pub fn gateway_settings_back_message(
    active: Option<&ManualCard>,
    random_mode_status: &str,
    settings: &Settings,
) -> String {
    let not_set = tr("admin_payment.card_value_not_set", &[]);
    let name = active
        .map(|card| card.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(&not_set);
    let number = active
        .map(|card| card.number.as_str())
        .filter(|number| !number.is_empty())
        .unwrap_or(&not_set);
    tr(
        "admin_payment.gateway_menu_card",
        &[
            ("name", &name),
            ("number", &number),
            (
                "card_status",
                &manual_card_status_lines(settings, random_mode_status),
            ),
        ],
    )
}

pub fn manual_card_info(active: Option<&ManualCard>) -> String {
    match active {
        Some(card) => tr(
            "admin_payment.manual_card_info",
            &[("name", &card.name), ("number", &card.number)],
        ),
        None => tr("admin_payment.card_not_registered", &[]),
    }
}

pub fn bonus_settings_header(settings: &Settings) -> String {
    tr(
        "admin_payment.bonus_menu",
        &[
            ("manual_percent", &sval(settings, "manual_bonus_percent")),
            ("manual_status", &active_label(settings, "manual_bonus_enabled")),
            ("auto_percent", &sval(settings, "auto_bonus_percent")),
            ("auto_status", &active_label(settings, "auto_bonus_enabled")),
            ("crypto_percent", &sval(settings, "crypto_bonus_percent")),
            ("crypto_status", &active_label(settings, "crypto_bonus_enabled")),
            ("stars_percent", &sval(settings, "stars_bonus_percent")),
            ("stars_status", &active_label(settings, "stars_bonus_enabled")),
        ],
    )
}

pub fn maar_menu_header(master_status: &str) -> String {
    tr("admin_payment.rules_menu", &[("master_status", &master_status)])
}

fn max_text(rule: &ManualAutoApproveRule) -> String {
    rule.max_successful_tx
        .map_or_else(|| "∞".to_string(), |max| max.to_string())
}

pub fn maar_range(rule: &ManualAutoApproveRule) -> String {
    format!("{}–{}", rule.min_successful_tx, max_text(rule))
}

pub fn maar_delay(rule: &ManualAutoApproveRule) -> String {
    if rule.auto_approve_delay_minutes <= 0 {
        tr("admin_payment.rule_manual_only", &[])
    } else {
        tr(
            "admin_payment.rule_delay_minutes",
            &[("minutes", &rule.auto_approve_delay_minutes)],
        )
    }
}

pub fn maar_rule_detail(rule_id: i64, rule: &ManualAutoApproveRule) -> String {
    let status = if rule.is_active {
        tr("admin_payment.rule_active", &[])
    } else {
        tr("admin_payment.rule_inactive", &[])
    };
    tr(
        "admin_payment.rule_details",
        &[
            ("rule_id", &rule_id),
            ("min", &rule.min_successful_tx),
            ("max", &max_text(rule)),
            ("delay", &maar_delay(rule)),
            ("status", &status),
        ],
    )
}

fn sms_url_line(url: Option<&str>) -> String {
    match url {
        Some(url) if !url.is_empty() => format!("`{url}`"),
        _ => tr("admin_payment.sms_webhook_url_missing", &[]),
    }
}

fn sms_key_line(key: &str) -> String {
    if key.is_empty() {
        tr("admin_payment.sms_webhook_key_missing", &[])
    } else {
        format!("`{key}`")
    }
}

pub fn sms_webhook_message(url: Option<&str>, key_display: &str, note: Option<&str>) -> String {
    let head = note
        .filter(|note| !note.is_empty())
        .map(|note| format!("{note}\n\n"))
        .unwrap_or_default();
    tr(
        "admin_payment.sms_webhook_menu",
        &[
            ("note", &head),
            ("url", &sms_url_line(url)),
            ("key", &sms_key_line(key_display)),
        ],
    )
}

pub fn sms_webhook_forapp_guide(url: Option<&str>, key: &str) -> String {
    tr(
        "admin_payment.sms_forapp_guide",
        &[("url", &sms_url_line(url)), ("key", &sms_key_line(key))],
    )
}

pub fn sms_webhook_smsforwarder_guide(url: Option<&str>, key: &str) -> String {
    tr(
        "admin_payment.sms_smsforwarder_guide",
        &[("url", &sms_url_line(url)), ("key", &sms_key_line(key))],
    )
}

fn non_empty_or_unset(settings: &Settings, key: &str) -> String {
    settings
        .get_str(key)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            settings
                .get(key)
                .filter(pgb_services::payments::support::truthy)
                .map(|value| py_str(&value))
        })
        .unwrap_or_else(|| tr("admin_payment.card_value_not_set", &[]))
}

pub fn auto_card_menu_message(settings: &Settings, webhook_url: Option<&str>) -> String {
    let status = if settings.flag("auto_cart") {
        tr("admin_payment.auto_card_on", &[])
    } else {
        tr("admin_payment.auto_card_off", &[])
    };
    let audience = if auto_card_safe_mode_only(settings) {
        tr("admin_payment.audience_safe_mode", &[])
    } else {
        tr("admin_payment.audience_everyone", &[])
    };
    tr(
        "admin_payment.auto_card_menu",
        &[
            ("status", &status),
            ("audience", &audience),
            ("holder", &non_empty_or_unset(settings, "cart_name")),
            ("number", &non_empty_or_unset(settings, "cart_num")),
            ("min_amount", &fmt_int_commas(sint(settings, "auto_deposit_min"))),
            ("max_amount", &fmt_int_commas(sint(settings, "auto_deposit_max"))),
            ("webhook", &sms_url_line(webhook_url)),
        ],
    )
}
