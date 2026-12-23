use std::collections::VecDeque;

use super::html5_entities::HTML5_ENTITIES;
use super::markdown::py_index;
use super::pystr::{
    FormatError, PyStr, add_surrogate, del_surrogate, find, find_char, html_escape, is_ascii_alpha,
    is_ascii_digit, is_ascii_hex, py_int, py_lower, py_strip, starts_with_at, strip_text, to_string_lossy,
    within_surrogate,
};
use super::{Entity, EntityKind};

pub fn parse(html: &str) -> Result<(String, Vec<Entity>), FormatError> {
    if html.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut parser = Parser::new(add_surrogate(html));
    parser.goahead()?;
    let mut entities = parser.handler.entities;
    let text = strip_text(&parser.handler.text, &mut entities);
    entities.reverse();
    entities.sort_by_key(|e| e.offset);
    Ok((del_surrogate(&text)?, entities))
}

const fn ch(c: char) -> u32 {
    c as u32
}

fn is_ws(cp: u32) -> bool {
    matches!(cp, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

fn is_name_char(cp: u32) -> bool {
    !is_ws(cp) && cp != ch('/') && cp != ch('>')
}

fn is_attr_name_char(cp: u32) -> bool {
    is_name_char(cp) && cp != ch('=')
}

fn s(text: &str) -> PyStr {
    text.chars().map(u32::from).collect()
}

#[derive(Default)]
struct Handler {
    text: PyStr,
    entities: Vec<Entity>,
    building: Vec<(PyStr, Entity)>,
    open_tags: VecDeque<PyStr>,
    open_tags_meta: VecDeque<Option<PyStr>>,
}

type Attrs = Vec<(PyStr, Option<PyStr>)>;

impl Handler {
    fn attr<'a>(attrs: &'a Attrs, name: &str) -> Option<&'a Option<PyStr>> {
        let name = s(name);
        attrs.iter().rev().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    fn starttag(&mut self, tag: &[u32], attrs: &Attrs, starttag_text: &[u32]) -> Result<(), FormatError> {
        self.open_tags.push_front(tag.to_vec());
        self.open_tags_meta.push_front(None);

        let tag_name = to_string_lossy(tag);
        let kind = match tag_name.as_str() {
            "strong" | "b" => Some(EntityKind::Bold),
            "em" | "i" => Some(EntityKind::Italic),
            "u" => Some(EntityKind::Underline),
            "del" | "s" => Some(EntityKind::Strike),
            "blockquote" => Some(EntityKind::Blockquote {
                collapsed: Self::attr(attrs, "expandable").is_some(),
            }),
            "code" => {
                let pre_key = s("pre");
                if let Some((_, pre)) = self.building.iter_mut().find(|(k, _)| *k == pre_key) {
                    if let Some(class) = Self::attr(attrs, "class") {
                        let class = class.as_ref().ok_or_else(|| {
                            FormatError("TypeError: 'NoneType' object is not subscriptable".into())
                        })?;
                        let language = class.get(9.min(class.len())..).unwrap_or_default();
                        pre.kind = EntityKind::Pre {
                            language: del_surrogate(language)?,
                        };
                    }
                    None
                } else {
                    Some(EntityKind::Code)
                }
            }
            "pre" => Some(EntityKind::Pre {
                language: String::new(),
            }),
            "a" => {
                let Some(url) = Self::attr(attrs, "href") else {
                    return Ok(());
                };
                let url = url.clone().ok_or_else(|| {
                    FormatError("AttributeError: 'NoneType' object has no attribute 'startswith'".into())
                })?;
                let (kind, meta) = if starts_with_at(&url, 0, "mailto:") {
                    (EntityKind::Email, Some(url[7..].to_vec()))
                } else if starttag_text == url.as_slice() {
                    (EntityKind::Url, Some(url))
                } else {
                    (
                        EntityKind::TextUrl {
                            url: del_surrogate(&url)?,
                        },
                        None,
                    )
                };
                if let Some(front) = self.open_tags_meta.front_mut() {
                    *front = meta;
                }
                Some(kind)
            }
            "tg-emoji" => {
                let Some(value) = Self::attr(attrs, "emoji-id") else {
                    return Ok(());
                };
                let value = value.as_ref().ok_or_else(|| {
                    FormatError("TypeError: int() argument must be a string, not 'NoneType'".into())
                })?;
                match py_int(value) {
                    Some(document_id) => Some(EntityKind::CustomEmoji { document_id }),
                    None => return Ok(()),
                }
            }
            _ => None,
        };
        if let Some(kind) = kind
            && !self.building.iter().any(|(k, _)| k == tag)
        {
            let offset = self.text.len() as i64;
            self.building.push((tag.to_vec(), Entity::new(offset, 0, kind)));
        }
        Ok(())
    }

    fn data(&mut self, data: &[u32]) {
        let mut data = data;
        if self.open_tags.front().is_some_and(|t| *t == s("a"))
            && let Some(Some(url)) = self.open_tags_meta.front()
            && !url.is_empty()
        {
            data = url;
        }
        let len = data.len() as i64;
        for (_, entity) in &mut self.building {
            entity.length += len;
        }
        self.text.extend_from_slice(data);
    }

    fn endtag(&mut self, tag: &[u32]) {
        self.open_tags.pop_front();
        self.open_tags_meta.pop_front();
        if let Some(pos) = self.building.iter().position(|(k, _)| k == tag) {
            let (_, entity) = self.building.remove(pos);
            self.entities.push(entity);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cdata {
    None,
    Raw,
    Escapable,
    Plaintext,
}

struct Parser {
    raw: PyStr,
    cdata_elem: Option<PyStr>,
    cdata: Cdata,
    handler: Handler,
}

impl Parser {
    fn new(raw: PyStr) -> Self {
        Self {
            raw,
            cdata_elem: None,
            cdata: Cdata::None,
            handler: Handler::default(),
        }
    }

    fn goahead(&mut self) -> Result<(), FormatError> {
        let n = self.raw.len();
        let mut i = 0usize;
        while i < n {
            let j;
            if self.cdata_elem.is_none() {
                match find_char(&self.raw, '<', i) {
                    Some(pos) => j = pos,
                    None => {
                        // A trailing unterminated `&...` may be a cut character reference: hold the rest back.
                        let from = i.max(n.saturating_sub(34));
                        if let Some(amppos) = self.raw[from..n].iter().rposition(|&c| c == ch('&')) {
                            let amppos = amppos + from;
                            let terminated = self.raw[amppos..]
                                .iter()
                                .any(|&c| matches!(c, 0x09 | 0x0A | 0x0D | 0x0C | 0x20) || c == ch(';'));
                            if !terminated {
                                break;
                            }
                        }
                        j = n;
                    }
                }
            } else {
                match self.search_interesting(i) {
                    Some(pos) => j = pos,
                    None => break,
                }
            }
            if i < j {
                let chunk = self.raw[i..j].to_vec();
                if self.cdata == Cdata::None || self.cdata == Cdata::Escapable {
                    self.handler.data(&unescape(&chunk));
                } else {
                    self.handler.data(&chunk);
                }
            }
            i = j;
            if i == n {
                break;
            }
            let k = if self.starttagopen(i) {
                self.parse_starttag(i)?
            } else if starts_with_at(&self.raw, i, "</") {
                self.parse_endtag(i)
            } else if starts_with_at(&self.raw, i, "<!--") {
                self.parse_comment(i)
            } else if starts_with_at(&self.raw, i, "<?") {
                find_char(&self.raw, '>', i + 2).map_or(-1, |p| p as i64 + 1)
            } else if starts_with_at(&self.raw, i, "<!") {
                self.parse_html_declaration(i)
            } else if i + 1 < n {
                self.handler.data(&s("<"));
                i as i64 + 1
            } else {
                break;
            };
            if k < 0 {
                break;
            }
            i = k as usize;
        }
        Ok(())
    }

    fn search_interesting(&self, from: usize) -> Option<usize> {
        if self.cdata == Cdata::Plaintext {
            return Some(self.raw.len());
        }
        let name = self.cdata_elem.as_ref()?;
        let n = self.raw.len();
        (from..n).find(|&p| {
            if !starts_with_at(&self.raw, p, "</") {
                return false;
            }
            let start = p + 2;
            let end = start + name.len();
            if end >= n {
                return false;
            }
            let same = self.raw[start..end]
                .iter()
                .zip(name)
                .all(|(&a, &b)| ascii_lower(a) == b);
            same && (is_ws(self.raw[end]) || self.raw[end] == ch('/') || self.raw[end] == ch('>'))
        })
    }

    fn starttagopen(&self, i: usize) -> bool {
        self.raw.get(i) == Some(&ch('<')) && self.raw.get(i + 1).is_some_and(|&c| is_ascii_alpha(c))
    }

    fn parse_starttag(&mut self, i: usize) -> Result<i64, FormatError> {
        let endpos = locatetagend(&self.raw, i + 1);
        if endpos == 0 || self.raw[endpos - 1] != ch('>') {
            return Ok(-1);
        }
        let starttag_text = self.raw[i..endpos].to_vec();
        let (name_end, mut k) = tagfind(&self.raw, i + 1);
        let tag = py_lower(&self.raw[i + 1..name_end]);
        let mut attrs: Attrs = Vec::new();
        while k < endpos {
            let Some(m) = attrfind(&self.raw, k) else {
                break;
            };
            let name = py_lower(&self.raw[m.name.0..m.name.1]);
            let value = m.value.map(|(a, b)| {
                let mut v = self.raw[a..b].to_vec();
                if v.len() >= 2 && (v[0] == ch('\'') || v[0] == ch('"')) && v[v.len() - 1] == v[0] {
                    v = v[1..v.len() - 1].to_vec();
                } else if v.len() == 1 && (v[0] == ch('\'') || v[0] == ch('"')) {
                    v.clear();
                }
                if v.is_empty() { v } else { unescape_attrvalue(&v) }
            });
            attrs.push((name, value));
            k = m.end;
        }
        let end = py_strip(&self.raw[k..endpos]);
        let is_gt = end == s(">").as_slice();
        let is_self_closing = end == s("/>").as_slice();
        if !is_gt && !is_self_closing {
            let chunk = self.raw[i..endpos].to_vec();
            self.handler.data(&chunk);
            return Ok(endpos as i64);
        }
        if is_self_closing {
            self.handler.starttag(&tag, &attrs, &starttag_text)?;
            self.handler.endtag(&tag);
        } else {
            self.handler.starttag(&tag, &attrs, &starttag_text)?;
            let name = to_string_lossy(&tag);
            match name.as_str() {
                "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                    self.set_cdata(&tag, Cdata::Raw)
                }
                "plaintext" => self.set_cdata(&tag, Cdata::Plaintext),
                "textarea" | "title" => self.set_cdata(&tag, Cdata::Escapable),
                _ => {}
            }
        }
        Ok(endpos as i64)
    }

    fn set_cdata(&mut self, tag: &[u32], mode: Cdata) {
        self.cdata_elem = Some(py_lower(tag));
        self.cdata = mode;
    }

    fn parse_endtag(&mut self, i: usize) -> i64 {
        if find_char(&self.raw, '>', i + 2).is_none() {
            return -1;
        }
        if !self.raw.get(i + 2).is_some_and(|&c| is_ascii_alpha(c)) {
            if self.raw.get(i + 2) == Some(&ch('>')) {
                return i as i64 + 3;
            }
            return find_char(&self.raw, '>', i + 2).map_or(-1, |p| p as i64 + 1);
        }
        let j = locatetagend(&self.raw, i + 2);
        if self.raw[j - 1] != ch('>') {
            return -1;
        }
        let (name_end, _) = tagfind(&self.raw, i + 2);
        let tag = py_lower(&self.raw[i + 2..name_end]);
        self.handler.endtag(&tag);
        self.cdata_elem = None;
        self.cdata = Cdata::None;
        j as i64
    }

    fn parse_comment(&self, i: usize) -> i64 {
        let n = self.raw.len();
        for p in i + 4..n {
            if starts_with_at(&self.raw, p, "--!>") {
                return p as i64 + 4;
            }
            if starts_with_at(&self.raw, p, "-->") {
                return p as i64 + 3;
            }
        }
        if starts_with_at(&self.raw, i + 4, "->") {
            return i as i64 + 6;
        }
        if starts_with_at(&self.raw, i + 4, ">") {
            return i as i64 + 5;
        }
        -1
    }

    fn parse_html_declaration(&self, i: usize) -> i64 {
        if starts_with_at(&self.raw, i, "<!--") {
            return self.parse_comment(i);
        }
        if starts_with_at(&self.raw, i, "<![CDATA[") {
            return find(&self.raw, &s("]]>"), i + 9).map_or(-1, |j| j as i64 + 3);
        }
        let head_end = (i + 9).min(self.raw.len());
        if py_lower(&self.raw[i..head_end]) == s("<!doctype") {
            return find_char(&self.raw, '>', i + 9).map_or(-1, |p| p as i64 + 1);
        }
        find_char(&self.raw, '>', i + 2).map_or(-1, |p| p as i64 + 1)
    }
}

fn ascii_lower(cp: u32) -> u32 {
    if (0x41..=0x5A).contains(&cp) { cp + 32 } else { cp }
}

fn tagfind(raw: &[u32], pos: usize) -> (usize, usize) {
    let mut p = pos + 1;
    while p < raw.len() && is_name_char(raw[p]) {
        p += 1;
    }
    let name_end = p;
    loop {
        match raw.get(p) {
            Some(&c) if is_ws(c) => p += 1,
            Some(&c) if c == ch('/') && raw.get(p + 1) != Some(&ch('>')) => p += 1,
            _ => break,
        }
    }
    (name_end, p)
}

fn lookbehind_ok(raw: &[u32], p: usize) -> bool {
    p > 0 && {
        let c = raw[p - 1];
        c == ch('\'') || c == ch('"') || is_ws(c) || c == ch('/')
    }
}

fn match_value(raw: &[u32], p: usize) -> Option<((usize, usize), usize)> {
    let n = raw.len();
    let mut q = p;
    while q < n && is_ws(raw[q]) {
        q += 1;
    }
    if raw.get(q) != Some(&ch('=')) {
        return None;
    }
    let r = q + 1;
    let mut s_max = r;
    while s_max < n && is_ws(raw[s_max]) {
        s_max += 1;
    }
    let mut start = s_max;
    loop {
        let quote = raw.get(start).copied();
        if let Some(qc) = quote.filter(|&c| c == ch('\'') || c == ch('"')) {
            if let Some(close) = find_char(raw, char::from_u32(qc).unwrap_or('"'), start + 1) {
                return Some(((start, close + 1), close + 1));
            }
        } else {
            let mut e = start;
            while e < n && raw[e] != ch('>') && !is_ws(raw[e]) {
                e += 1;
            }
            return Some(((start, e), e));
        }
        if start == r {
            return None;
        }
        start -= 1;
    }
}

struct AttrMatch {
    name: (usize, usize),
    value: Option<(usize, usize)>,
    end: usize,
}

fn attrfind(raw: &[u32], k: usize) -> Option<AttrMatch> {
    let n = raw.len();
    if k >= n || !lookbehind_ok(raw, k) || !is_name_char(raw[k]) {
        return None;
    }
    let mut p = k + 1;
    while p < n && is_attr_name_char(raw[p]) {
        p += 1;
    }
    let name = (k, p);
    let value = match_value(raw, p).map(|(span, end)| {
        p = end;
        span
    });
    loop {
        match raw.get(p) {
            Some(&c) if is_ws(c) => p += 1,
            Some(&c) if c == ch('/') && raw.get(p + 1) != Some(&ch('>')) => p += 1,
            _ => break,
        }
    }
    Some(AttrMatch { name, value, end: p })
}

fn locatetagend(raw: &[u32], pos: usize) -> usize {
    let n = raw.len();
    let mut p = pos + 1;
    while p < n && is_name_char(raw[p]) {
        p += 1;
    }
    let skip_sep = |mut p: usize| {
        while p < n && (is_ws(raw[p]) || raw[p] == ch('/')) {
            p += 1;
        }
        p
    };
    p = skip_sep(p);
    while p < n && lookbehind_ok(raw, p) && is_name_char(raw[p]) {
        p += 1;
        while p < n && is_attr_name_char(raw[p]) {
            p += 1;
        }
        if let Some((_, end)) = match_value(raw, p) {
            p = end;
        }
        p = skip_sep(p);
    }
    if raw.get(p) == Some(&ch('>')) {
        p += 1;
    }
    p
}

fn entity_lookup(name: &[u32]) -> Option<&'static str> {
    if name.iter().any(|&c| c > 0x7F) {
        return None;
    }
    let name: String = name.iter().map(|&c| c as u8 as char).collect();
    HTML5_ENTITIES
        .binary_search_by(|(k, _)| (*k).cmp(name.as_str()))
        .ok()
        .map(|idx| HTML5_ENTITIES[idx].1)
}

const INVALID_CHARREFS: &[(u32, u32)] = &[
    (0x00, 0xFFFD),
    (0x0D, 0x0D),
    (0x80, 0x20AC),
    (0x81, 0x81),
    (0x82, 0x201A),
    (0x83, 0x0192),
    (0x84, 0x201E),
    (0x85, 0x2026),
    (0x86, 0x2020),
    (0x87, 0x2021),
    (0x88, 0x02C6),
    (0x89, 0x2030),
    (0x8A, 0x0160),
    (0x8B, 0x2039),
    (0x8C, 0x0152),
    (0x8D, 0x8D),
    (0x8E, 0x017D),
    (0x8F, 0x8F),
    (0x90, 0x90),
    (0x91, 0x2018),
    (0x92, 0x2019),
    (0x93, 0x201C),
    (0x94, 0x201D),
    (0x95, 0x2022),
    (0x96, 0x2013),
    (0x97, 0x2014),
    (0x98, 0x02DC),
    (0x99, 0x2122),
    (0x9A, 0x0161),
    (0x9B, 0x203A),
    (0x9C, 0x0153),
    (0x9D, 0x9D),
    (0x9E, 0x017E),
    (0x9F, 0x0178),
];

fn is_invalid_codepoint(num: u32) -> bool {
    matches!(num, 0x1..=0x8 | 0xB | 0xE..=0x1F | 0x7F..=0x9F | 0xFDD0..=0xFDEF)
        || (num & 0xFFFE) == 0xFFFE && num <= 0x10FFFF
}

fn numeric_charref(digits: &[u32], hex: bool) -> PyStr {
    let radix = if hex { 16 } else { 10 };
    let mut num: u64 = 0;
    for &d in digits {
        let v = char::from_u32(d).and_then(|c| c.to_digit(radix)).unwrap_or(0);
        num = num.saturating_mul(u64::from(radix)).saturating_add(u64::from(v));
    }
    if let Some(&(_, rep)) = INVALID_CHARREFS.iter().find(|(k, _)| u64::from(*k) == num) {
        return vec![rep];
    }
    if (0xD800..=0xDFFF).contains(&num) || num > 0x10FFFF {
        return vec![0xFFFD];
    }
    let num = num as u32;
    if is_invalid_codepoint(num) {
        return Vec::new();
    }
    vec![num]
}

pub(crate) fn unescape(text: &[u32]) -> PyStr {
    if !text.contains(&ch('&')) {
        return text.to_vec();
    }
    let n = text.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if text[i] != ch('&') {
            out.push(text[i]);
            i += 1;
            continue;
        }
        let p = i + 1;
        let semicolon = |e: usize| {
            if text.get(e) == Some(&ch(';')) { e + 1 } else { e }
        };
        if text.get(p) == Some(&ch('#')) {
            let mut e = p + 1;
            while e < n && is_ascii_digit(text[e]) {
                e += 1;
            }
            if e > p + 1 {
                out.extend(numeric_charref(&text[p + 1..e], false));
                i = semicolon(e);
                continue;
            }
            if text.get(p + 1).is_some_and(|&c| c == ch('x') || c == ch('X')) {
                let mut e = p + 2;
                while e < n && is_ascii_hex(text[e]) {
                    e += 1;
                }
                if e > p + 2 {
                    out.extend(numeric_charref(&text[p + 2..e], true));
                    i = semicolon(e);
                    continue;
                }
            }
            out.push(text[i]);
            i += 1;
            continue;
        }
        let mut e = p;
        while e < n
            && e - p < 32
            && !matches!(text[e], 0x09 | 0x0A | 0x0C | 0x20)
            && text[e] != ch('<')
            && text[e] != ch('&')
            && text[e] != ch('#')
            && text[e] != ch(';')
        {
            e += 1;
        }
        if e == p {
            out.push(text[i]);
            i += 1;
            continue;
        }
        let end = semicolon(e);
        let name = &text[p..end];
        out.extend(named_charref(name));
        i = end;
    }
    out
}

fn named_charref(name: &[u32]) -> PyStr {
    if let Some(value) = entity_lookup(name) {
        return value.chars().map(u32::from).collect();
    }
    for x in (2..name.len()).rev() {
        if let Some(value) = entity_lookup(&name[..x]) {
            let mut out: PyStr = value.chars().map(u32::from).collect();
            out.extend_from_slice(&name[x..]);
            return out;
        }
    }
    let mut out = vec![ch('&')];
    out.extend_from_slice(name);
    out
}

fn unescape_attrvalue(value: &[u32]) -> PyStr {
    let n = value.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if value[i] != ch('&') {
            out.push(value[i]);
            i += 1;
            continue;
        }
        let p = i + 1;
        let mut e;
        let mut numeric = false;
        if value.get(p) == Some(&ch('#')) {
            e = p + 1;
            while e < n && is_ascii_digit(value[e]) {
                e += 1;
            }
            if e > p + 1 {
                numeric = true;
            } else if value.get(p + 1).is_some_and(|&c| c == ch('x') || c == ch('X')) {
                e = p + 2;
                while e < n && is_ascii_hex(value[e]) {
                    e += 1;
                }
                numeric = e > p + 2;
            }
            if !numeric {
                out.push(value[i]);
                i += 1;
                continue;
            }
        } else if value.get(p).is_some_and(|&c| is_ascii_alpha(c)) {
            e = p + 1;
            while e < n && (is_ascii_alpha(value[e]) || is_ascii_digit(value[e])) {
                e += 1;
            }
        } else {
            out.push(value[i]);
            i += 1;
            continue;
        }
        if value.get(e).is_some_and(|&c| c == ch(';') || c == ch('=')) {
            e += 1;
        }
        let reference = &value[i..e];
        if numeric || (reference.last() != Some(&ch('=')) && entity_lookup(&reference[1..]).is_some()) {
            out.extend(unescape(reference));
        } else {
            out.extend_from_slice(reference);
        }
        i = e;
    }
    out
}

