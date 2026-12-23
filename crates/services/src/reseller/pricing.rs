use pgb_core::i18n::fa;
use pgb_domain::models::ResellerPlan;

pub fn resolve_live_unit_price(plan: Option<&ResellerPlan>) -> f64 {
    let Some(plan) = plan else {
        return 0.0;
    };
    match plan.pricing_mode.as_str() {
        "hourly" | "usage" | "per_gb" | "per_tb" => plan.unit_price,
        _ => plan.price,
    }
}

pub fn pricing_mode_label(mode: &str) -> &str {
    match mode {
        "fixed" => fa("reseller_guide.mode_fixed"),
        "unlimited" => fa("reseller_guide.mode_unlimited"),
        "per_gb" => fa("reseller_guide.mode_per_gb"),
        "per_tb" => fa("reseller_guide.mode_per_tb"),
        "hourly" => fa("reseller_guide.mode_hourly"),
        "usage" => fa("reseller_guide.mode_usage"),
        other => other,
    }
}

const VOLUME_MODES: [&str; 2] = ["per_gb", "per_tb"];

pub fn requires_volume_input(plan: &ResellerPlan) -> bool {
    VOLUME_MODES.contains(&plan.pricing_mode.as_str())
}

pub fn requires_wallet_for_purchase(plan: &ResellerPlan) -> bool {
    matches!(plan.pricing_mode.as_str(), "hourly" | "usage")
}

pub fn is_prepaid(plan: &ResellerPlan) -> bool {
    matches!(plan.pricing_mode.as_str(), "fixed" | "unlimited")
}

pub fn calculate_purchase_price(plan: &ResellerPlan, volume: Option<f64>) -> i64 {
    if requires_volume_input(plan) {
        let volume = volume.unwrap_or(0.0);
        if volume <= 0.0 {
            return 0;
        }
        return pgb_domain::pyfmt::py_round(plan.unit_price * volume);
    }
    plan.price.trunc() as i64
}
