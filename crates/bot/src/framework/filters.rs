use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use grammers_tl_types as tl;

use super::{BoxFut, CallbackEvent, ChatActionEvent, EventCommon, MessageEvent, RawEvent};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatternMatch {
    groups: Vec<Option<Vec<u8>>>,
    names: HashMap<String, usize>,
}

impl PatternMatch {
    fn from_text(captures: &regex::Captures<'_>, regex: &regex::Regex) -> Self {
        Self {
            groups: captures
                .iter()
                .map(|m| m.map(|m| m.as_str().as_bytes().to_vec()))
                .collect(),
            names: names(regex.capture_names()),
        }
    }

    fn from_bytes(captures: &regex::bytes::Captures<'_>, regex: &regex::bytes::Regex) -> Self {
        Self {
            groups: captures
                .iter()
                .map(|m| m.map(|m| m.as_bytes().to_vec()))
                .collect(),
            names: names(regex.capture_names()),
        }
    }

    pub fn group(&self, index: usize) -> Option<&str> {
        self.group_bytes(index)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    pub fn group_bytes(&self, index: usize) -> Option<&[u8]> {
        self.groups.get(index)?.as_deref()
    }

    pub fn name(&self, name: &str) -> Option<&str> {
        self.group(*self.names.get(name)?)
    }

    pub fn as_str(&self) -> &str {
        self.group(0).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.groups.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn names<'a>(names: impl Iterator<Item = Option<&'a str>>) -> HashMap<String, usize> {
    names
        .enumerate()
        .filter_map(|(index, name)| name.map(|name| (name.to_string(), index)))
        .collect()
}

// `re.match`: the pattern must match at the very start of the input.
fn anchored(pattern: &str) -> String {
    format!(r"\A(?:{pattern})")
}

fn text_regex(pattern: &str) -> anyhow::Result<regex::Regex> {
    regex::Regex::new(&anchored(pattern)).map_err(|err| anyhow::anyhow!("invalid pattern {pattern:?}: {err}"))
}

// Callback data patterns are bytes regexes, so `\d`, `\w`, … are ASCII-only as in Python.
fn bytes_regex(pattern: &str) -> anyhow::Result<regex::bytes::Regex> {
    regex::bytes::Regex::new(&format!("(?-u){}", anchored(pattern)))
        .map_err(|err| anyhow::anyhow!("invalid pattern {pattern:?}: {err}"))
}

pub(crate) type Predicate<E> = Arc<dyn Fn(E) -> BoxFut<bool> + Send + Sync>;

fn predicate<E, F, Fut>(func: F) -> Predicate<E>
where
    E: Send + 'static,
    F: Fn(E) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    Arc::new(move |event| Box::pin(func(event)))
}

fn sync_predicate<E, F>(func: F) -> Predicate<E>
where
    E: Send + 'static,
    F: Fn(&E) -> bool + Send + Sync + 'static,
{
    Arc::new(move |event| {
        let ok = func(&event);
        Box::pin(async move { ok })
    })
}

#[derive(Clone, Default)]
struct Chats {
    ids: HashSet<i64>,
    blacklist: bool,
}

impl Chats {
    fn allows(&self, chat_id: i64) -> bool {
        self.ids.contains(&chat_id) != self.blacklist
    }
}

// Positive ids may be a user, a small group or a channel, so all three marked forms match.
fn expand_ids(ids: impl IntoIterator<Item = i64>) -> HashSet<i64> {
    let mut out = HashSet::new();
    for id in ids {
        if id < 0 {
            out.insert(id);
        } else {
            out.insert(id);
            out.insert(-id);
            out.insert(super::peer::marked_channel_id(id));
        }
    }
    out
}

#[derive(Clone, Default)]
pub struct MessageFilter {
    incoming: Option<bool>,
    outgoing: Option<bool>,
    forwards: Option<bool>,
    from_users: Option<HashSet<i64>>,
    chats: Option<Chats>,
    pattern: Option<regex::Regex>,
    func: Option<Predicate<MessageEvent>>,
    error: Option<String>,
}

impl MessageFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn incoming(mut self) -> Self {
        self.incoming = Some(true);
        self.outgoing = Some(false);
        self
    }

    pub fn outgoing(mut self) -> Self {
        self.outgoing = Some(true);
        self.incoming = Some(false);
        self
    }

    pub fn forwards(mut self, forwarded: bool) -> Self {
        self.forwards = Some(forwarded);
        self
    }

    pub fn from_users(mut self, ids: impl IntoIterator<Item = i64>) -> Self {
        self.from_users = Some(expand_ids(ids));
        self
    }

    pub fn chats(mut self, ids: impl IntoIterator<Item = i64>) -> Self {
        self.chats = Some(Chats {
            ids: expand_ids(ids),
            blacklist: false,
        });
        self
    }

    pub fn pattern(mut self, pattern: &str) -> Self {
        match text_regex(pattern) {
            Ok(regex) => self.pattern = Some(regex),
            Err(err) => self.error = Some(err.to_string()),
        }
        self
    }

    pub fn func<F, Fut>(mut self, func: F) -> Self
    where
        F: Fn(MessageEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.func = Some(predicate(func));
        self
    }

    pub fn func_sync<F>(mut self, func: F) -> Self
    where
        F: Fn(&MessageEvent) -> bool + Send + Sync + 'static,
    {
        self.func = Some(sync_predicate(func));
        self
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        match &self.error {
            Some(err) => anyhow::bail!("{err}"),
            None => Ok(()),
        }
    }

