use pgb_domain::models::{Panels, ResellerPlan};
use serde_json::Value;

pub const FIXED: &str = "fixed";
pub const UNLIMITED: &str = "unlimited";
pub const USAGE: &str = "usage";
pub const HOURLY: &str = "hourly";
pub const PER_GB: &str = "per_gb";
pub const PER_TB: &str = "per_tb";

pub const PAYG_MODES: [&str; 2] = [HOURLY, USAGE];

pub const ADDON_DAYS: &str = "extra_days";
pub const ADDON_VOLUME: &str = "extra_volume";
pub const ADDON_USERS: &str = "buy_user_capacity";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Required,
    Optional,
    None,
}

#[derive(Debug, Clone, Copy)]
pub struct PlanRule {
    pub mode: &'static str,
    pub price_field: &'static str,
    pub volume: Need,
    pub duration: Need,
    pub renewable: bool,
    pub addons: &'static [&'static str],
    pub usage_cap: bool,
    pub needs_wallet: bool,
}

const RULES: [PlanRule; 6] = [
    PlanRule {
        mode: FIXED,
        price_field: "price",
        volume: Need::Required,
        duration: Need::Required,
        renewable: true,
        addons: &[ADDON_DAYS, ADDON_VOLUME, ADDON_USERS],
        usage_cap: false,
        needs_wallet: false,
    },
    PlanRule {
        mode: UNLIMITED,
        price_field: "price",
        volume: Need::None,
        duration: Need::Required,
        renewable: true,
        addons: &[ADDON_DAYS, ADDON_USERS],
        usage_cap: false,
        needs_wallet: false,
    },
    PlanRule {
        mode: USAGE,
        price_field: "unit_price",
        volume: Need::Optional,
        duration: Need::None,
        renewable: false,
        addons: &[ADDON_USERS],
        usage_cap: true,
        needs_wallet: true,
    },
    PlanRule {
        mode: HOURLY,
        price_field: "unit_price",
        volume: Need::Optional,
        duration: Need::None,
        renewable: false,
        addons: &[ADDON_USERS],
        usage_cap: false,
        needs_wallet: true,
    },
    PlanRule {
        mode: PER_GB,
        price_field: "unit_price",
        volume: Need::Optional,
        duration: Need::Optional,
        renewable: false,
        addons: &[ADDON_USERS],
        usage_cap: false,
        needs_wallet: false,
    },
    PlanRule {
        mode: PER_TB,
        price_field: "unit_price",
        volume: Need::Optional,
        duration: Need::Optional,
        renewable: false,
        addons: &[ADDON_USERS],
        usage_cap: false,
        needs_wallet: false,
    },
];

pub fn rule_for(mode: Option<&str>) -> &'static PlanRule {
    let mode = mode.filter(|mode| !mode.is_empty()).unwrap_or(FIXED);
    RULES.iter().find(|rule| rule.mode == mode).unwrap_or(&RULES[0])
}

pub fn is_renewable(mode: &str) -> bool {
    rule_for(Some(mode)).renewable
}

pub fn addon_price(plan: Option<&ResellerPlan>, addon: &str) -> i64 {
    let Some(plan) = plan else {
        return 0;
    };
    if !rule_for(Some(&plan.pricing_mode)).addons.contains(&addon) {
        return 0;
    }
    let price = match addon {
        ADDON_DAYS => plan.addon_day_price,
        ADDON_VOLUME => plan.addon_gb_price,
        _ => plan.addon_user_price,
    };
    (price.trunc() as i64).max(0)
}

pub fn plan_rate(plan: &ResellerPlan) -> f64 {
    if rule_for(Some(&plan.pricing_mode)).price_field == "price" {
        plan.price
    } else {
        plan.unit_price
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlanFeatures {
    pub renewable: bool,
    pub expires: bool,
    pub unlimited_volume: bool,
    pub usage_cap: bool,
    pub needs_wallet: bool,
    pub extra_day_price: i64,
    pub extra_gb_price: i64,
    pub extra_user_price: i64,
}

pub fn plan_features(plan: &ResellerPlan) -> PlanFeatures {
    let rule = rule_for(Some(&plan.pricing_mode));
    PlanFeatures {
        renewable: rule.renewable,
        expires: rule.duration == Need::Required || plan.duration > 0,
        unlimited_volume: plan.data_limit <= 0,
        usage_cap: rule.usage_cap,
        needs_wallet: rule.needs_wallet,
        extra_day_price: addon_price(Some(plan), ADDON_DAYS),
        extra_gb_price: addon_price(Some(plan), ADDON_VOLUME),
        extra_user_price: addon_price(Some(plan), ADDON_USERS),
    }
}

fn feature_section<'a>(panel: &'a Panels, key: &str) -> Option<&'a serde_json::Map<String, Value>> {
    match &panel.feature_settings {
        Value::Object(features) => features.get(key).and_then(Value::as_object),
        _ => None,
    }
}

pub fn panel_reseller_sale_enabled(panel: &Panels) -> bool {
    let flag = feature_section(panel, "sales")
        .and_then(|sales| sales.get("reseller_enabled"))
        .is_none_or(pgb_domain::db::json_truthy);
    panel.enable.unwrap_or(false) && panel.kind().supports_resellers() && flag
}

pub fn panel_reseller_sale_flag(panel: &Panels) -> bool {
    panel.kind().supports_resellers()
        && feature_section(panel, "sales")
            .and_then(|sales| sales.get("reseller_enabled"))
            .is_none_or(pgb_domain::db::json_truthy)
}

pub fn panel_reseller_button_enabled(panel: &Panels, key: &str) -> bool {
    const KNOWN: [&str; 9] = [
        "credentials",
        "change_password",
        "toggle_status",
        "usage_report",
        "usage_cap",
        "buy_user_capacity",
        "extra_days",
        "extra_volume",
        "delete",
    ];
    if !KNOWN.contains(&key) {
        return true;
    }
    feature_section(panel, "reseller_buttons")
        .and_then(|buttons| buttons.get(key))
        .is_none_or(pgb_domain::db::json_truthy)
}
