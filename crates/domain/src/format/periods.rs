use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Offset, TimeDelta, TimeZone, Utc};
use chrono_tz::Asia::Tehran;

pub fn tehran_local_ts(naive: NaiveDateTime) -> i64 {
    match Tehran.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(first, _) => first.timestamp(),
        chrono::LocalResult::None => {
            let before = Tehran
                .from_local_datetime(&(naive - TimeDelta::hours(3)))
                .earliest()
                .map(|dt| dt.offset().fix().local_minus_utc())
                .unwrap_or(12_600);
            naive.and_utc().timestamp() - i64::from(before)
        }
    }
}

fn tehran_today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&Tehran).date_naive()
}

fn midnight(date: NaiveDate) -> i64 {
    tehran_local_ts(date.and_time(chrono::NaiveTime::MIN))
}

pub fn tehran_day_start(now: DateTime<Utc>) -> i64 {
    midnight(tehran_today(now))
}

pub fn tehran_day_boundaries(days: i64, now: DateTime<Utc>) -> Vec<i64> {
    let tomorrow = tehran_today(now) + TimeDelta::days(1);
    (0..=days)
        .rev()
        .map(|offset| midnight(tomorrow - TimeDelta::days(offset)))
        .collect()
}

pub fn day_start_ts(days_ago: i64) -> i64 {
    midnight(tehran_today(Utc::now()) - TimeDelta::days(days_ago))
}

pub fn last_days_start_ts(days: i64) -> i64 {
    day_start_ts(days.max(1) - 1)
}

pub fn period_bounds(period: &str) -> (Option<i64>, Option<i64>) {
    period_bounds_at(period, Utc::now())
}

pub fn period_bounds_at(period: &str, now: DateTime<Utc>) -> (Option<i64>, Option<i64>) {
    let today = tehran_today(now);
    let tomorrow = today + TimeDelta::days(1);
    let numeric = |suffix: char| {
        period
            .strip_suffix(suffix)
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .and_then(|n| n.parse::<i64>().ok())
    };
    let (start, end) = match period {
        "all" => return (None, None),
        "yesterday" => (today - TimeDelta::days(1), today),
        "7d_ago" => (today - TimeDelta::days(7), today - TimeDelta::days(6)),
        "this_month" => (today.with_day(1).unwrap_or(today), tomorrow),
        _ => {
            if let Some(n) = numeric('d') {
                (today - TimeDelta::days(n.max(1) - 1), tomorrow)
            } else if let Some(n) = numeric('m') {
                (today - TimeDelta::days(n.max(1) * 30 - 1), tomorrow)
            } else {
                (today, tomorrow)
            }
        }
    };
    (Some(midnight(start)), Some(midnight(end)))
}
