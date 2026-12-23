use pgb_core::i18n::tr;
const PLAN_TYPE_LABELS: [(&str, &str); 3] = [
    ("volume", "plan_buttons.type_volume"),
    ("unlimited_volume", "admin_plans.type_unlimited_volume"),
    ("fair_usage", "plan_buttons.type_fair_usage"),
];

const RESET_STRATEGY_LABELS: [(&str, &str); 5] = [
    ("no_reset", "admin_plans.no_reset"),
    ("day", "format.reset_day"),
    ("week", "format.reset_week"),
    ("month", "format.reset_month"),
    ("year", "format.reset_year"),
];

const RESET_STRATEGY_ADD_LABELS: [(&str, &str); 5] = [
    ("no_reset", "admin_plans.no_reset"),
    ("day", "admin_plans.reset_day"),
    ("week", "admin_plans.reset_week"),
    ("month", "admin_plans.reset_month"),
    ("year", "admin_plans.reset_year"),
];

fn label(table: &[(&str, &str)], name: &str, default: &str) -> String {
    let key = table
        .iter()
        .find(|(value, _)| *value == name)
        .map_or(default, |(_, key)| *key);
    tr(key, &[])
}

pub fn plan_type_label(plan_type: &str) -> String {
    label(&PLAN_TYPE_LABELS, plan_type, "plan_buttons.type_volume")
}

pub fn reset_strategy_label(strategy: &str) -> String {
    label(&RESET_STRATEGY_LABELS, strategy, "admin_plans.no_reset")
}

pub fn reset_strategy_add_label(strategy: &str) -> String {
    label(&RESET_STRATEGY_ADD_LABELS, strategy, "admin_plans.no_reset")
}

pub fn to_persian_digits(text: &str) -> String {
    text.chars()
        .map(|ch| match ch.to_digit(10) {
            Some(digit) if ch.is_ascii_digit() => char::from_u32(0x06F0 + digit).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

pub fn ip_limit_text(ip_limit: i64) -> String {
    if ip_limit == 0 {
        tr("format.usage_unlimited", &[])
    } else {
        tr("admin_plans.ip_limit", &[("count", &ip_limit)])
    }
}
