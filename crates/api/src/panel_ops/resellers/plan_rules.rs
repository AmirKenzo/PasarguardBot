use pgb_domain::models::ResellerPlan;
use pgb_services::reseller::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, Need, addon_price, rule_for,
};
use serde_json::{Map, Value};

pub fn plan_features(plan: &ResellerPlan) -> Map<String, Value> {
    let rule = rule_for(Some(&plan.pricing_mode));
    let mut out = Map::new();
    out.insert("mode".into(), rule.mode.into());
    out.insert("renewable".into(), rule.renewable.into());
    out.insert(
        "expires".into(),
        (rule.duration == Need::Required || plan.duration > 0).into(),
    );
    out.insert("unlimited_volume".into(), (plan.data_limit <= 0).into());
    out.insert("usage_cap".into(), rule.usage_cap.into());
    out.insert("needs_wallet".into(), rule.needs_wallet.into());
    out.insert(
        "extra_day_price".into(),
        addon_price(Some(plan), ADDON_DAYS).into(),
    );
    out.insert(
        "extra_gb_price".into(),
        addon_price(Some(plan), ADDON_VOLUME).into(),
    );
    out.insert(
        "extra_user_price".into(),
        addon_price(Some(plan), ADDON_USERS).into(),
    );
    out
}