    pub(crate) async fn check(&self, event: &MessageEvent) -> Option<MessageEvent> {
        let out = event.out();
        if self.incoming == Some(true) && out {
            return None;
        }
        if self.outgoing == Some(true) && !out {
            return None;
        }
        if let Some(forwards) = self.forwards
            && forwards != event.fwd_from().is_some()
        {
            return None;
        }
        if let Some(users) = &self.from_users
            && !event.sender_id_opt().is_some_and(|id| users.contains(&id))
        {
            return None;
        }
        let mut event = event.clone();
        if let Some(regex) = &self.pattern {
            let captures = regex.captures(event.raw_text())?;
            let matched = PatternMatch::from_text(&captures, regex);
            event.set_pattern_match(matched);
        }
        if let Some(chats) = &self.chats
            && !chats.allows(event.chat_id())
        {
            return None;
        }
        if let Some(func) = &self.func
            && !func(event.clone()).await
        {
            return None;
        }
        Some(event)
    }
}

enum DataMatch {
    Exact(Vec<u8>),
    Pattern(regex::bytes::Regex),
}

#[derive(Clone, Default)]
pub struct CallbackFilter {
    chats: Option<Chats>,
    data: Option<Arc<DataMatch>>,
    func: Option<Predicate<CallbackEvent>>,
    error: Option<String>,
}

impl CallbackFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn data(mut self, data: impl AsRef<[u8]>) -> Self {
        if self.data.is_some() {
            self.error = Some("Only pass either data or pattern not both.".into());
        }
        self.data = Some(Arc::new(DataMatch::Exact(data.as_ref().to_vec())));
        self
    }

    pub fn pattern(mut self, pattern: &str) -> Self {
        if self.data.is_some() {
            self.error = Some("Only pass either data or pattern not both.".into());
        }
        match bytes_regex(pattern) {
            Ok(regex) => self.data = Some(Arc::new(DataMatch::Pattern(regex))),
            Err(err) => self.error = Some(err.to_string()),
        }
        self
    }

    pub fn chats(mut self, ids: impl IntoIterator<Item = i64>) -> Self {
        self.chats = Some(Chats {
            ids: expand_ids(ids),
            blacklist: false,
        });
        self
    }

    pub fn func<F, Fut>(mut self, func: F) -> Self
    where
        F: Fn(CallbackEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.func = Some(predicate(func));
        self
    }

    pub fn func_sync<F>(mut self, func: F) -> Self
    where
        F: Fn(&CallbackEvent) -> bool + Send + Sync + 'static,
    {
        self.func = Some(sync_predicate(func));
        self
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        match &self.error {
            Some(err) => anyhow::bail!("{err}"),
            None => Ok(()),
        }
    }

    pub(crate) async fn check(&self, event: &CallbackEvent) -> Option<CallbackEvent> {
        if let Some(chats) = &self.chats {
            let chat_id = event.chat_id();
            let inside = chat_id != 0 && chats.ids.contains(&chat_id);
            if inside == chats.blacklist {
                return None;
            }
        }
        let mut event = event.clone();
        match self.data.as_deref() {
            Some(DataMatch::Exact(data)) if event.data() != data.as_slice() => return None,
            Some(DataMatch::Pattern(regex)) => {
                let captures = regex.captures(event.data())?;
                let matched = PatternMatch::from_bytes(&captures, regex);
                event.set_pattern_match(matched);
            }
            _ => {}
        }
        if let Some(func) = &self.func
            && !func(event.clone()).await
        {
            return None;
        }
        Some(event)
    }
}

#[derive(Clone, Default)]
pub struct ChatActionFilter {
    chats: Option<Chats>,
    func: Option<Predicate<ChatActionEvent>>,
}

impl ChatActionFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn chats(mut self, ids: impl IntoIterator<Item = i64>) -> Self {
        self.chats = Some(Chats {
            ids: expand_ids(ids),
            blacklist: false,
        });
        self
    }

    pub fn func<F, Fut>(mut self, func: F) -> Self
    where
        F: Fn(ChatActionEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.func = Some(predicate(func));
        self
    }

    pub(crate) async fn check(&self, event: &ChatActionEvent) -> bool {
        if let Some(chats) = &self.chats
            && !chats.allows(event.chat_id())
        {
            return false;
        }
        match &self.func {
            Some(func) => func(event.clone()).await,
            None => true,
        }
    }
}

type UpdateKind = Arc<dyn Fn(&tl::enums::Update) -> bool + Send + Sync>;

#[derive(Clone, Default)]
pub struct RawFilter {
    kinds: Option<UpdateKind>,
    func: Option<Predicate<RawEvent>>,
}

impl RawFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn types(mut self, kinds: impl Fn(&tl::enums::Update) -> bool + Send + Sync + 'static) -> Self {
        self.kinds = Some(Arc::new(kinds));
        self
    }

    pub fn func<F, Fut>(mut self, func: F) -> Self
    where
        F: Fn(RawEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.func = Some(predicate(func));
        self
    }

    pub fn func_sync<F>(mut self, func: F) -> Self
    where
        F: Fn(&RawEvent) -> bool + Send + Sync + 'static,
    {
        self.func = Some(sync_predicate(func));
        self
    }

    pub(crate) async fn check(&self, event: &RawEvent) -> bool {
        if let Some(kinds) = &self.kinds
            && !kinds(event.update())
        {
            return false;
        }
        match &self.func {
            Some(func) => func(event.clone()).await,
            None => true,
        }
    }
}
