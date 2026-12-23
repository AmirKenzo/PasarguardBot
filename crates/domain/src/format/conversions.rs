use chrono::{Local, TimeDelta, Utc};
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa_with};

use super::traffic::PyNum;
use crate::pyfmt::{float_repr, fmt_fixed, is_integer, py_strip};

pub fn ascii_digit(ch: char) -> char {
    match ch {
        '\u{0660}'..='\u{0669}' => char::from(b'0' + (ch as u32 - 0x0660) as u8),
        '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (ch as u32 - 0x06F0) as u8),
        other => other,
    }
}

pub fn normalise_phone_number(raw: Option<&str>) -> Option<String> {
    let digits: String = raw
        .unwrap_or("")
        .chars()
        .filter(|ch| is_unicode_decimal(*ch))
        .collect();
    let len = digits.chars().count();
    if digits.starts_with('0') && len == 11 {
        return Some(format!("+98{}", &digits[1..]));
    }
    if digits.starts_with("98") && len >= 12 {
        return Some(format!("+{digits}"));
    }
    if len >= 10 {
        let tail: String = digits.chars().skip(len - 10).collect();
        return Some(format!("+98{tail}"));
    }
    None
}

fn is_unicode_decimal(ch: char) -> bool {
    ch.is_ascii_digit() || ('\u{0660}'..='\u{0669}').contains(&ch) || ('\u{06F0}'..='\u{06F9}').contains(&ch)
}

pub fn as_int(value: Option<&str>) -> Option<i64> {
    let stripped = py_strip(value?);
    if stripped.is_empty() {
        return None;
    }
    let digits = stripped.strip_prefix(['+', '-']).unwrap_or(stripped);
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    stripped.replace('_', "").parse().ok()
}

pub fn gigabytes_to_bytes(gb: f64) -> i64 {
    (gb * 1_073_741_824.0).trunc() as i64
}

pub fn days_to_microseconds(days: i64) -> i64 {
    days * 86_400 * 1_000_000
}

pub fn day_to_milliseconds(days: i64) -> i64 {
    let expiry = Local::now() + TimeDelta::days(days);
    (expiry.timestamp_micros() as f64 / 1000.0).trunc() as i64
}

pub fn day_to_seconds(days: i64) -> i64 {
    days * 86_400
}

pub fn day_to_timestamp(days: i64) -> i64 {
    (Local::now() + TimeDelta::days(days)).timestamp()
}

/// Expiry of a plan bought now, or `None` when its duration is 0, which means no time limit.
pub fn plan_duration_to_expire(days: i64) -> Option<i64> {
    (days > 0).then(|| day_to_timestamp(days))
}

pub fn day_to_timestamp_utc(days: i64) -> i64 {
    (Utc::now() + TimeDelta::days(days)).timestamp()
}

fn reset_prefix(strategy: &str, lang: &str) -> String {
    let key = match strategy {
        "day" => "format.reset_day",
        "week" => "format.reset_week",
        "month" => "format.reset_month",
        "year" => "format.reset_year",
        _ => "format.unlimited",
    };
    I18n::global().t(key, Some(lang), &[])
}

