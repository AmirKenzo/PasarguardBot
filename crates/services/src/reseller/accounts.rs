use pgb_domain::models::Settings;

const DEFAULT_GRACE_DAYS: i64 = 7;

pub fn grace_seconds(settings: Option<&Settings>) -> i64 {
    let days = settings
        .and_then(|settings| settings.get_i64("reseller_grace_days"))
        .filter(|days| *days != 0)
        .unwrap_or(DEFAULT_GRACE_DAYS);
    days.max(1) * 86_400
}
