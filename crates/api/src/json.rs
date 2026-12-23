use std::fmt;
use std::io;

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::{Map, Number, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum JsonError {
    Decode {
        msg: &'static str,
        pos: usize,
        lineno: usize,
        colno: usize,
    },
    Unicode(String),
    NonFinite,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode {
                msg,
                pos,
                lineno,
                colno,
            } => {
                write!(f, "{msg}: line {lineno} column {colno} (char {pos})")
            }
            Self::Unicode(message) => f.write_str(message),
            Self::NonFinite => f.write_str("non-finite number"),
        }
    }
}

impl std::error::Error for JsonError {}

pub fn loads(bytes: &[u8]) -> Result<Value, JsonError> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|err| JsonError::Unicode(utf8_message(bytes, &err)))?;
    loads_str(text)
}

pub fn loads_str(text: &str) -> Result<Value, JsonError> {
    if text.starts_with('\u{feff}') {
        return Err(JsonError::Decode {
            msg: "Unexpected UTF-8 BOM (decode using utf-8-sig)",
            pos: 0,
            lineno: 1,
            colno: 1,
        });
    }
    let chars: Vec<char> = text.chars().collect();
    let parser = Parser { chars: &chars };
    let start = parser.skip_ws(0);
    let (value, end) = parser
        .value(start)
        .map_err(|pos| parser.fail("Expecting value", pos))??;
    let end = parser.skip_ws(end);
    if end != chars.len() {
        return Err(parser.fail("Extra data", end));
    }
    Ok(value)
}

fn utf8_message(bytes: &[u8], err: &std::str::Utf8Error) -> String {
    let position = err.valid_up_to();
    let byte = bytes[position];
    let reason = match err.error_len() {
        None => "unexpected end of data",
        Some(_) if (0x80..0xc2).contains(&byte) || byte > 0xf4 => "invalid start byte",
        Some(_) => "invalid continuation byte",
    };
    format!("'utf-8' codec can't decode byte 0x{byte:02x} in position {position}: {reason}")
}

struct Parser<'a> {
    chars: &'a [char],
}

type Step = Result<(Value, usize), JsonError>;

