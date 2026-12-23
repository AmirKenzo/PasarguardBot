use std::collections::HashMap;

use regex::{Regex, RegexBuilder};

pub type Row = HashMap<String, Option<String>>;

pub fn col<'a>(row: &'a Row, key: &str) -> Option<&'a str> {
    row.get(key).and_then(|value| value.as_deref())
}

fn escape_char(ch: char) -> char {
    match ch {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '0' => '\0',
        'b' => '\u{8}',
        'Z' => '\u{1a}',
        other => other,
    }
}

fn split_columns(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|c| c.trim().trim_matches('`').to_string())
        .collect()
}

fn split_top_level(body: &str) -> Vec<&str> {
    let bytes = body.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth: i64 = 0;
    let mut in_string = false;
    let mut quote = 0u8;
    let mut i = 0;
    let n = bytes.len();
    while i < n {
        let ch = bytes[i];
        if in_string {
            if ch == b'\\' && i + 1 < n {
                i += 1;
                while i + 1 < n && !body.is_char_boundary(i + 1) {
                    i += 1;
                }
                i += 1;
                continue;
            }
            if ch == quote {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match ch {
            b'\'' | b'"' => {
                in_string = true;
                quote = ch;
            }
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < n {
        parts.push(&body[start..]);
    }
    parts
}

fn columns_from_create_table(sql_text: &str, table_name: &str) -> Vec<String> {
    let pattern = format!(
        r"CREATE TABLE\s+`{}`\s*\((?P<body>.*?)\)\s*ENGINE",
        regex::escape(table_name)
    );
    let Ok(re) = RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .dot_matches_new_line(true)
        .build()
    else {
        return Vec::new();
    };
    let Some(caps) = re.captures(sql_text) else {
        return Vec::new();
    };
    let body = caps.name("body").map(|m| m.as_str()).unwrap_or_default();
    let mut columns = Vec::new();
    for raw_def in split_top_level(body) {
        let raw_def = raw_def.trim();
        if let Some(rest) = raw_def.strip_prefix('`')
            && let Some(end) = rest.find('`')
        {
            columns.push(rest[..end].to_string());
        }
    }
    columns
}

fn read_sql_tuple(text: &str, pos: usize) -> Result<(Vec<&str>, usize), String> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = pos + 1;
    let mut start = i;
    let mut values = Vec::new();
    let mut in_string = false;
    let mut quote = 0u8;
    while i < n {
        let ch = bytes[i];
        if in_string {
            if ch == b'\\' && i + 1 < n {
                i += 1;
                while i + 1 < n && !text.is_char_boundary(i + 1) {
                    i += 1;
                }
                i += 1;
                continue;
            }
            if ch == quote {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match ch {
            b'\'' | b'"' => {
                in_string = true;
                quote = ch;
            }
            b',' => {
                values.push(text[start..i].trim());
                start = i + 1;
            }
            b')' => {
                values.push(text[start..i].trim());
                return Ok((values, i + 1));
            }
            _ => {}
        }
        i += 1;
    }
    Err("Unterminated SQL value tuple in dump".to_string())
}

fn unescape_sql_value(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("NULL") {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0] == bytes[bytes.len() - 1] && matches!(bytes[0], b'\'' | b'"') {
        let quote = bytes[0] as char;
        let inner: Vec<char> = raw[1..raw.len() - 1].chars().collect();
        let mut out = String::with_capacity(inner.len());
        let n = inner.len();
        let mut i = 0;
        while i < n {
            let ch = inner[i];
            if ch == '\\' && i + 1 < n {
                out.push(escape_char(inner[i + 1]));
                i += 2;
                continue;
            }
            if ch == quote && i + 1 < n && inner[i + 1] == quote {
                out.push(quote);
                i += 2;
                continue;
            }
            out.push(ch);
            i += 1;
        }
        return Some(out);
    }
    Some(raw.to_string())
}

fn insert_pattern(table_name: &str) -> Result<Regex, String> {
    let pattern = format!(
        r"INSERT INTO\s+`{}`\s*(?:\((?P<columns>[^)]*)\)\s*)?VALUES\s*",
        regex::escape(table_name)
    );
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .map_err(|err| err.to_string())
}

pub fn iter_insert_rows(sql_text: &str, table_name: &str) -> Result<Vec<Row>, String> {
    let pattern = insert_pattern(table_name)?;
    let bytes = sql_text.as_bytes();
    let n = bytes.len();
    let mut fallback_columns: Option<Vec<String>> = None;
    let mut rows = Vec::new();
    for caps in pattern.captures_iter(sql_text) {
        let columns = match caps.name("columns").map(|m| m.as_str()) {
            Some(group) if !group.is_empty() => split_columns(group),
            _ => fallback_columns
                .get_or_insert_with(|| columns_from_create_table(sql_text, table_name))
                .clone(),
        };
        let mut i = caps.get(0).map(|m| m.end()).unwrap_or(n);
        while i < n {
            while i < n && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b',') {
                i += 1;
            }
            if i >= n || bytes[i] != b'(' {
                break;
            }
            let (raw_values, next) = read_sql_tuple(sql_text, i)?;
            i = next;
            rows.push(
                columns
                    .iter()
                    .zip(raw_values)
                    .map(|(col, val)| (col.clone(), unescape_sql_value(val)))
                    .collect(),
            );
        }
    }
    Ok(rows)
}
