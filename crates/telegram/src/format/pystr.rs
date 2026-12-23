use std::fmt;

pub type PyStr = Vec<u32>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(pub String);

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

pub fn add_surrogate(text: &str) -> PyStr {
    text.encode_utf16().map(u32::from).collect()
}

pub fn py_chars(text: &str) -> PyStr {
    text.chars().map(u32::from).collect()
}

pub fn del_surrogate(text: &[u32]) -> Result<String, FormatError> {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    for &cp in text {
        if cp > 0xFFFF {
            let v = cp - 0x10000;
            units.push(0xD800 + (v >> 10) as u16);
            units.push(0xDC00 + (v & 0x3FF) as u16);
        } else {
            units.push(cp as u16);
        }
    }
    String::from_utf16(&units)
        .map_err(|_| FormatError("UnicodeDecodeError: 'utf-16' codec can't decode lone surrogate".into()))
}

pub fn is_py_space(cp: u32) -> bool {
    matches!(
        cp,
        0x09..=0x0D
            | 0x1C..=0x20
            | 0x85
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
    )
}

pub fn py_strip(text: &[u32]) -> &[u32] {
    let start = text.iter().position(|&c| !is_py_space(c)).unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&c| !is_py_space(c))
        .map_or(start, |p| p + 1);
    &text[start..end.max(start)]
}

pub fn py_strip_str(text: &str) -> &str {
    text.trim_matches(|c: char| is_py_space(u32::from(c)))
}

pub fn find(haystack: &[u32], needle: &[u32], start: usize) -> Option<usize> {
    if needle.is_empty() {
        return (start <= haystack.len()).then_some(start);
    }
    if start >= haystack.len() || needle.len() > haystack.len() - start {
        return None;
    }
    (start..=haystack.len() - needle.len()).find(|&i| haystack[i..].starts_with(needle))
}

pub fn find_char(haystack: &[u32], ch: char, start: usize) -> Option<usize> {
    let ch = u32::from(ch);
    haystack
        .get(start..)?
        .iter()
        .position(|&c| c == ch)
        .map(|p| p + start)
}

pub fn starts_with_at(haystack: &[u32], at: usize, prefix: &str) -> bool {
    (at..)
        .zip(prefix.chars())
        .all(|(index, ch)| haystack.get(index) == Some(&u32::from(ch)))
}

pub fn is_ascii_alpha(cp: u32) -> bool {
    matches!(cp, 0x41..=0x5A | 0x61..=0x7A)
}

pub fn is_ascii_digit(cp: u32) -> bool {
    matches!(cp, 0x30..=0x39)
}

pub fn is_ascii_hex(cp: u32) -> bool {
    is_ascii_digit(cp) || matches!(cp, 0x41..=0x46 | 0x61..=0x66)
}

pub fn decimal_value(cp: u32) -> Option<u32> {
    const ZEROS: &[u32] = &[
        0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
        0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
        0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
        0xFF10,
    ];
    ZEROS
        .iter()
        .find(|&&zero| (zero..zero + 10).contains(&cp))
        .map(|&zero| cp - zero)
}

pub fn py_int(text: &[u32]) -> Option<i64> {
    let text = py_strip(text);
    let (negative, digits) = match text.first() {
        Some(&0x2D) => (true, &text[1..]),
        Some(&0x2B) => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_underscore = true;
    for (index, &cp) in digits.iter().enumerate() {
        if cp == u32::from('_') {
            if previous_underscore || index + 1 == digits.len() {
                return None;
            }
            previous_underscore = true;
            continue;
        }
        let digit = decimal_value(cp)?;
        value = value.checked_mul(10)?.checked_add(i128::from(digit))?;
        if value > i128::from(i64::MAX) + 1 {
            return None;
        }
        previous_underscore = false;
    }
    let value = if negative { -value } else { value };
    i64::try_from(value).ok()
}

pub fn py_int_str(text: &str) -> Option<i64> {
    py_int(&py_chars(text))
}

pub fn py_lower(text: &[u32]) -> PyStr {
    let mut out = Vec::with_capacity(text.len());
    for &cp in text {
        match char::from_u32(cp) {
            Some(ch) => out.extend(ch.to_lowercase().map(u32::from)),
            None => out.push(cp),
        }
    }
    out
}

pub fn to_string_lossy(text: &[u32]) -> String {
    text.iter()
        .map(|&cp| char::from_u32(cp).unwrap_or('\u{FFFD}'))
        .collect()
}

pub fn within_surrogate(text: &[u32], index: usize) -> bool {
    1 < index
        && index < text.len()
        && (0xD800..=0xDBFF).contains(&text[index - 1])
        && (0xD800..=0xDFFF).contains(&text[index])
}

pub fn strip_text(text: &[u32], entities: &mut Vec<super::Entity>) -> PyStr {
    if entities.is_empty() {
        return py_strip(text).to_vec();
    }
    let len_ori = text.len() as i64;
    let start = text.iter().position(|&c| !is_py_space(c)).unwrap_or(text.len());
    let left_offset = start as i64;
    let rest = &text[start..];
    let end = rest.iter().rposition(|&c| !is_py_space(c)).map_or(0, |p| p + 1);
    let stripped = rest[..end].to_vec();
    let len_final = stripped.len() as i64;
    debug_assert!(len_ori >= len_final);

    let mut index = entities.len();
    while index > 0 {
        index -= 1;
        let e = &mut entities[index];
        if e.length == 0 {
            entities.remove(index);
            continue;
        }
        if e.offset + e.length > left_offset {
            if e.offset >= left_offset {
                e.offset -= left_offset;
            } else {
                e.length = e.offset + e.length - left_offset;
                e.offset = 0;
            }
        } else {
            entities.remove(index);
            continue;
        }
        let e = &mut entities[index];
        if e.offset + e.length <= len_final {
            continue;
        }
        if e.offset >= len_final {
            entities.remove(index);
        } else {
            e.length = len_final - e.offset;
        }
    }
    stripped
}

pub fn html_escape(text: &[u32]) -> PyStr {
    let mut out = Vec::with_capacity(text.len());
    for &cp in text {
        match char::from_u32(cp) {
            Some('&') => out.extend("&amp;".chars().map(u32::from)),
            Some('<') => out.extend("&lt;".chars().map(u32::from)),
            Some('>') => out.extend("&gt;".chars().map(u32::from)),
            Some('"') => out.extend("&quot;".chars().map(u32::from)),
            Some('\'') => out.extend("&#x27;".chars().map(u32::from)),
            _ => out.push(cp),
        }
    }
    out
}