pub fn unparse(text: &str, entities: &[Entity]) -> Result<String, FormatError> {
    if text.is_empty() {
        return Ok(String::new());
    }
    if entities.is_empty() {
        return del_surrogate(&html_escape(&add_surrogate(text)));
    }
    let mut text = add_surrogate(text);
    let mut insert_at: Vec<(i64, i64, PyStr)> = Vec::new();
    for (i, entity) in entities.iter().enumerate() {
        let start = entity.offset;
        let end = entity.offset + entity.length;
        let inner = || {
            let a = py_index(start, text.len());
            let b = py_index(end, text.len());
            text[a..b.max(a)].to_vec()
        };
        let (open, close): (PyStr, PyStr) = match &entity.kind {
            EntityKind::Bold => (s("<strong>"), s("</strong>")),
            EntityKind::Italic => (s("<em>"), s("</em>")),
            EntityKind::Code => (s("<code>"), s("</code>")),
            EntityKind::Underline => (s("<u>"), s("</u>")),
            EntityKind::Strike => (s("<del>"), s("</del>")),
            EntityKind::Blockquote { collapsed } => (
                s(if *collapsed {
                    "<blockquote expandable>"
                } else {
                    "<blockquote>"
                }),
                s("</blockquote>"),
            ),
            EntityKind::Pre { language } => (
                s(&format!(
                    "<pre>\n    <code class='language-{language}'>\n        "
                )),
                s("\n    </code>\n</pre>"),
            ),
            EntityKind::Email => {
                let mut open = s("<a href=\"mailto:");
                open.extend(inner());
                open.extend(s("\">"));
                (open, s("</a>"))
            }
            EntityKind::Url => {
                let mut open = s("<a href=\"");
                open.extend(inner());
                open.extend(s("\">"));
                (open, s("</a>"))
            }
            EntityKind::TextUrl { url } => {
                let mut open = s("<a href=\"");
                open.extend(html_escape(&s(url)));
                open.extend(s("\">"));
                (open, s("</a>"))
            }
            EntityKind::MentionName { user_id } => {
                (s(&format!("<a href=\"tg://user?id={user_id}\">")), s("</a>"))
            }
            EntityKind::CustomEmoji { document_id } => (
                s(&format!("<tg-emoji emoji-id=\"{document_id}\">")),
                s("</tg-emoji>"),
            ),
            EntityKind::Spoiler => continue,
        };
        insert_at.push((start, i as i64, open));
        insert_at.push((end, -(i as i64), close));
    }
    insert_at.sort_by_key(|t| (t.0, t.1));
    let mut next_escape_bound = text.len();
    while let Some((at, _, what)) = insert_at.pop() {
        let mut at = py_index(at, text.len());
        while within_surrogate(&text, at) {
            at += 1;
        }
        let bound = next_escape_bound.min(text.len());
        let mut next = text[..at].to_vec();
        next.extend(what);
        next.extend(html_escape(&text[at..bound.max(at)]));
        next.extend_from_slice(&text[bound..]);
        text = next;
        next_escape_bound = at;
    }
    let mut out = html_escape(&text[..next_escape_bound.min(text.len())]);
    out.extend_from_slice(&text[next_escape_bound.min(text.len())..]);
    del_surrogate(&out)
}
