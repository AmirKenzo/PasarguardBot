use super::pystr::{FormatError, py_strip_str};

const WHATWG_C0_CONTROL_OR_SPACE: fn(char) -> bool = |c| c <= ' ';

struct SplitUrl {
    scheme: String,
    netloc: String,
    path: String,
}

fn urlparse(url: &str) -> Result<SplitUrl, FormatError> {
    let url: String = url
        .trim_start_matches(WHATWG_C0_CONTROL_OR_SPACE)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    let mut scheme = String::new();
    if let Some(i) = rest.find(':')
        && i > 0
    {
        let head = &rest[..i];
        let first = head.chars().next().unwrap_or(' ');
        if first.is_ascii_alphabetic()
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            scheme = head.to_ascii_lowercase();
            rest = &rest[i + 1..];
        }
    }
    let mut netloc = String::new();
    if let Some(after) = rest.strip_prefix("//") {
        let delim = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = after[..delim].to_string();
        rest = &after[delim..];
        if netloc.contains('[') != netloc.contains(']') {
            return Err(FormatError("ValueError: Invalid IPv6 URL".into()));
        }
    }
    let mut path = rest;
    if let Some(i) = path.find('#') {
        path = &path[..i];
    }
    if let Some(i) = path.find('?') {
        path = &path[..i];
    }
    Ok(SplitUrl {
        scheme,
        netloc,
        path: path.to_string(),
    })
}

pub fn is_valid_rich_message_url(url: &str) -> Result<bool, FormatError> {
    let url = py_strip_str(url);
    if url.is_empty() {
        return Ok(false);
    }
    if url.starts_with('#') {
        return Ok(url.chars().count() > 1);
    }
    let parsed = urlparse(url)?;
    Ok(match parsed.scheme.as_str() {
        "mailto" | "tel" => true,
        "tg" => !parsed.netloc.is_empty() || !parsed.path.is_empty(),
        "http" | "https" => !parsed.netloc.is_empty(),
        _ => false,
    })
}

pub fn prepare_rich_markdown(markdown: &str) -> Result<String, FormatError> {
    let chars: Vec<char> = markdown.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(markdown.len());
    let mut i = 0;
    while i < n {
        if let Some((end, label, url)) = match_link(&chars, i) {
            let url_stripped = py_strip_str(&url).to_string();
            if is_valid_rich_message_url(&url_stripped)? {
                out.extend(&chars[i..end]);
            } else if !label.is_empty() {
                out.push_str(&label);
            } else {
                out.push_str(&url_stripped);
            }
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn match_link(chars: &[char], i: usize) -> Option<(usize, String, String)> {
    let start = if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
        i + 1
    } else {
        i
    };
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let close = start + 1 + chars[start + 1..].iter().position(|&c| c == ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let url_start = close + 2;
    let paren = url_start + chars.get(url_start..)?.iter().position(|&c| c == ')')?;
    if paren == url_start {
        return None;
    }
    Some((
        paren + 1,
        chars[start + 1..close].iter().collect(),
        chars[url_start..paren].iter().collect(),
    ))
}
