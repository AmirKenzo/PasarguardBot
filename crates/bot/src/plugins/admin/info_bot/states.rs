use pgb_core::i18n::tr;

pub const STATS_PREFIX: &str = "stats:";
pub const STATS_CACHE_TTL: i64 = 60;
pub const HIDDEN_LINK: &str = "[\u{200b}](https://s6.uupload.ir/files/info_8di.png)";

const PERIODS: [&str; 14] = [
    "1d",
    "yesterday",
    "2d",
    "3d",
    "4d",
    "5d",
    "6d",
    "7d",
    "7d_ago",
    "this_month",
    "1m",
    "2m",
    "3m",
    "all",
];

pub fn period_label(key: &str) -> String {
    if is_period(key) {
        tr(&format!("admin_stats.period_{key}"), &[])
    } else {
        key.to_string()
    }
}

pub fn is_period(key: &str) -> bool {
    PERIODS.contains(&key)
}