fn decorate(
    volume_text: String,
    plan_type: Option<&str>,
    data_limit_reset_strategy: Option<&str>,
    for_button: bool,
    lang: &str,
) -> String {
    let t = |key: &str, placeholders: &[Placeholder<'_>]| I18n::global().t(key, Some(lang), placeholders);
    if plan_type == Some("unlimited_volume") {
        if for_button {
            return t("format.unlimited", &[]);
        }
        return t("format.volume_fair_usage", &[("volume", &volume_text)]);
    }
    if let Some(strategy) = data_limit_reset_strategy.filter(|s| !s.is_empty() && *s != "no_reset") {
        return t(
            "format.volume_reset",
            &[
                ("period", &reset_prefix(strategy, lang)),
                ("volume", &volume_text),
            ],
        );
    }
    if matches!(plan_type, Some("fair_usage" | "fair")) {
        return t("format.volume_fair_usage", &[("volume", &volume_text)]);
    }
    volume_text
}

pub fn convert_storage(
    volume: PyNum,
    plan_type: Option<&str>,
    data_limit_reset_strategy: Option<&str>,
    for_button: bool,
) -> String {
    convert_storage_in(
        volume,
        plan_type,
        data_limit_reset_strategy,
        for_button,
        DEFAULT_LANGUAGE,
    )
}

pub fn convert_storage_in(
    volume: PyNum,
    plan_type: Option<&str>,
    data_limit_reset_strategy: Option<&str>,
    for_button: bool,
    lang: &str,
) -> String {
    let t = |key: &str, placeholders: &[Placeholder<'_>]| I18n::global().t(key, Some(lang), placeholders);
    let volume = match volume {
        PyNum::Float(value) if is_integer(value) => PyNum::Int(value as i64),
        other => other,
    };
    let volume_text = match volume {
        PyNum::Int(value) if value < 1 => t(
            "format.volume_megabytes",
            &[("value", &fmt_fixed((value * 1000) as f64, 0))],
        ),
        PyNum::Int(value) if value < 1000 => t("format.volume_gigabytes", &[("value", &value)]),
        PyNum::Int(value) => t(
            "format.volume_terabytes",
            &[("value", &fmt_fixed(value as f64 / 1000.0, 2))],
        ),
        PyNum::Float(value) if value < 1.0 => t(
            "format.volume_megabytes",
            &[("value", &fmt_fixed(value * 1000.0, 0))],
        ),
        PyNum::Float(value) if value < 1000.0 => {
            t("format.volume_gigabytes", &[("value", &float_repr(value))])
        }
        PyNum::Float(value) => t(
            "format.volume_terabytes",
            &[("value", &fmt_fixed(value / 1000.0, 2))],
        ),
    };
    decorate(
        volume_text,
        plan_type,
        data_limit_reset_strategy,
        for_button,
        lang,
    )
}

pub fn convert_storage_float(
    volume: f64,
    plan_type: Option<&str>,
    data_limit_reset_strategy: Option<&str>,
    for_button: bool,
) -> String {
    let volume_text = if volume < 1.0 {
        fa_with(
            "format.volume_megabytes",
            &[("value", &fmt_fixed(volume * 1000.0, 0))],
        )
    } else if volume < 1000.0 {
        fa_with("format.volume_gigabytes", &[("value", &(volume.trunc() as i64))])
    } else {
        fa_with(
            "format.volume_terabytes",
            &[("value", &fmt_fixed(volume / 1000.0, 2))],
        )
    };
    decorate(
        volume_text,
        plan_type,
        data_limit_reset_strategy,
        for_button,
        DEFAULT_LANGUAGE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::format_ip_limit_in;

    #[test]
    fn english_volumes_match_the_python_logs() {
        let volume = |value: f64, plan_type, reset, for_button| {
            convert_storage_in(PyNum::Float(value), Some(plan_type), reset, for_button, "en")
        };
        assert_eq!(volume(50.0, "volume", Some("no_reset"), false), "50 GB");
        assert_eq!(volume(0.5, "volume", None, false), "500 MB");
        assert_eq!(volume(1500.0, "volume", None, false), "1.50 TB");
        assert_eq!(volume(2.5, "volume", Some("no_reset"), false), "2.5 GB");
        assert_eq!(
            volume(100.0, "unlimited_volume", None, false),
            "100 GB (fair use)"
        );
        assert_eq!(volume(100.0, "unlimited_volume", None, true), "unlimited");
        for (reset, expected) in [
            ("no_reset", "30 GB (fair use)"),
            ("day", "daily 30 GB (resets)"),
            ("week", "weekly 30 GB (resets)"),
            ("month", "monthly 30 GB (resets)"),
            ("year", "yearly 30 GB (resets)"),
            ("other", "unlimited 30 GB (resets)"),
        ] {
            assert_eq!(volume(30.0, "fair_usage", Some(reset), false), expected);
        }
    }

    #[test]
    fn english_user_limits_match_the_python_logs() {
        assert_eq!(format_ip_limit_in(None, "en"), "no device limit");
        assert_eq!(format_ip_limit_in(Some(0), "en"), "no device limit");
        assert_eq!(format_ip_limit_in(Some(1), "en"), "1 users");
        assert_eq!(format_ip_limit_in(Some(2), "en"), "2 users");
    }
}
