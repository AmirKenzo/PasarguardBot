use std::collections::HashMap;
use std::hash::BuildHasher;

use indexmap::IndexMap;
use serde::Serialize;
use serde::ser::SerializeMap;
use serde_json::{Map, Value, json};

use crate::extract::UploadFile;

pub use pgb_api_macros::Validate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocPart {
    Key(String),
    Index(i64),
}

impl Serialize for LocPart {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Key(key) => serializer.serialize_str(key),
            Self::Index(index) => serializer.serialize_i64(*index),
        }
    }
}

impl From<&str> for LocPart {
    fn from(value: &str) -> Self {
        Self::Key(value.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ErrorItem {
    pub kind: String,
    pub loc: Vec<LocPart>,
    pub msg: String,
    pub input: Value,
    pub ctx: Option<Value>,
}

impl ErrorItem {
    pub fn new(kind: &str, loc: Vec<LocPart>, msg: impl Into<String>, input: Value) -> Self {
        Self {
            kind: kind.to_string(),
            loc,
            msg: msg.into(),
            input,
            ctx: None,
        }
    }

    pub fn with_ctx(mut self, ctx: Value) -> Self {
        self.ctx = Some(ctx);
        self
    }

    pub fn missing(loc: Vec<LocPart>) -> Self {
        Self::new("missing", loc, "Field required", Value::Null)
    }
}

impl Serialize for ErrorItem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", &self.kind)?;
        map.serialize_entry("loc", &self.loc)?;
        map.serialize_entry("msg", &self.msg)?;
        map.serialize_entry("input", &self.input)?;
        if let Some(ctx) = &self.ctx {
            map.serialize_entry("ctx", ctx)?;
        }
        map.end()
    }
}

#[derive(Default)]
pub struct Cx {
    loc: Vec<LocPart>,
    errors: Vec<ErrorItem>,
    missing_input_null: bool,
    files: Vec<Option<UploadFile>>,
}

impl Cx {
    pub fn body() -> Self {
        Self::at(&["body"])
    }

    pub fn at(prefix: &[&str]) -> Self {
        Self {
            loc: prefix.iter().map(|part| LocPart::from(*part)).collect(),
            ..Self::default()
        }
    }

    pub fn params(prefix: &str) -> Self {
        Self {
            missing_input_null: true,
            ..Self::at(&[prefix])
        }
    }

    pub(crate) fn with_files(mut self, files: Vec<UploadFile>) -> Self {
        self.files = files.into_iter().map(Some).collect();
        self
    }

    pub(crate) fn take_file(&mut self, index: usize) -> Option<UploadFile> {
        self.files.get_mut(index).and_then(Option::take)
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn into_errors(self) -> Vec<ErrorItem> {
        self.errors
    }

    pub fn error(&mut self, kind: &str, msg: impl Into<String>, input: &Value, ctx: Option<Value>) {
        self.errors.push(ErrorItem {
            kind: kind.to_string(),
            loc: self.loc.clone(),
            msg: msg.into(),
            input: input.clone(),
            ctx,
        });
    }

    pub fn nested<T>(&mut self, part: LocPart, f: impl FnOnce(&mut Self) -> T) -> T {
        self.loc.push(part);
        let result = f(self);
        self.loc.pop();
        result
    }

    pub fn field<T>(
        &mut self,
        object: &Map<String, Value>,
        key: &str,
        default: Option<fn() -> T>,
        validate: impl FnOnce(&Value, &mut Self) -> Option<T>,
    ) -> Option<T> {
        match object.get(key) {
            Some(value) => self.nested(LocPart::from(key), |cx| validate(value, cx)),
            None => match default {
                Some(default) => Some(default()),
                None => {
                    let input = if self.missing_input_null {
                        Value::Null
                    } else {
                        Value::Object(object.clone())
                    };
                    self.loc.push(LocPart::from(key));
                    self.error("missing", "Field required", &input, None);
                    self.loc.pop();
                    None
                }
            },
        }
    }
}

pub trait Validate: Sized {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self>;
}

pub trait ValidateFields: Sized {
    fn validate_fields(object: &Map<String, Value>, cx: &mut Cx) -> Option<Self>;
}

pub fn validate_model<T: ValidateFields>(value: &Value, cx: &mut Cx) -> Option<T> {
    match value {
        Value::Object(object) => T::validate_fields(object, cx),
        other => {
            cx.error(
                "model_attributes_type",
                "Input should be a valid dictionary or object to extract fields from",
                other,
                None,
            );
            None
        }
    }
}

pub fn run<T: Validate>(value: &Value, mut cx: Cx) -> Result<T, Vec<ErrorItem>> {
    match T::validate(value, &mut cx) {
        Some(parsed) if !cx.has_errors() => Ok(parsed),
        _ => Err(cx.into_errors()),
    }
}

impl Validate for Value {
    fn validate(value: &Value, _: &mut Cx) -> Option<Self> {
        Some(value.clone())
    }
}

impl Validate for String {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        match value {
            Value::String(text) => Some(text.clone()),
            other => {
                cx.error("string_type", "Input should be a valid string", other, None);
                None
            }
        }
    }
}

const BOOL_TRUE: [&str; 6] = ["1", "on", "t", "true", "y", "yes"];
const BOOL_FALSE: [&str; 6] = ["0", "off", "f", "false", "n", "no"];

impl Validate for bool {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let parsing = "Input should be a valid boolean, unable to interpret input";
        match value {
            Value::Bool(flag) => Some(*flag),
            Value::Number(number) => {
                if let Some(int) = number.as_i64() {
                    match int {
                        0 => Some(false),
                        1 => Some(true),
                        _ => {
                            cx.error("bool_parsing", parsing, value, None);
                            None
                        }
                    }
                } else if number.as_f64() == Some(0.0) {
                    Some(false)
                } else if number.as_f64() == Some(1.0) {
                    Some(true)
                } else if number.is_u64() {
                    cx.error("bool_parsing", parsing, value, None);
                    None
                } else {
                    cx.error("bool_type", "Input should be a valid boolean", value, None);
                    None
                }
            }
            Value::String(text) => {
                let lower = text.to_ascii_lowercase();
                if BOOL_TRUE.contains(&lower.as_str()) {
                    Some(true)
                } else if BOOL_FALSE.contains(&lower.as_str()) {
                    Some(false)
                } else {
                    cx.error("bool_parsing", parsing, value, None);
                    None
                }
            }
            other => {
                cx.error("bool_type", "Input should be a valid boolean", other, None);
                None
            }
        }
    }
}

