use std::sync::LazyLock;

use pgb_domain::format::ascii_digit;
use regex::Regex;

const ICON_PATTERNS: [&str; 3] = [r"^(\d+)$", r"emoji/(\d+)", r"tg://emoji\?id=(\d+)"];
const BUTTON_STYLES: [&str; 4] = ["", "primary", "success", "danger"];

static ICON_REGEXES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    ICON_PATTERNS
        .iter()
        .map(|pattern| Regex::new(pattern).expect("valid icon pattern"))
        .collect()
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidIcon;

pub fn parse_icon(raw: &str) -> Result<Option<i64>, InvalidIcon> {
    let text = pgb_domain::pyfmt::py_strip(raw);
    if text.is_empty() {
        return Ok(None);
    }
    for regex in ICON_REGEXES.iter() {
        if let Some(captures) = regex.captures(text) {
            let digits: String = captures[1].chars().map(ascii_digit).collect();
            return digits.parse().map(Some).map_err(|_| InvalidIcon);
        }
    }
    Err(InvalidIcon)
}

pub fn parse_style(raw: &str) -> Option<String> {
    let style = pgb_domain::pyfmt::py_strip(raw);
    (BUTTON_STYLES.contains(&style) && !style.is_empty()).then(|| style.to_string())
}