impl Parser<'_> {
    fn fail(&self, msg: &'static str, pos: usize) -> JsonError {
        let before = &self.chars[..pos.min(self.chars.len())];
        let lineno = before.iter().filter(|ch| **ch == '\n').count() + 1;
        let colno = match before.iter().rposition(|ch| *ch == '\n') {
            Some(newline) => pos - newline,
            None => pos + 1,
        };
        JsonError::Decode {
            msg,
            pos,
            lineno,
            colno,
        }
    }

    fn at(&self, pos: usize) -> Option<char> {
        self.chars.get(pos).copied()
    }

    fn skip_ws(&self, mut pos: usize) -> usize {
        while matches!(self.at(pos), Some(' ' | '\t' | '\n' | '\r')) {
            pos += 1;
        }
        pos
    }

    fn starts_with(&self, pos: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(offset, ch)| self.at(pos + offset) == Some(ch))
    }

    fn value(&self, pos: usize) -> Result<Step, usize> {
        let Some(ch) = self.at(pos) else {
            return Err(pos);
        };
        Ok(match ch {
            '"' => self.string(pos + 1).map(|(text, end)| (Value::String(text), end)),
            '{' => self.object(pos + 1),
            '[' => self.array(pos + 1),
            'n' if self.starts_with(pos, "null") => Ok((Value::Null, pos + 4)),
            't' if self.starts_with(pos, "true") => Ok((Value::Bool(true), pos + 4)),
            'f' if self.starts_with(pos, "false") => Ok((Value::Bool(false), pos + 5)),
            'N' if self.starts_with(pos, "NaN") => Err(JsonError::NonFinite),
            'I' if self.starts_with(pos, "Infinity") => Err(JsonError::NonFinite),
            '-' if self.starts_with(pos, "-Infinity") => Err(JsonError::NonFinite),
            _ => return self.number(pos).ok_or(pos),
        })
    }

    fn number(&self, pos: usize) -> Option<Step> {
        let mut end = pos;
        if self.at(end) == Some('-') {
            end += 1;
        }
        match self.at(end) {
            Some('0') => end += 1,
            Some('1'..='9') => {
                while matches!(self.at(end), Some('0'..='9')) {
                    end += 1;
                }
            }
            _ => return None,
        }
        let int_end = end;
        if self.at(end) == Some('.') && matches!(self.at(end + 1), Some('0'..='9')) {
            end += 1;
            while matches!(self.at(end), Some('0'..='9')) {
                end += 1;
            }
        }
        if matches!(self.at(end), Some('e' | 'E')) {
            let mut exp = end + 1;
            if matches!(self.at(exp), Some('+' | '-')) {
                exp += 1;
            }
            if matches!(self.at(exp), Some('0'..='9')) {
                while matches!(self.at(exp), Some('0'..='9')) {
                    exp += 1;
                }
                end = exp;
            }
        }
        let text: String = self.chars[pos..end].iter().collect();
        if end == int_end {
            if let Ok(int) = text.parse::<i64>() {
                return Some(Ok((Value::Number(int.into()), end)));
            }
            if let Ok(int) = text.parse::<u64>() {
                return Some(Ok((Value::Number(int.into()), end)));
            }
        }
        let float: f64 = text.parse().ok()?;
        Some(match Number::from_f64(float) {
            Some(number) if float.is_finite() => Ok((Value::Number(number), end)),
            _ => Err(JsonError::NonFinite),
        })
    }

    fn string(&self, start: usize) -> Result<(String, usize), JsonError> {
        let mut out = String::new();
        let mut pos = start;
        loop {
            let Some(ch) = self.at(pos) else {
                return Err(self.fail("Unterminated string starting at", start - 1));
            };
            match ch {
                '"' => return Ok((out, pos + 1)),
                '\\' => {
                    let Some(esc) = self.at(pos + 1) else {
                        return Err(self.fail("Unterminated string starting at", start - 1));
                    };
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let (unit, next) = self.unicode_escape(pos + 1)?;
                            pos = next;
                            out.push(unit);
                            continue;
                        }
                        _ => return Err(self.fail("Invalid \\escape", pos)),
                    }
                    pos += 2;
                }
                ch if (ch as u32) < 0x20 => {
                    return Err(self.fail("Invalid control character at", pos));
                }
                ch => {
                    out.push(ch);
                    pos += 1;
                }
            }
        }
    }

    fn hex4(&self, u_pos: usize) -> Result<u32, JsonError> {
        let digits: String = (1..=4).filter_map(|offset| self.at(u_pos + offset)).collect();
        if digits.chars().count() != 4 || !digits.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(self.fail("Invalid \\uXXXX escape", u_pos));
        }
        Ok(u32::from_str_radix(&digits, 16).unwrap_or(0))
    }

    fn unicode_escape(&self, u_pos: usize) -> Result<(char, usize), JsonError> {
        let first = self.hex4(u_pos)?;
        let after = u_pos + 5;
        if (0xd800..0xdc00).contains(&first)
            && self.at(after) == Some('\\')
            && self.at(after + 1) == Some('u')
        {
            let second = self.hex4(after + 1)?;
            if (0xdc00..0xe000).contains(&second) {
                let combined = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                return Ok((char::from_u32(combined).unwrap_or('\u{fffd}'), after + 6));
            }
        }
        Ok((char::from_u32(first).unwrap_or('\u{fffd}'), after))
    }

    fn object(&self, start: usize) -> Step {
        let mut map = Map::new();
        let mut pos = self.skip_ws(start);
        match self.at(pos) {
            Some('}') => return Ok((Value::Object(map), pos + 1)),
            Some('"') => {}
            _ => return Err(self.fail("Expecting property name enclosed in double quotes", pos)),
        }
        loop {
            let (key, after_key) = self.string(pos + 1)?;
            pos = self.skip_ws(after_key);
            if self.at(pos) != Some(':') {
                return Err(self.fail("Expecting ':' delimiter", pos));
            }
            pos = self.skip_ws(pos + 1);
            let (value, after_value) = self.value(pos).map_err(|at| self.fail("Expecting value", at))??;
            map.insert(key, value);
            pos = self.skip_ws(after_value);
            match self.at(pos) {
                Some('}') => return Ok((Value::Object(map), pos + 1)),
                Some(',') => {}
                _ => return Err(self.fail("Expecting ',' delimiter", pos)),
            }
            let comma = pos;
            pos = self.skip_ws(pos + 1);
            match self.at(pos) {
                Some('"') => {}
                Some('}') => {
                    return Err(self.fail("Illegal trailing comma before end of object", comma));
                }
                _ => {
                    return Err(self.fail("Expecting property name enclosed in double quotes", pos));
                }
            }
        }
    }

    fn array(&self, start: usize) -> Step {
        let mut items = Vec::new();
        let mut pos = self.skip_ws(start);
        if self.at(pos) == Some(']') {
            return Ok((Value::Array(items), pos + 1));
        }
        loop {
            let (value, after_value) = self.value(pos).map_err(|at| self.fail("Expecting value", at))??;
            items.push(value);
            pos = self.skip_ws(after_value);
            match self.at(pos) {
                Some(']') => return Ok((Value::Array(items), pos + 1)),
                Some(',') => {}
                _ => return Err(self.fail("Expecting ',' delimiter", pos)),
            }
            let comma = pos;
            pos = self.skip_ws(pos + 1);
            if self.at(pos) == Some(']') {
                return Err(self.fail("Illegal trailing comma before end of array", comma));
            }
        }
    }
}

pub fn pydantic_float(value: f64) -> String {
    if !value.is_finite() {
        return "null".into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = format!("{value:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-5..16).contains(&exp) {
        let plain = format!("{value}");
        if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        }
    } else if exp < 0 {
        format!("{mantissa}e{exp}")
    } else {
        format!("{mantissa}e+{exp}")
    }
}

#[derive(Clone, Copy)]
enum FloatStyle {
    Pydantic,
    Python,
}

struct CompactFormatter(FloatStyle);

impl Formatter for CompactFormatter {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        let text = match self.0 {
            FloatStyle::Pydantic => pydantic_float(value),
            FloatStyle::Python => pgb_domain::pyfmt::float_repr(value),
        };
        writer.write_all(text.as_bytes())
    }

    fn write_f32<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f32) -> io::Result<()> {
        self.write_f64(writer, f64::from(value))
    }
}

fn write_with<T: Serialize + ?Sized>(value: &T, style: FloatStyle) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, CompactFormatter(style));
    value.serialize(&mut serializer)?;
    Ok(out)
}

pub fn to_model_bytes<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    write_with(value, FloatStyle::Pydantic)
}

pub fn to_python_bytes<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    write_with(value, FloatStyle::Python)
}

pub mod ser {
    use serde::Serializer;

    pub fn opt_int_as_string<S: Serializer>(value: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.collect_str(value),
            None => serializer.serialize_none(),
        }
    }
}
