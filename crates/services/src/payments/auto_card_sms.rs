use std::sync::LazyLock;

use pgb_domain::pyfmt::py_strip;
use pgb_telegram::format::pystr::decimal_value;
use regex::Regex;
use serde_json::{Map, Value};

use crate::pyval::py_str;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountUnit {
    Rial,
    Toman,
}

impl AmountUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rial => "rial",
            Self::Toman => "toman",
        }
    }
}

#[derive(Debug, Clone)]
pub struct BankSmsRule {
    pub bank_id: &'static str,
    pub name: &'static str,
    pub pattern: &'static str,
    pub unit: AmountUnit,
    pub priority: i64,
    pub require_any: &'static [&'static str],
    pub reject_any: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeposit {
    pub bank_id: &'static str,
    pub bank_name: &'static str,
    pub amount_rial: i64,
    pub raw_amount: i64,
    pub unit: AmountUnit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmsWebhookEnvelope {
    pub text: String,
    pub sender: Option<String>,
    pub timestamp: Option<String>,
    pub key: Option<String>,
    pub message_id: Option<String>,
    pub is_test: bool,
    pub is_deposit: Option<bool>,
    pub amount_rial: Option<i64>,
}

const fn rule(
    bank_id: &'static str,
    name: &'static str,
    pattern: &'static str,
    priority: i64,
    require_any: &'static [&'static str],
    reject_any: &'static [&'static str],
) -> BankSmsRule {
    BankSmsRule {
        bank_id,
        name,
        pattern,
        unit: AmountUnit::Rial,
        priority,
        require_any,
        reject_any,
    }
}

const WITHDRAW_OR_BUY: &[&str] = &["برداشت", "خرید"];
const WITHDRAW_BUY_PIN: &[&str] = &["برداشت", "خرید", "رمز"];

pub const BANK_SMS_RULES: &[BankSmsRule] = &[
    rule(
        "blu",
        "Blu Bank",
        r"(\d[\d,]*)\s*ریال\s*به\s*حساب\s*شما\s*نشست",
        10,
        &["واریز", "بلو"],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "gardeshgari",
        "Bank Gardeshgari",
        r"مبلغ:\s*([\d,]+)\s*ریال",
        20,
        &[],
        &[],
    ),
    rule(
        "gardeshgari",
        "Bank Gardeshgari",
        r"مبلغ:\s*([\d,]+)",
        25,
        &["مبلغ"],
        WITHDRAW_BUY_PIN,
    ),
    rule(
        "saman",
        "Bank Saman / Sepah",
        r"مبلغ:\s*([\d,]+)\s*ریال",
        20,
        &[],
        &[],
    ),
    rule("melli", "Bank Melli", r"انتقال:\s*([\d,]+)\s*\+", 30, &[], &[]),
    rule(
        "saderat",
        "Bank Saderat",
        r"انتقال:\s*([\d,]+)",
        35,
        &["انتقال"],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "mellat",
        "Bank Mellat",
        r"واریز\s*([\d,]+)",
        30,
        &[],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "tejarat",
        "Bank Tejarat",
        r"واریز\s*:\s*([\d,]+)",
        30,
        &[],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "keshavarzi",
        "Bank Keshavarzi",
        r"واریز\s*([\d,]+)",
        30,
        &[],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "resalat",
        "Bank Resalat",
        r"\+([\d,]+)",
        40,
        &[],
        WITHDRAW_BUY_PIN,
    ),
    rule("shahr", "Bank Shahr", r"مبلغ:\s*([\d,]+)\s*ریال", 20, &[], &[]),
    rule(
        "maskan",
        "Bank Maskan",
        r"انتقال\s*اینترنت:\D*([\d,]+)",
        30,
        &[],
        &["برداشت"],
    ),
    rule("parsian", "Bank Parsian", r"مبلغ:\s*([\d,]+)\s*\+", 30, &[], &[]),
    rule(
        "pasargad",
        "Bank Pasargad / Vipad",
        r"\+([\d,]+)",
        45,
        &[],
        WITHDRAW_BUY_PIN,
    ),
    rule(
        "refah",
        "Bank Refah",
        r"(?:کارت|واریز)\s*([\d,]+)\s*\+",
        30,
        &[],
        WITHDRAW_OR_BUY,
    ),
    rule(
        "refah",
        "Bank Refah",
        r"([\d,]+)\+",
        50,
        &["رفاه", "کارت"],
        WITHDRAW_OR_BUY,
    ),
    rule("gharz", "Gharzolhasaneh", r"([\d,]+)\+", 55, &[], WITHDRAW_OR_BUY),
];

pub fn sorted_bank_rules() -> Vec<&'static BankSmsRule> {
    let mut rules: Vec<&BankSmsRule> = BANK_SMS_RULES.iter().collect();
    rules.sort_by_key(|rule| (rule.priority, rule.bank_id));
    rules
}

fn compiled_rules() -> &'static [(&'static BankSmsRule, Regex)] {
    static RULES: LazyLock<Vec<(&'static BankSmsRule, Regex)>> = LazyLock::new(|| {
        sorted_bank_rules()
            .into_iter()
            .map(|rule| {
                let regex =
                    Regex::new(&format!("(?im){}", rule.pattern)).expect("bank SMS rule patterns are valid");
                (rule, regex)
            })
            .collect()
    });
    &RULES
}