const INT_PARSING: &str = "Input should be a valid integer, unable to parse string as an integer";
const INT_SIZE: &str = "Unable to parse input string as an integer, exceeded maximum size";

pub fn parse_int_text(text: &str) -> Result<i64, &'static str> {
    let trimmed = text.trim();
    let (sign, rest) = match trimmed.as_bytes().first() {
        Some(b'-') => ("-", &trimmed[1..]),
        Some(b'+') => ("", &trimmed[1..]),
        _ => ("", trimmed),
    };
    let (int_part, frac) = match rest.split_once('.') {
        Some((int_part, frac)) => (int_part, Some(frac)),
        None => (rest, None),
    };
    if let Some(frac) = frac
        && (frac.is_empty() || !frac.bytes().all(|b| b == b'0'))
    {
        return Err("int_parsing");
    }
    let digits = strip_digit_underscores(int_part).ok_or("int_parsing")?;
    format!("{sign}{digits}")
        .parse::<i64>()
        .map_err(|_| "int_parsing_size")
}

fn strip_digit_underscores(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() || !bytes[bytes.len() - 1].is_ascii_digit() {
        return None;
    }
    let mut out = String::with_capacity(bytes.len());
    let mut previous_underscore = false;
    for &byte in bytes {
        match byte {
            b'_' if previous_underscore => return None,
            b'_' => previous_underscore = true,
            digit if digit.is_ascii_digit() => {
                previous_underscore = false;
                out.push(digit as char);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn int_from_f64(value: &Value, float: f64, cx: &mut Cx) -> Option<i64> {
    if !float.is_finite() {
        cx.error("finite_number", "Input should be a finite number", value, None);
        return None;
    }
    if float.fract() != 0.0 {
        cx.error(
            "int_from_float",
            "Input should be a valid integer, got a number with a fractional part",
            value,
            None,
        );
        return None;
    }
    if float < -9.223_372_036_854_776e18 || float >= 9.223_372_036_854_776e18 {
        cx.error("int_parsing_size", INT_SIZE, value, None);
        return None;
    }
    Some(float as i64)
}

impl Validate for i64 {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        match value {
            Value::Bool(flag) => Some(i64::from(*flag)),
            Value::Number(number) => {
                if let Some(int) = number.as_i64() {
                    Some(int)
                } else if number.is_u64() {
                    cx.error("int_parsing_size", INT_SIZE, value, None);
                    None
                } else {
                    int_from_f64(value, number.as_f64().unwrap_or(f64::NAN), cx)
                }
            }
            Value::String(text) => match parse_int_text(text) {
                Ok(int) => Some(int),
                Err("int_parsing_size") => {
                    cx.error("int_parsing_size", INT_SIZE, value, None);
                    None
                }
                Err(_) => {
                    cx.error("int_parsing", INT_PARSING, value, None);
                    None
                }
            },
            other => {
                cx.error("int_type", "Input should be a valid integer", other, None);
                None
            }
        }
    }
}

impl Validate for i32 {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let wide = i64::validate(value, cx)?;
        match i32::try_from(wide) {
            Ok(narrow) => Some(narrow),
            Err(_) => {
                cx.error("int_parsing_size", INT_SIZE, value, None);
                None
            }
        }
    }
}

pub fn parse_float_text(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.contains('_') {
        let bytes = trimmed.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'_' {
                let before = index.checked_sub(1).map(|i| bytes[i]);
                let after = bytes.get(index + 1).copied();
                if !before.is_some_and(|b| b.is_ascii_digit()) || !after.is_some_and(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
        }
    }
    let cleaned: String = trimmed.chars().filter(|ch| *ch != '_').collect();
    if cleaned.is_empty()
        || !cleaned
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
    {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

impl Validate for f64 {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        match value {
            Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
            Value::Number(number) => number.as_f64(),
            Value::String(text) => match parse_float_text(text) {
                Some(float) => Some(float),
                None => {
                    cx.error(
                        "float_parsing",
                        "Input should be a valid number, unable to parse string as a number",
                        value,
                        None,
                    );
                    None
                }
            },
            other => {
                cx.error("float_type", "Input should be a valid number", other, None);
                None
            }
        }
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        match value {
            Value::Null => Some(None),
            other => T::validate(other, cx).map(Some),
        }
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Array(items) = value else {
            cx.error("list_type", "Input should be a valid list", value, None);
            return None;
        };
        let mut out = Vec::with_capacity(items.len());
        let mut failed = false;
        for (index, item) in items.iter().enumerate() {
            match cx.nested(LocPart::Index(index as i64), |cx| T::validate(item, cx)) {
                Some(parsed) => out.push(parsed),
                None => failed = true,
            }
        }
        (!failed).then_some(out)
    }
}

fn validate_dict<T: Validate>(value: &Value, cx: &mut Cx, mut insert: impl FnMut(String, T)) -> Option<()> {
    let Value::Object(object) = value else {
        cx.error("dict_type", "Input should be a valid dictionary", value, None);
        return None;
    };
    let mut failed = false;
    for (key, item) in object {
        match cx.nested(LocPart::Key(key.clone()), |cx| T::validate(item, cx)) {
            Some(parsed) => insert(key.clone(), parsed),
            None => failed = true,
        }
    }
    (!failed).then_some(())
}

impl Validate for Map<String, Value> {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let mut out = Map::new();
        validate_dict::<Value>(value, cx, |key, item| {
            out.insert(key, item);
        })?;
        Some(out)
    }
}

impl<T: Validate> Validate for IndexMap<String, T> {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let mut out = IndexMap::new();
        validate_dict::<T>(value, cx, |key, item| {
            out.insert(key, item);
        })?;
        Some(out)
    }
}

impl<T: Validate, S: BuildHasher + Default> Validate for HashMap<String, T, S> {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        let mut out = HashMap::default();
        validate_dict::<T>(value, cx, |key, item| {
            out.insert(key, item);
        })?;
        Some(out)
    }
}

pub trait FromChoices: Sized {
    fn from_choices(value: &Value, cx: &mut Cx, choices: &[&str]) -> Option<Self>;
}

pub fn expected_choices(choices: &[&str]) -> String {
    let quoted: Vec<String> = choices.iter().map(|choice| format!("'{choice}'")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

impl FromChoices for String {
    fn from_choices(value: &Value, cx: &mut Cx, choices: &[&str]) -> Option<Self> {
        if let Value::String(text) = value
            && choices.contains(&text.as_str())
        {
            return Some(text.clone());
        }
        let expected = expected_choices(choices);
        cx.error(
            "literal_error",
            format!("Input should be {expected}"),
            value,
            Some(json!({ "expected": expected })),
        );
        None
    }
}

impl FromChoices for Option<String> {
    fn from_choices(value: &Value, cx: &mut Cx, choices: &[&str]) -> Option<Self> {
        match value {
            Value::Null => Some(None),
            other => String::from_choices(other, cx, choices).map(Some),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    fn as_f64(self) -> f64 {
        match self {
            Self::Int(int) => int as f64,
            Self::Float(float) => float,
        }
    }

    fn json(self) -> Value {
        match self {
            Self::Int(int) => json!(int),
            Self::Float(float) => json!(float),
        }
    }

    fn text(self) -> String {
        match self {
            Self::Int(int) => int.to_string(),
            Self::Float(float) => pgb_domain::pyfmt::float_repr(float),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Bound {
    Ge(Num),
    Gt(Num),
    Le(Num),
    Lt(Num),
}

pub trait Numeric {
    fn numeric(&self) -> Option<f64>;

    fn check_bound(&self, input: &Value, cx: &mut Cx, bound: Bound) -> Option<()> {
        let Some(actual) = self.numeric() else {
            return Some(());
        };
        let (ok, kind, key, words, limit) = match bound {
            Bound::Ge(limit) => (
                actual >= limit.as_f64(),
                "greater_than_equal",
                "ge",
                "greater than or equal to",
                limit,
            ),
            Bound::Gt(limit) => (
                actual > limit.as_f64(),
                "greater_than",
                "gt",
                "greater than",
                limit,
            ),
            Bound::Le(limit) => (
                actual <= limit.as_f64(),
                "less_than_equal",
                "le",
                "less than or equal to",
                limit,
            ),
            Bound::Lt(limit) => (actual < limit.as_f64(), "less_than", "lt", "less than", limit),
        };
        if ok {
            return Some(());
        }
        let mut ctx = Map::new();
        ctx.insert(key.to_string(), limit.json());
        cx.error(
            kind,
            format!("Input should be {words} {}", limit.text()),
            input,
            Some(Value::Object(ctx)),
        );
        None
    }
}

impl Numeric for i64 {
    fn numeric(&self) -> Option<f64> {
        Some(*self as f64)
    }
}

impl Numeric for i32 {
    fn numeric(&self) -> Option<f64> {
        Some(f64::from(*self))
    }
}

impl Numeric for f64 {
    fn numeric(&self) -> Option<f64> {
        Some(*self)
    }
}

impl<T: Numeric> Numeric for Option<T> {
    fn numeric(&self) -> Option<f64> {
        self.as_ref().and_then(Numeric::numeric)
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub trait Length {
    fn length(&self) -> Option<(usize, bool, &'static str)>;

    fn check_min_length(&self, input: &Value, cx: &mut Cx, min: usize) -> Option<()> {
        let Some((actual, text, field_type)) = self.length() else {
            return Some(());
        };
        if actual >= min {
            return Some(());
        }
        if text {
            cx.error(
                "string_too_short",
                format!(
                    "String should have at least {}",
                    plural(min, "character", "characters")
                ),
                input,
                Some(json!({ "min_length": min })),
            );
        } else {
            cx.error(
                "too_short",
                format!(
                    "{field_type} should have at least {} after validation, not {actual}",
                    plural(min, "item", "items")
                ),
                input,
                Some(json!({ "field_type": field_type, "min_length": min, "actual_length": actual })),
            );
        }
        None
    }

    fn check_max_length(&self, input: &Value, cx: &mut Cx, max: usize) -> Option<()> {
        let Some((actual, text, field_type)) = self.length() else {
            return Some(());
        };
        if actual <= max {
            return Some(());
        }
        if text {
            cx.error(
                "string_too_long",
                format!(
                    "String should have at most {}",
                    plural(max, "character", "characters")
                ),
                input,
                Some(json!({ "max_length": max })),
            );
        } else {
            cx.error(
                "too_long",
                format!(
                    "{field_type} should have at most {} after validation, not {actual}",
                    plural(max, "item", "items")
                ),
                input,
                Some(json!({ "field_type": field_type, "max_length": max, "actual_length": actual })),
            );
        }
        None
    }
}

impl Length for String {
    fn length(&self) -> Option<(usize, bool, &'static str)> {
        Some((self.chars().count(), true, "String"))
    }
}

impl<T> Length for Vec<T> {
    fn length(&self) -> Option<(usize, bool, &'static str)> {
        Some((self.len(), false, "List"))
    }
}

impl Length for Map<String, Value> {
    fn length(&self) -> Option<(usize, bool, &'static str)> {
        Some((self.len(), false, "Dictionary"))
    }
}

impl<T> Length for IndexMap<String, T> {
    fn length(&self) -> Option<(usize, bool, &'static str)> {
        Some((self.len(), false, "Dictionary"))
    }
}

impl<T: Length> Length for Option<T> {
    fn length(&self) -> Option<(usize, bool, &'static str)> {
        self.as_ref().and_then(Length::length)
    }
}

pub struct Pattern {
    source: &'static str,
    regex: regex::Regex,
}

impl Pattern {
    pub fn new(source: &'static str) -> Self {
        Self {
            source,
            regex: regex::Regex::new(source).expect("valid field pattern"),
        }
    }
}

pub trait Text {
    fn text(&self) -> Option<&str>;

    fn check_pattern(&self, input: &Value, cx: &mut Cx, pattern: &Pattern) -> Option<()> {
        let Some(text) = self.text() else {
            return Some(());
        };
        if pattern.regex.is_match(text) {
            return Some(());
        }
        cx.error(
            "string_pattern_mismatch",
            format!("String should match pattern '{}'", pattern.source),
            input,
            Some(json!({ "pattern": pattern.source })),
        );
        None
    }
}

impl Text for String {
    fn text(&self) -> Option<&str> {
        Some(self)
    }
}

impl Text for Option<String> {
    fn text(&self) -> Option<&str> {
        self.as_deref()
    }
}
