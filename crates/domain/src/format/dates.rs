use chrono::{
    DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;
use pgb_core::i18n::{fa, fa_with};

use super::jalali::{format_date, gregorian_to_jalali};

#[derive(Debug, Clone, Copy)]
pub enum DateInput<'a> {
    Timestamp(f64),
    Aware(DateTime<FixedOffset>),
    Naive(NaiveDateTime),
    Text(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DateError {
    #[error("invalid literal for int() with base 10: {0:?}")]
    InvalidInt(String),
    #[error("timestamp out of range")]
    OutOfRange,
}

pub fn from_timestamp(value: f64) -> Option<DateTime<Utc>> {
    if !value.is_finite() {
        return None;
    }
    let mut secs = value.floor();
    let mut micros = ((value - secs) * 1e6).round_ties_even();
    if micros >= 1e6 {
        secs += 1.0;
        micros -= 1e6;
    }
    DateTime::from_timestamp(secs as i64, (micros as u32) * 1000)
}

pub fn parse_iso(text: &str) -> Option<Result<DateTime<FixedOffset>, NaiveDateTime>> {
    let text = text.trim();
    let (body, offset) = split_offset(text);
    let naive = if body.len() == 10 {
        NaiveDate::parse_from_str(body, "%Y-%m-%d")
            .ok()?
            .and_time(NaiveTime::MIN)
    } else {
        let normalized = body.replacen(' ', "T", 1);
        ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
            .iter()
            .find_map(|format| NaiveDateTime::parse_from_str(&normalized, format).ok())?
    };
    match offset {
        None => Some(Err(naive)),
        Some(seconds) => {
            let offset = FixedOffset::east_opt(seconds)?;
            Some(Ok(offset.from_local_datetime(&naive).single()?))
        }
    }
}

fn split_offset(text: &str) -> (&str, Option<i32>) {
    if let Some(body) = text.strip_suffix('Z') {
        return (body, Some(0));
    }
    if text.len() > 16
        && let tail_start = text.len() - 6
        && let Some(tail) = text.get(tail_start..)
    {
        let bytes = tail.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-')
            && bytes[3] == b':'
            && let (Ok(hours), Ok(minutes)) = (tail[1..3].parse::<i32>(), tail[4..6].parse::<i32>())
        {
            let sign = if bytes[0] == b'-' { -1 } else { 1 };
            return (&text[..tail_start], Some(sign * (hours * 3600 + minutes * 60)));
        }
    }
    (text, None)
}

fn local_naive_to_utc(naive: NaiveDateTime) -> DateTime<Utc> {
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(first, _) => first.with_timezone(&Utc),
        chrono::LocalResult::None => Utc.from_utc_datetime(&naive),
    }
}

fn timedelta_parts(delta: chrono::TimeDelta) -> (i64, i64, i64) {
    let micros = delta.num_microseconds().unwrap_or(i64::MAX);
    let days = micros.div_euclid(86_400_000_000);
    let rest = micros.rem_euclid(86_400_000_000);
    (days, rest / 1_000_000, micros)
}

fn local_zone() -> Tz {
    Tz::Asia__Tehran
}

fn jalali_date(dt: &impl Datelike) -> String {
    let (year, month, day) =
        gregorian_to_jalali(i64::from(dt.year()), i64::from(dt.month()), i64::from(dt.day()));
    format_date(year, month, day)
}

pub fn timestamp_to_persian_expiry(value: DateInput<'_>) -> Result<String, DateError> {
    timestamp_to_persian_expiry_at(value, Utc::now())
}

pub fn timestamp_to_persian_expiry_at(value: DateInput<'_>, now: DateTime<Utc>) -> Result<String, DateError> {
    let expiry = match value {
        DateInput::Aware(dt) => dt.with_timezone(&Utc),
        DateInput::Naive(naive) => local_naive_to_utc(naive),
        DateInput::Timestamp(ts) => from_timestamp(ts).ok_or(DateError::OutOfRange)?,
        DateInput::Text(text) => match parse_iso(text) {
            Some(Ok(dt)) => dt.with_timezone(&Utc),
            Some(Err(naive)) => local_naive_to_utc(naive),
            None => {
                let seconds: i64 = text
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidInt(text.to_string()))?;
                DateTime::from_timestamp(seconds, 0).ok_or(DateError::OutOfRange)?
            }
        },
    };
    let date = jalali_date(&expiry.with_timezone(&local_zone()));
    let (days, seconds, total_micros) = timedelta_parts(expiry - now);
    if total_micros <= 0 {
        return Ok(fa_with("format.expiry_over", &[("date", &date)]));
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let mut parts = Vec::new();
    if days != 0 {
        parts.push(fa_with("format.days", &[("count", &days)]));
    }
    if hours != 0 {
        parts.push(fa_with("format.hours", &[("count", &hours)]));
    }
    if minutes != 0 {
        parts.push(fa_with("format.minutes", &[("count", &minutes)]));
    }
    if parts.is_empty() {
        return Ok(fa_with("format.expiry_soon", &[("date", &date)]));
    }
    let time = parts.join(fa("format.and"));
    Ok(fa_with("format.expiry_left", &[("date", &date), ("time", &time)]))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TimeDate {
    pub m: String,
    pub mf: String,
    pub j: String,
    pub jf: String,
    pub stamp: i64,
    pub remaining_days: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TimeDateError {
    #[error("Invalid datetime string format")]
    InvalidString,
    #[error("Unsupported input type")]
    Unsupported,
}

fn to_utc_assuming_utc(
    value: Option<DateInput<'_>>,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, TimeDateError> {
    Ok(match value {
        None => now,
        Some(DateInput::Timestamp(ts)) => from_timestamp(ts).ok_or(TimeDateError::Unsupported)?,
        Some(DateInput::Aware(dt)) => dt.with_timezone(&Utc),
        Some(DateInput::Naive(naive)) => Utc.from_utc_datetime(&naive),
        Some(DateInput::Text(text)) => match parse_iso(text) {
            Some(Ok(dt)) => dt.with_timezone(&Utc),
            Some(Err(naive)) => Utc.from_utc_datetime(&naive),
            None => return Err(TimeDateError::InvalidString),
        },
    })
}

fn py_int_timestamp(dt: &DateTime<Utc>) -> i64 {
    let ts = dt.timestamp() as f64 + f64::from(dt.timestamp_subsec_micros()) / 1e6;
    ts.trunc() as i64
}

pub fn time_date(value: Option<DateInput<'_>>) -> Result<TimeDate, TimeDateError> {
    time_date_at(value, Utc::now())
}

pub fn time_date_at(value: Option<DateInput<'_>>, now: DateTime<Utc>) -> Result<TimeDate, TimeDateError> {
    let dt = to_utc_assuming_utc(value, now)?;
    let local = dt.with_timezone(&local_zone());
    let clock = format!("{:02}:{:02}:{:02}", local.hour(), local.minute(), local.second());
    let miladi = local.format("%Y/%m/%d").to_string();
    let jalali = jalali_date(&local);
    let value_stamp = py_int_timestamp(&dt);
    let diff = value_stamp - py_int_timestamp(&now);
    let abs = diff.abs();
    let (days, hours, minutes) = (abs / 86400, (abs % 86400) / 3600, (abs % 3600) / 60);
    let remaining = match diff {
        d if d > 0 => fa_with(
            "format.time_left",
            &[("days", &days), ("hours", &hours), ("minutes", &minutes)],
        ),
        d if d < 0 => fa("format.time_over").to_string(),
        _ => fa("format.time_now").to_string(),
    };
    Ok(TimeDate {
        mf: format!("{miladi} {clock}"),
        m: miladi,
        jf: format!("{jalali} {clock}"),
        j: jalali,
        stamp: value_stamp,
        remaining_days: remaining,
    })
}

pub fn relative_time(value: Option<DateInput<'_>>) -> String {
    relative_time_at(value, Utc::now())
}

pub fn relative_time_at(value: Option<DateInput<'_>>, now: DateTime<Utc>) -> String {
    let dt = match value {
        None => return fa("format.unknown").to_string(),
        Some(DateInput::Text(text)) => match parse_iso(&text.replace('Z', "+00:00")) {
            Some(Ok(dt)) => dt.with_timezone(&Utc),
            Some(Err(naive)) => Utc.from_utc_datetime(&naive),
            None => return fa("format.unknown").to_string(),
        },
        Some(other) => match to_utc_assuming_utc(Some(other), now) {
            Ok(dt) => dt,
            Err(_) => return fa("format.unknown").to_string(),
        },
    };
    let diff = (now - dt).num_microseconds().unwrap_or(i64::MAX) as f64 / 1e6;
    if diff < 60.0 {
        return fa("format.ago_now").to_string();
    }
    let minutes = (diff / 60.0).floor() as i64;
    if minutes < 60 {
        return fa_with("format.ago_minutes", &[("count", &minutes)]);
    }
    let hours = (diff / 3600.0).floor() as i64;
    if hours < 24 {
        return fa_with("format.ago_hours", &[("count", &hours)]);
    }
    let days = (diff / 86400.0).floor() as i64;
    if days < 30 {
        return fa_with("format.ago_days", &[("count", &days)]);
    }
    dt.with_timezone(&local_zone())
        .format("%Y/%m/%d %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_tehran_day() {
        let before_midnight = Utc.with_ymd_and_hms(2026, 3, 20, 20, 29, 59).unwrap();
        let after_midnight = Utc.with_ymd_and_hms(2026, 3, 20, 20, 30, 0).unwrap();
        for (at, day) in [(before_midnight, "1404/12/29"), (after_midnight, "1405/01/01")] {
            let input = DateInput::Timestamp(at.timestamp() as f64);
            assert_eq!(time_date_at(Some(input), at).unwrap().j, day);
            let expiry = timestamp_to_persian_expiry_at(input, at).unwrap();
            assert!(expiry.contains(day), "{expiry}");
        }
    }
}