fn forwarder_footer() -> &'static Regex {
    static FOOTER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)(?:\r?\n)\s*SIM\d*_.*$").expect("valid footer pattern"));
    &FOOTER
}

fn digit_class() -> &'static Regex {
    static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d").expect("valid pattern"));
    &DIGITS
}

fn translate_char(ch: char) -> char {
    match ch {
        '۰'..='۹' => char::from(b'0' + (ch as u32 - '۰' as u32) as u8),
        '٠'..='٩' => char::from(b'0' + (ch as u32 - '٠' as u32) as u8),
        'ي' => 'ی',
        'ك' => 'ک',
        'ة' => 'ه',
        other => other,
    }
}

pub fn normalize_sms_text(text: &str) -> String {
    let cleaned: String = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .map(translate_char)
        .collect();
    let cleaned = forwarder_footer().replace_all(&cleaned, "");
    py_strip(&cleaned).to_string()
}

pub fn parse_amount_digits(raw: &str) -> Option<i64> {
    let mut value: i64 = 0;
    let mut seen = false;
    for found in digit_class().find_iter(raw) {
        let ch = found.as_str().chars().next()?;
        let digit = decimal_value(ch as u32)?;
        value = value.checked_mul(10)?.checked_add(i64::from(digit))?;
        seen = true;
    }
    (seen && value > 0).then_some(value)
}

fn rule_allowed(rule: &BankSmsRule, text: &str) -> bool {
    if rule.reject_any.iter().any(|token| text.contains(token)) {
        return false;
    }
    rule.require_any.is_empty() || rule.require_any.iter().any(|token| text.contains(token))
}

fn to_rial(raw_amount: i64, unit: AmountUnit) -> Option<i64> {
    match unit {
        AmountUnit::Toman => raw_amount.checked_mul(10),
        AmountUnit::Rial => Some(raw_amount),
    }
}

pub fn extract_deposit_rial(sms_text: &str) -> Option<ParsedDeposit> {
    let text = normalize_sms_text(sms_text);
    if text.is_empty() {
        return None;
    }
    for (rule, pattern) in compiled_rules() {
        if !rule_allowed(rule, &text) {
            continue;
        }
        let Some(captures) = pattern.captures(&text) else {
            continue;
        };
        let Some(raw_amount) = captures
            .get(1)
            .and_then(|group| parse_amount_digits(group.as_str()))
        else {
            continue;
        };
        let Some(amount_rial) = to_rial(raw_amount, rule.unit).filter(|amount| *amount > 0) else {
            continue;
        };
        return Some(ParsedDeposit {
            bank_id: rule.bank_id,
            bank_name: rule.name,
            amount_rial,
            raw_amount,
            unit: rule.unit,
        });
    }
    None
}

pub fn build_sms_envelope(
    json_body: Option<&Map<String, Value>>,
    form_body: Option<&Map<String, Value>>,
) -> Option<SmsWebhookEnvelope> {
    let mut data: Map<String, Value> = Map::new();
    if let Some(form) = form_body {
        for (key, value) in form {
            data.insert(key.clone(), value.clone());
        }
    }
    if let Some(json) = json_body {
        for (key, value) in json {
            data.insert(key.clone(), value.clone());
        }
    }

    let text = first_str(&data, &["text", "content", "msg", "message", "body"])?;
    Some(SmsWebhookEnvelope {
        text,
        sender: first_str(&data, &["from", "sender"]),
        timestamp: first_str(&data, &["timestamp", "time", "ts"]),
        key: first_str(&data, &["key", "secret", "api_key"]),
        message_id: first_str(&data, &["id"]),
        is_test: to_bool(data.get("test")) == Some(true),
        is_deposit: to_bool(data.get("is_deposit")),
        amount_rial: forwarded_amount_rial(&data),
    })
}

fn to_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => match py_strip(text).to_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn forwarded_amount_rial(data: &Map<String, Value>) -> Option<i64> {
    let raw = match data.get("amount")? {
        Value::Null | Value::Bool(_) => return None,
        Value::Number(number) if number.is_f64() => {
            let float = number.as_f64()?;
            if !float.is_finite() {
                return None;
            }
            Value::from(float.trunc() as i64)
        }
        other => other.clone(),
    };
    let amount = parse_amount_digits(&py_str(&raw))?;
    let unit = match data.get("unit") {
        Some(value) if crate::pyval::truthy(Some(value)) => py_str(value),
        _ => AmountUnit::Rial.as_str().to_string(),
    };
    let unit = py_strip(&unit).to_lowercase();
    if unit == AmountUnit::Toman.as_str() {
        return to_rial(amount, AmountUnit::Toman);
    }
    if unit != AmountUnit::Rial.as_str() {
        return None;
    }
    Some(amount)
}

fn first_str(data: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| match data.get(*key) {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = py_str(value);
            let text = py_strip(&text);
            (!text.is_empty()).then(|| text.to_string())
        }
    })
}
