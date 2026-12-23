use crate::pyfmt::{float_repr, fmt_fixed, fmt_fixed_commas, py_round};
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PyNum {
    Int(i64),
    Float(f64),
}

impl PyNum {
    pub fn as_f64(self) -> f64 {
        match self {
            PyNum::Int(value) => value as f64,
            PyNum::Float(value) => value,
        }
    }

    pub fn to_py_string(self) -> String {
        match self {
            PyNum::Int(value) => value.to_string(),
            PyNum::Float(value) => float_repr(value),
        }
    }

    fn abs(self) -> PyNum {
        match self {
            PyNum::Int(value) => PyNum::Int(value.abs()),
            PyNum::Float(value) => PyNum::Float(value.abs()),
        }
    }
}

impl From<i64> for PyNum {
    fn from(value: i64) -> Self {
        PyNum::Int(value)
    }
}

impl From<f64> for PyNum {
    fn from(value: f64) -> Self {
        PyNum::Float(value)
    }
}

pub fn format_size(size_bytes: Option<PyNum>, decimal_places: usize) -> String {
    format_size_in(size_bytes, decimal_places, DEFAULT_LANGUAGE)
}

pub fn format_size_in(size_bytes: Option<PyNum>, decimal_places: usize, lang: &str) -> String {
    let t = |key: &str, placeholders: &[Placeholder<'_>]| I18n::global().t(key, Some(lang), placeholders);
    let Some(size) = size_bytes else {
        return t("format.unknown", &[]);
    };
    let value = size.as_f64();
    if value < 0.0 {
        let size = format_size_in(Some(size.abs()), decimal_places, lang);
        return t("format.size_exhausted", &[("size", &size)]);
    }
    let (key, text) = if value < 1024.0 {
        ("format.size_bytes", size.to_py_string())
    } else if value < 1_048_576.0 {
        ("format.size_kilobytes", fmt_fixed(value / 1024.0, decimal_places))
    } else if value < 1_073_741_824.0 {
        (
            "format.size_megabytes",
            fmt_fixed_commas(value / 1_048_576.0, decimal_places),
        )
    } else {
        (
            "format.size_gigabytes",
            fmt_fixed_commas(value / 1_073_741_824.0, decimal_places),
        )
    };
    t(key, &[("value", &text)])
}

pub fn format_usage_progress_bar(used_bytes: Option<i64>, total_bytes: Option<i64>, blocks: i64) -> String {
    let used = used_bytes.unwrap_or(0).max(0);
    let total = total_bytes.unwrap_or(0);
    if total <= 0 {
        return fa("format.usage_unlimited").to_string();
    }
    let percent = py_round(used as f64 / total as f64 * 100.0).clamp(0, 100);
    let filled_blocks = py_round(percent as f64 / 100.0 * blocks as f64).clamp(0, blocks);
    let empty_blocks = blocks - filled_blocks;
    let (marker, filled) = if percent >= 100 {
        ("🔴", "🟥")
    } else if percent >= 80 {
        ("🟠", "🟧")
    } else {
        ("🟢", "🟩")
    };
    format!(
        "{marker} {}{} {percent}%",
        filled.repeat(filled_blocks.max(0) as usize),
        "⬜️".repeat(empty_blocks.max(0) as usize)
    )
}

pub fn format_ip_limit(ip_limit: Option<i64>) -> String {
    format_ip_limit_in(ip_limit, DEFAULT_LANGUAGE)
}

pub fn format_ip_limit_in(ip_limit: Option<i64>, lang: &str) -> String {
    match ip_limit {
        None | Some(0) => I18n::global().t("format.ip_unlimited", Some(lang), &[]),
        Some(limit) => I18n::global().t("format.ip_limit", Some(lang), &[("count", &limit)]),
    }
}
