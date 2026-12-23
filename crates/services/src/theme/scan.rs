use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;

const TELEGRAM_HTML_TAGS: [&str; 16] = [
    "b",
    "strong",
    "i",
    "em",
    "u",
    "ins",
    "s",
    "strike",
    "del",
    "span",
    "tg-spoiler",
    "a",
    "code",
    "pre",
    "blockquote",
    "tg-emoji",
];

fn translate_digits(text: &str) -> Vec<char> {
    text.chars()
        .map(|ch| match ch {
            '\u{06f0}'..='\u{06f9}' => char::from(b'0' + (ch as u32 - 0x06f0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (ch as u32 - 0x0660) as u8),
            other => other,
        })
        .collect()
}

fn is_digit(ch: Option<&char>) -> bool {
    ch.is_some_and(char::is_ascii_digit)
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn has_card_number(chars: &[char]) -> bool {
    'start: for start in 0..chars.len() {
        if !chars[start].is_ascii_digit() || (start > 0 && chars[start - 1].is_ascii_digit()) {
            continue;
        }
        let mut pos = start;
        for _ in 0..15 {
            if !is_digit(chars.get(pos)) {
                continue 'start;
            }
            pos += 1;
            if matches!(chars.get(pos), Some(' ' | '-')) && is_digit(chars.get(pos + 1)) {
                pos += 1;
            }
        }
        if is_digit(chars.get(pos)) && !is_digit(chars.get(pos + 1)) {
            return true;
        }
    }
    false
}

fn has_phone(chars: &[char]) -> bool {
    for start in 0..chars.len() {
        if start > 0 && chars[start - 1].is_ascii_digit() {
            continue;
        }
        for prefix in ["+98", "0098", "0"] {
            let prefix: Vec<char> = prefix.chars().collect();
            if !chars[start..].starts_with(&prefix) {
                continue;
            }
            let pos = start + prefix.len();
            if chars.get(pos) != Some(&'9') {
                continue;
            }
            let digits = (pos + 1..pos + 10).all(|i| is_digit(chars.get(i)));
            if digits && !is_digit(chars.get(pos + 10)) {
                return true;
            }
        }
    }
    false
}

fn has_link(chars: &[char]) -> bool {
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let followed = |end: usize| lower.get(end).is_some_and(|c| !c.is_whitespace());
    for start in 0..lower.len() {
        for prefix in ["https://", "http://", "telegram.me/", "t.me/"] {
            let prefix: Vec<char> = prefix.chars().collect();
            if !lower[start..].starts_with(&prefix) || !followed(start + prefix.len()) {
                continue;
            }
            if prefix.len() == 5 && start > 0 && (is_word(chars[start - 1]) || chars[start - 1] == '.') {
                continue;
            }
            return true;
        }
    }
    false
}

fn has_username(chars: &[char]) -> bool {
    for (start, ch) in chars.iter().enumerate() {
        if *ch != '@' {
            continue;
        }
        if start > 0 {
            let prev = chars[start - 1];
            if is_word(prev) || prev == '@' || prev == '/' {
                continue;
            }
        }
        if !chars.get(start + 1).is_some_and(char::is_ascii_alphabetic) {
            continue;
        }
        let tail = chars[start + 2..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .count();
        if tail >= 3 {
            return true;
        }
    }
    false
}

type Check = fn(&[char]) -> bool;

pub fn sensitive_hints(text: Option<&str>) -> Vec<String> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let chars = translate_digits(text);
    let checks: [(&str, Check); 4] = [
        ("card_number", has_card_number),
        ("phone", has_phone),
        ("link", has_link),
        ("username", has_username),
    ];
    checks
        .into_iter()
        .filter(|(_, check)| check(&chars))
        .map(|(code, _)| code.to_string())
        .collect()
}

pub fn placeholders_of(text: Option<&str>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let chars: Vec<char> = text.unwrap_or("").chars().collect();
    let mut pos = 0;
    while pos < chars.len() {
        if chars[pos] != '{' || (pos > 0 && chars[pos - 1] == '{') {
            pos += 1;
            continue;
        }
        let name_start = pos + 1;
        let first_ok = chars
            .get(name_start)
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == '_');
        if !first_ok {
            pos += 1;
            continue;
        }
        let mut cursor = name_start + 1;
        while chars.get(cursor).is_some_and(|c| is_word(*c) || *c == '.') {
            cursor += 1;
        }
        let name_end = cursor;
        if matches!(chars.get(cursor), Some('!' | ':')) {
            cursor += 1;
            while chars.get(cursor).is_some_and(|c| *c != '{' && *c != '}') {
                cursor += 1;
            }
        }
        if chars.get(cursor) == Some(&'}') && chars.get(cursor + 1) != Some(&'}') {
            found.insert(chars[name_start..name_end].iter().collect());
            pos = cursor + 1;
        } else {
            pos += 1;
        }
    }
    found
}

pub fn has_html_tag(text: &str) -> bool {
    static TAG: OnceLock<Option<Regex>> = OnceLock::new();
    TAG.get_or_init(|| Regex::new(r"</?[A-Za-z][\w-]*[^>]*>").ok())
        .as_ref()
        .is_some_and(|re| re.is_match(text))
}

fn tag_name(text: &str) -> String {
    text.chars()
        .take_while(|c| !matches!(c, '\t' | '\n' | '\r' | '\x0c' | ' ' | '/' | '>' | '\0'))
        .collect::<String>()
        .to_ascii_lowercase()
}

fn find_tag_end(text: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (index, ch) in text.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(index),
            None => {}
        }
    }
    None
}

pub fn html_is_broken(text: &str) -> bool {
    let mut stack: Vec<String> = Vec::new();
    let mut broken = false;
    let mut rest = text;
    while let Some(index) = rest.find('<') {
        let after = &rest[index + 1..];
        let next = after.chars().next();
        if next == Some('/') && after[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            if let Some(end) = after.find('>') {
                let name = tag_name(&after[1..end]);
                if stack.last() == Some(&name) {
                    stack.pop();
                } else {
                    broken = true;
                }
                rest = &after[end + 1..];
                continue;
            }
        } else if next.is_some_and(|c| c.is_ascii_alphabetic()) {
            if let Some(end) = find_tag_end(after) {
                let inner = &after[..end];
                let name = tag_name(inner);
                if !TELEGRAM_HTML_TAGS.contains(&name.as_str()) {
                    broken = true;
                }
                if !inner.trim_end().ends_with('/') {
                    stack.push(name);
                }
                rest = &after[end + 1..];
                continue;
            }
        } else if next == Some('!') || next == Some('?') {
            let close = if after.starts_with("!--") { "-->" } else { ">" };
            if let Some(end) = after.find(close) {
                rest = &after[end + close.len()..];
                continue;
            }
        }
        rest = after;
    }
    broken || !stack.is_empty()
}
