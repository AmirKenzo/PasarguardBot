use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

pub const DEFAULT_ZONE: Tz = Tz::Asia__Tehran;
static ZONE: OnceLock<Tz> = OnceLock::new();

pub fn set_zone(zone: Tz) {
    let _ = ZONE.set(zone);
}

pub fn zone() -> Tz {
    ZONE.get().copied().unwrap_or(DEFAULT_ZONE)
}

pub fn local_now() -> DateTime<Tz> {
    Utc::now().with_timezone(&zone())
}

pub fn local_time(timestamp: i64) -> Option<DateTime<Tz>> {
    DateTime::from_timestamp(timestamp, 0).map(|at| at.with_timezone(&zone()))
}

pub fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub const DAY_SECS: i64 = 86_400;

pub fn cutoff_days_ago(now: i64, days: i64) -> i64 {
    now - days * DAY_SECS
}
