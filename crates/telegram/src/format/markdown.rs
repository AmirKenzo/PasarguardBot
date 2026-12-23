use super::pystr::{FormatError, PyStr, add_surrogate, del_surrogate, find, strip_text, within_surrogate};
use super::{Entity, EntityKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Bold,
    Italic,
    Strike,
    Code,
    Pre,
    Blockquote { collapsed: bool },
    Spoiler,
}

impl Delimiter {
    fn entity(self, offset: i64, length: i64) -> Entity {
        let kind = match self {
            Self::Bold => EntityKind::Bold,
            Self::Italic => EntityKind::Italic,
            Self::Strike => EntityKind::Strike,
            Self::Code => EntityKind::Code,
            Self::Pre => EntityKind::Pre {
                language: String::new(),
            },
            Self::Blockquote { collapsed } => EntityKind::Blockquote { collapsed },
            Self::Spoiler => EntityKind::Spoiler,
        };
        Entity::new(offset, length, kind)
    }

    fn is_code(self) -> bool {
        matches!(self, Self::Code | Self::Pre)
    }
}

pub const DEFAULT_DELIMITERS: &[(&str, Delimiter)] = &[
    ("**", Delimiter::Bold),
    ("__", Delimiter::Italic),
    ("~~", Delimiter::Strike),
    ("`", Delimiter::Code),
    ("```", Delimiter::Pre),
];

pub const BOT_DELIMITERS: &[(&str, Delimiter)] = &[
    ("**", Delimiter::Bold),
    ("__", Delimiter::Italic),
    ("~~", Delimiter::Strike),
    ("`", Delimiter::Code),
    ("```", Delimiter::Pre),
    ("^q^", Delimiter::Blockquote { collapsed: false }),
    ("^qc^", Delimiter::Blockquote { collapsed: true }),
    ("^sp^", Delimiter::Spoiler),
];

pub fn parse(message: &str) -> Result<(String, Vec<Entity>), FormatError> {
    parse_with(message, DEFAULT_DELIMITERS)
}

pub fn parse_with(
    message: &str,
    delimiters: &[(&str, Delimiter)],
) -> Result<(String, Vec<Entity>), FormatError> {
    if message.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut delims: Vec<(PyStr, Delimiter)> = delimiters
        .iter()
        .map(|(d, kind)| (d.chars().map(u32::from).collect(), *kind))
        .collect();
    delims.sort_by_key(|d| std::cmp::Reverse(d.0.len()));

    let mut msg = add_surrogate(message);
    let mut result: Vec<Entity> = Vec::new();
    let mut i = 0usize;
    while i < msg.len() {
        if let Some((delim, kind)) = delims.iter().find(|(d, _)| msg[i..].starts_with(d)) {
            let dl = delim.len();
            if let Some(end) = find(&msg, delim, i + dl + 1) {
                let mut next = Vec::with_capacity(msg.len() - 2 * dl);
                next.extend_from_slice(&msg[..i]);
                next.extend_from_slice(&msg[i + dl..end]);
                next.extend_from_slice(&msg[end + dl..]);
                msg = next;

                let (i64_i, dl64, end64) = (i as i64, dl as i64, end as i64);
                for ent in &mut result {
                    if ent.offset + ent.length > i64_i {
                        if ent.offset <= i64_i && ent.offset + ent.length >= end64 + dl64 {
                            ent.length -= dl64 * 2;
                        } else {
                            ent.length -= dl64;
                        }
                    }
                }
                result.push(kind.entity(i64_i, end64 - i64_i - dl64));
                if kind.is_code() {
                    i = end - dl;
                }
                continue;
            }
        } else if let Some((label_end, close)) = match_url(&msg, i) {
            let label = msg[i + 1..label_end].to_vec();
            let url = del_surrogate(&msg[label_end + 2..close])?;
            let end = close + 1;
            let mut next = Vec::with_capacity(msg.len());
            next.extend_from_slice(&msg[..i]);
            next.extend_from_slice(&label);
            next.extend_from_slice(&msg[end..]);
            msg = next;

            let delim_size = (end - i - label.len()) as i64;
            for ent in &mut result {
                if ent.offset + ent.length > i as i64 {
                    ent.length -= delim_size;
                }
            }
            result.push(Entity::new(
                i as i64,
                label.len() as i64,
                EntityKind::TextUrl { url },
            ));
            i += label.len();
            continue;
        }
        i += 1;
    }

    let text = strip_text(&msg, &mut result);
    Ok((del_surrogate(&text)?, result))
}

fn match_url(msg: &[u32], i: usize) -> Option<(usize, usize)> {
    if msg.get(i) != Some(&u32::from('[')) {
        return None;
    }
    let label_end = i + 1 + msg[i + 1..].iter().position(|&c| c == u32::from(']'))?;
    if msg.get(label_end + 1) != Some(&u32::from('(')) {
        return None;
    }
    let close = label_end + 2 + msg[label_end + 2..].iter().position(|&c| c == u32::from(')'))?;
    Some((label_end, close))
}

pub fn unparse(text: &str, entities: &[Entity]) -> Result<String, FormatError> {
    unparse_with(text, entities, DEFAULT_DELIMITERS)
}

pub fn unparse_with(
    text: &str,
    entities: &[Entity],
    delimiters: &[(&str, Delimiter)],
) -> Result<String, FormatError> {
    if text.is_empty() || entities.is_empty() {
        return Ok(text.to_string());
    }
    let mut text = add_surrogate(text);
    let mut insert_at: Vec<(i64, i64, String)> = Vec::new();
    for (i, entity) in entities.iter().enumerate() {
        let s = entity.offset;
        let e = entity.offset + entity.length;
        let i = i as i64;
        if let Some(delim) = delimiter_for(&entity.kind, delimiters) {
            insert_at.push((s, i, delim.to_string()));
            insert_at.push((e, -i, delim.to_string()));
        } else {
            let url = match &entity.kind {
                EntityKind::TextUrl { url } => Some(url.clone()),
                EntityKind::MentionName { user_id } => Some(format!("tg://user?id={user_id}")),
                _ => None,
            };
            if let Some(url) = url.filter(|u| !u.is_empty()) {
                insert_at.push((s, i, "[".into()));
                insert_at.push((e, -i, format!("]({url})")));
            }
        }
    }
    insert_at.sort_by_key(|t| (t.0, t.1));
    while let Some((at, _, what)) = insert_at.pop() {
        let mut at = py_index(at, text.len());
        while within_surrogate(&text, at) {
            at += 1;
        }
        let what: PyStr = what.chars().map(u32::from).collect();
        text.splice(at..at, what);
    }
    del_surrogate(&text)
}

fn delimiter_for<'a>(kind: &EntityKind, delimiters: &[(&'a str, Delimiter)]) -> Option<&'a str> {
    let wanted = match kind {
        EntityKind::Bold => Delimiter::Bold,
        EntityKind::Italic => Delimiter::Italic,
        EntityKind::Strike => Delimiter::Strike,
        EntityKind::Code => Delimiter::Code,
        EntityKind::Pre { .. } => Delimiter::Pre,
        _ => return None,
    };
    delimiters
        .iter()
        .rev()
        .find(|(_, d)| *d == wanted)
        .map(|(s, _)| *s)
}

pub(crate) fn py_index(at: i64, len: usize) -> usize {
    if at < 0 {
        (len as i64 + at).max(0) as usize
    } else {
        (at as usize).min(len)
    }
}
