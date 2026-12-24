use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use grammers_client::Client;
use grammers_mtsender::{
    ConnectionParams, InvocationError, RetryContext, RetryPolicy, RpcError, SenderPool, SenderPoolHandle,
};
use grammers_session::Session as _;
use grammers_session::types::{PeerAuth, PeerId, PeerInfo};
use grammers_tl_types::{self as tl, RemoteCall};
use pgb_core::Config;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::OnceCell;
use tokio::task::{JoinHandle, JoinSet};

use crate::buttons::InlineKeyboard;
use crate::error::TgError;
use crate::format::{self, Entity, EntityKind, MentionTarget, ParseMode};
use crate::session::FileSession;

pub type UpdatesStream = tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>;

const MARKED_CHANNEL_OFFSET: i64 = 1_000_000_000_000;
const BIG_FILE_THRESHOLD: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub flood_sleep_threshold: Duration,
    pub upload_workers: usize,
    pub without_updates: bool,
    pub session_flush_interval: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            flood_sleep_threshold: Duration::ZERO,
            upload_workers: 8,
            without_updates: false,
            session_flush_interval: Duration::from_secs(10),
        }
    }
}

struct Retry {
    flood_threshold: Duration,
}

impl RetryPolicy for Retry {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        let attempt = ctx.fail_count.get();
        match &ctx.error {
            InvocationError::Rpc(RpcError {
                code: 420,
                name,
                value: Some(seconds),
                ..
            }) if name == "FLOOD_WAIT"
                && attempt == 1
                && Duration::from_secs(u64::from(*seconds)) <= self.flood_threshold =>
            {
                ControlFlow::Continue(Duration::from_secs(u64::from(*seconds)))
            }
            InvocationError::Rpc(e)
                if attempt < 5
                    && (e.code == 500
                        || e.code == -503
                        || matches!(
                            e.name.as_str(),
                            "RPC_CALL_FAIL"
                                | "RPC_MCGET_FAIL"
                                | "INTERDC_CALL_ERROR"
                                | "INTERDC_CALL_RICH_ERROR"
                                | "TIMEOUT"
                        )) =>
            {
                ControlFlow::Continue(Duration::from_secs(2))
            }
            InvocationError::Io(_) | InvocationError::Transport(_) if attempt < 5 => {
                ControlFlow::Continue(Duration::from_secs(1))
            }
            _ => ControlFlow::Break(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserInfo {
    pub id: i64,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub username: Option<String>,
    pub bot: bool,
    pub deleted: bool,
}

impl UserInfo {
    fn from_raw(user: &tl::types::User) -> Self {
        Self {
            id: user.id,
            first_name: user.first_name.clone(),
            last_name: user.last_name.clone(),
            username: user.username.clone(),
            bot: user.bot,
            deleted: user.deleted,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextMessage {
    pub text: String,
    pub parse_mode: ParseMode,
    pub buttons: Option<InlineKeyboard>,
    pub link_preview: bool,
    pub reply_to: Option<i32>,
    pub silent: bool,
    pub background: bool,
    pub clear_draft: bool,
}

impl TextMessage {
    pub fn new(text: impl Into<String>, parse_mode: ParseMode) -> Self {
        Self {
            text: text.into(),
            parse_mode,
            buttons: None,
            link_preview: true,
            reply_to: None,
            silent: false,
            background: false,
            clear_draft: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FileSource {
    Path(PathBuf),
    Url(String),
    Bytes {
        name: Option<String>,
        data: Arc<Vec<u8>>,
    },
}

impl FileSource {
    pub fn from_queue_value(value: &str) -> Result<Self, TgError> {
        if Path::new(value).is_file() {
            return Ok(Self::Path(PathBuf::from(value)));
        }
        if value.starts_with("http://") || value.starts_with("https://") {
            return Ok(Self::Url(value.to_string()));
        }
        Err(TgError::Invalid(format!(
            "Failed to convert {value} to media. Not an existing file, an HTTP URL or a valid bot-API-like file ID"
        )))
    }

    fn name(&self) -> String {
        match self {
            Self::Path(path) => path.to_string_lossy().into_owned(),
            Self::Url(url) => url.clone(),
            Self::Bytes { name, .. } => name.clone().unwrap_or_else(|| "unnamed".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileMessage {
    pub file: FileSource,
    pub caption: String,
    pub parse_mode: ParseMode,
    pub buttons: Option<InlineKeyboard>,
    pub reply_to: Option<i32>,
    pub force_document: bool,
    pub silent: bool,
    pub background: bool,
    pub clear_draft: bool,
}

impl FileMessage {
    pub fn new(file: FileSource, caption: impl Into<String>, parse_mode: ParseMode) -> Self {
        Self {
            file,
            caption: caption.into(),
            parse_mode,
            buttons: None,
            reply_to: None,
            force_document: false,
            silent: false,
            background: false,
            clear_draft: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditMessage {
    pub text: Option<String>,
    pub parse_mode: ParseMode,
    pub link_preview: bool,
    pub file: Option<FileSource>,
    pub force_document: bool,
    pub markup: Option<tl::enums::ReplyMarkup>,
}

impl EditMessage {
    pub fn new(text: Option<String>, parse_mode: ParseMode) -> Self {
        Self {
            text,
            parse_mode,
            link_preview: true,
            file: None,
            force_document: false,
            markup: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RichMessage {
    pub markdown: String,
    pub rtl: bool,
    pub noautolink: bool,
    pub buttons: Option<InlineKeyboard>,
    pub reply_to: Option<i32>,
}

struct Inner {
    client: Client,
    handle: SenderPoolHandle,
    session: Arc<FileSession>,
    options: ClientOptions,
    me: OnceCell<UserInfo>,
    tasks: std::sync::Mutex<Vec<JoinHandle<()>>>,
    #[cfg(feature = "offline")]
    outbox: std::sync::Mutex<Option<Vec<(i64, String)>>>,
    updates: std::sync::Mutex<Option<UpdatesStream>>,
}

#[derive(Clone)]
pub struct TelegramClient(Arc<Inner>);

impl TelegramClient {
    pub async fn connect(config: &Config) -> Result<Self, TgError> {
        Self::connect_with(
            &config.tg_session,
            config.api_id,
            config.api_hash.expose(),
            config.bot_token.expose(),
            ClientOptions::default(),
        )
        .await
    }

    pub async fn connect_with(
        session_path: &Path,
        api_id: i32,
        api_hash: &str,
        bot_token: &str,
        options: ClientOptions,
    ) -> Result<Self, TgError> {
        let session = Arc::new(FileSession::open(session_path).map_err(|e| TgError::Session(e.to_string()))?);
        let params = ConnectionParams {
            retry_policy: Box::new(Retry {
                flood_threshold: options.flood_sleep_threshold,
            }),
            ..ConnectionParams::default()
        };
        let SenderPool {
            runner,
            handle,
            updates,
        } = SenderPool::with_configuration(Arc::clone(&session), api_id, params);
        let thin = handle.thin.clone();
        let client = Client::new(handle);
        let runner_task = tokio::spawn(runner.run());

        let this = Self(Arc::new(Inner {
            client,
            handle: thin,
            session,
            options,
            me: OnceCell::new(),
            updates: std::sync::Mutex::new(Some(updates)),
            tasks: std::sync::Mutex::new(vec![runner_task]),
            #[cfg(feature = "offline")]
            outbox: std::sync::Mutex::new(None),
        }));
        if let Err(e) = this.authorize(api_id, api_hash, bot_token).await {
            this.shutdown().await;
            return Err(e);
        }
        this.spawn_flusher();
        Ok(this)
    }

    #[cfg(feature = "offline")]
    pub fn offline(session_path: &Path) -> Result<Self, TgError> {
        let session = Arc::new(FileSession::open(session_path).map_err(|e| TgError::Session(e.to_string()))?);
        let SenderPool { handle, updates, .. } = SenderPool::new(Arc::clone(&session), 0);
        let thin = handle.thin.clone();
        Ok(Self(Arc::new(Inner {
            client: Client::new(handle),
            handle: thin,
            session,
            options: ClientOptions::default(),
            me: OnceCell::new(),
            updates: std::sync::Mutex::new(Some(updates)),
            tasks: std::sync::Mutex::new(Vec::new()),
            outbox: std::sync::Mutex::new(None),
        })))
    }

    /// While on, `send_message` keeps `(chat, text)` here and succeeds. Returns what was kept so far.
    #[cfg(feature = "offline")]
    pub fn keep_sent(&self, on: bool) -> Vec<(i64, String)> {
        let next = on.then(Vec::new);
        let mut outbox = self.0.outbox.lock().expect("outbox");
        std::mem::replace(&mut *outbox, next).unwrap_or_default()
    }

    fn spawn_flusher(&self) {
        let weak = Arc::downgrade(&self.0);
        let every = self.0.options.session_flush_interval;
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let Some(inner) = weak.upgrade() else { break };
                let session = Arc::clone(&inner.session);
                drop(inner);
                match tokio::task::spawn_blocking(move || session.flush()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!("telegram session flush failed: {e}"),
                    Err(e) => tracing::warn!("telegram session flush failed: {e}"),
                }
            }
        });
        if let Ok(mut tasks) = self.0.tasks.lock() {
            tasks.push(task);
        }
    }

    pub async fn shutdown(&self) {
        if let Err(e) = self.0.session.flush() {
            tracing::warn!("telegram session flush failed: {e}");
        }
        self.0.handle.quit();
        let tasks: Vec<JoinHandle<()>> = self
            .0
            .tasks
            .lock()
            .map(|mut t| t.drain(..).collect())
            .unwrap_or_default();
        for task in tasks {
            task.abort();
        }
    }

    async fn authorize(&self, api_id: i32, api_hash: &str, bot_token: &str) -> Result<(), TgError> {
        if self.0.session.has_auth_key() || self.0.session.self_user().is_some() {
            match self.fetch_me().await {
                Ok(me) => {
                    let _ = self.0.me.set(me);
                    return Ok(());
                }
                Err(TgError::Unauthorized) => {}
                Err(e) => return Err(e),
            }
        }
        let request = tl::functions::auth::ImportBotAuthorization {
            flags: 0,
            api_id,
            api_hash: api_hash.to_string(),
            bot_auth_token: bot_token.to_string(),
        };
        let result = match self.invoke(request.clone()).await {
            Err(TgError::Rpc {
                code: 303,
                value: Some(dc),
                ..
            }) => {
                let old = self
                    .0
                    .session
                    .home_dc_id()
                    .map_err(|e| TgError::Session(e.to_string()))?;
                self.0.handle.disconnect_from_dc(old);
                self.0
                    .session
                    .set_home_dc_id(dc as i32)
                    .await
                    .map_err(|e| TgError::Session(e.to_string()))?;
                self.invoke(request).await?
            }
            other => other?,
        };
        let tl::enums::auth::Authorization::Authorization(auth) = result else {
            return Err(TgError::Invalid("bot sign-in returned sign-up required".into()));
        };
        let tl::enums::User::User(user) = &auth.user else {
            return Err(TgError::Invalid("bot sign-in returned an empty user".into()));
        };
        self.cache_users(std::slice::from_ref(&auth.user));
        let _ = self.0.me.set(UserInfo::from_raw(user));
        self.0
            .session
            .save()
            .map_err(|e| TgError::Session(e.to_string()))?;
        tracing::info!("telegram bot session ready (dc {})", self.home_dc());
        Ok(())
    }

    fn home_dc(&self) -> i32 {
        self.0.session.home_dc_id().unwrap_or_default()
    }

    pub async fn invoke<R: RemoteCall>(&self, request: R) -> Result<R::Return, TgError> {
        if self.0.options.without_updates {
            let wrapped = tl::functions::InvokeWithoutUpdates { query: request };
            Ok(self.0.client.invoke(&wrapped).await?)
        } else {
            Ok(self.0.client.invoke(&request).await?)
        }
    }

    async fn fetch_me(&self) -> Result<UserInfo, TgError> {
        let users = self
            .invoke(tl::functions::users::GetUsers {
                id: vec![tl::enums::InputUser::UserSelf],
            })
            .await?;
        self.cache_users(&users);
        match users.first() {
            Some(tl::enums::User::User(user)) => {
                if let Some(hash) = user.access_hash {
                    self.0.session.insert_peer(PeerInfo::User {
                        id: user.id,
                        auth: Some(PeerAuth::from_hash(hash)),
                        bot: Some(user.bot),
                        is_self: Some(true),
                    });
                }
                Ok(UserInfo::from_raw(user))
            }
            _ => Err(TgError::Unauthorized),
        }
    }

    pub async fn get_me(&self) -> Result<UserInfo, TgError> {
        self.0.me.get_or_try_init(|| self.fetch_me()).await.cloned()
    }

    pub fn take_updates(&self) -> Option<UpdatesStream> {
        self.0.updates.lock().ok()?.take()
    }

    pub fn raw(&self) -> &Client {
        &self.0.client
    }

    pub fn session(&self) -> &FileSession {
        &self.0.session
    }

    fn cache_users(&self, users: &[tl::enums::User]) {
        for user in users {
            if let tl::enums::User::User(u) = user
                && !u.min
                && let Some(hash) = u.access_hash
            {
                self.0.session.insert_peer(PeerInfo::User {
                    id: u.id,
                    auth: Some(PeerAuth::from_hash(hash)),
                    bot: Some(u.bot),
                    is_self: Some(u.is_self),
                });
            }
        }
    }

    fn cache_chats(&self, chats: &[tl::enums::Chat]) {
        for chat in chats {
            let info = match chat {
                tl::enums::Chat::Chat(c) => PeerInfo::Chat { id: c.id },
                tl::enums::Chat::Forbidden(c) => PeerInfo::Chat { id: c.id },
                tl::enums::Chat::Channel(c) if !c.min => match c.access_hash {
                    Some(hash) => PeerInfo::Channel {
                        id: c.id,
                        auth: Some(PeerAuth::from_hash(hash)),
                        kind: None,
                    },
                    None => continue,
                },
                tl::enums::Chat::ChannelForbidden(c) => PeerInfo::Channel {
                    id: c.id,
                    auth: Some(PeerAuth::from_hash(c.access_hash)),
                    kind: None,
                },
                _ => continue,
            };
            self.0.session.insert_peer(info);
        }
    }

    fn cache_from_updates(&self, updates: &tl::enums::Updates) {
        match updates {
            tl::enums::Updates::Updates(u) => {
                self.cache_users(&u.users);
                self.cache_chats(&u.chats);
            }
            tl::enums::Updates::Combined(u) => {
                self.cache_users(&u.users);
                self.cache_chats(&u.chats);
            }
            _ => {}
        }
    }

    fn cached_auth(&self, id: Option<PeerId>) -> Option<i64> {
        id.and_then(|id| self.0.session.peer_info(id))
            .and_then(|info| info.auth())
            .map(PeerAuth::hash)
    }

    pub async fn resolve_peer(&self, marked_id: i64) -> Result<tl::enums::InputPeer, TgError> {
        if marked_id >= 0 {
            let user = self.resolve_user(marked_id).await?;
            return Ok(match user {
                tl::enums::InputUser::User(u) => tl::enums::InputPeer::User(tl::types::InputPeerUser {
                    user_id: u.user_id,
                    access_hash: u.access_hash,
                }),
                _ => tl::enums::InputPeer::PeerSelf,
            });
        }
        let id = -marked_id;
        if id > MARKED_CHANNEL_OFFSET {
            let channel_id = id - MARKED_CHANNEL_OFFSET;
            let hash = match self.cached_auth(PeerId::channel(channel_id)) {
                Some(hash) => hash,
                None => self.fetch_channel_hash(channel_id, marked_id).await?,
            };
            return Ok(tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
                channel_id,
                access_hash: hash,
            }));
        }
        Ok(tl::enums::InputPeer::Chat(tl::types::InputPeerChat {
            chat_id: id,
        }))
    }

    async fn fetch_channel_hash(&self, channel_id: i64, marked_id: i64) -> Result<i64, TgError> {
        let result = self
            .invoke(tl::functions::channels::GetChannels {
                id: vec![tl::enums::InputChannel::Channel(tl::types::InputChannel {
                    channel_id,
                    access_hash: 0,
                })],
            })
            .await;
        let chats = match result {
            Ok(chats) => chats.chats(),
            Err(TgError::Rpc { name, .. }) if name == "CHANNEL_INVALID" => {
                return Err(TgError::EntityNotFound(marked_id));
            }
            Err(e) => return Err(e),
        };
        self.cache_chats(&chats);
        match chats.first() {
            Some(tl::enums::Chat::Channel(c)) => Ok(c.access_hash.unwrap_or(0)),
            Some(tl::enums::Chat::ChannelForbidden(c)) => Ok(c.access_hash),
            _ => Err(TgError::EntityNotFound(marked_id)),
        }
    }

    pub async fn resolve_user(&self, user_id: i64) -> Result<tl::enums::InputUser, TgError> {
        if let Some(hash) = self.cached_auth(PeerId::user(user_id)) {
            return Ok(input_user(user_id, hash));
        }
        let users = self
            .invoke(tl::functions::users::GetUsers {
                id: vec![input_user(user_id, 0)],
            })
            .await?;
        self.cache_users(&users);
        match users.first() {
            Some(tl::enums::User::User(u)) => Ok(input_user(u.id, u.access_hash.unwrap_or(0))),
            _ => Err(TgError::EntityNotFound(user_id)),
        }
    }

    pub async fn get_user(&self, user_id: i64) -> Result<UserInfo, TgError> {
        let input = self.resolve_user(user_id).await?;
        let users = self
            .invoke(tl::functions::users::GetUsers { id: vec![input] })
            .await?;
        self.cache_users(&users);
        match users.first() {
            Some(tl::enums::User::User(u)) => Ok(UserInfo::from_raw(u)),
            _ => Err(TgError::EntityNotFound(user_id)),
        }
    }

    async fn resolve_mention(&self, target: &MentionTarget) -> Result<Option<tl::enums::InputUser>, TgError> {
        match target {
            MentionTarget::UserId(id) => match self.resolve_user(*id).await {
                Ok(user) => Ok(Some(user)),
                Err(TgError::EntityNotFound(_)) => Ok(None),
                Err(e) => Err(e),
            },
            MentionTarget::Name(name) => {
                let Some(username) = name.strip_prefix('@') else {
                    return Ok(None);
                };
                let result = self
                    .invoke(tl::functions::contacts::ResolveUsername {
                        username: username.to_string(),
                        referer: None,
                    })
                    .await;
                let tl::enums::contacts::ResolvedPeer::Peer(resolved) = match result {
                    Ok(r) => r,
                    Err(TgError::Rpc { name, .. }) if name == "USERNAME_NOT_OCCUPIED" => {
                        return Ok(None);
                    }
                    Err(e) => return Err(e),
                };
                self.cache_users(&resolved.users);
                self.cache_chats(&resolved.chats);
                let tl::enums::Peer::User(peer) = resolved.peer else {
                    return Ok(None);
                };
                let hash = resolved
                    .users
                    .iter()
                    .find_map(|u| match u {
                        tl::enums::User::User(u) if u.id == peer.user_id => u.access_hash,
                        _ => None,
                    })
                    .unwrap_or(0);
                Ok(Some(input_user(peer.user_id, hash)))
            }
        }
    }

    pub async fn prepare_text(
        &self,
        text: &str,
        mode: ParseMode,
    ) -> Result<(String, Vec<tl::enums::MessageEntity>), TgError> {
        let (text, entities) = format::parse_message_text(mode, text)?;
        let mut out: Vec<Option<tl::enums::MessageEntity>> = Vec::with_capacity(entities.len());
        for entity in &entities {
            out.push(Some(entity.to_tl()?));
        }
        for index in (0..entities.len()).rev() {
            let Entity { offset, length, kind } = &entities[index];
            let target = match kind {
                EntityKind::TextUrl { url } => match format::mention_target(url) {
                    Some(target) => target?,
                    None => continue,
                },
                EntityKind::MentionName { user_id } => MentionTarget::UserId(*user_id),
                _ => continue,
            };
            out[index] = self.resolve_mention(&target).await?.map(|user_id| {
                tl::enums::MessageEntity::InputMessageEntityMentionName(
                    tl::types::InputMessageEntityMentionName {
                        offset: *offset as i32,
                        length: *length as i32,
                        user_id,
                    },
                )
            });
        }
        Ok((text, out.into_iter().flatten().collect()))
    }

    pub async fn send_message(&self, chat: i64, message: &TextMessage) -> Result<Option<i32>, TgError> {
        #[cfg(feature = "offline")]
        if let Some(outbox) = self.0.outbox.lock().expect("outbox").as_mut() {
            outbox.push((chat, message.text.clone()));
            return Ok(Some(1));
        }
        let markup = message.buttons.as_ref().map(InlineKeyboard::to_reply_markup);
        self.send_message_with(chat, message, markup).await
    }

    pub async fn send_message_with(
        &self,
        chat: i64,
        message: &TextMessage,
        markup: Option<tl::enums::ReplyMarkup>,
    ) -> Result<Option<i32>, TgError> {
        self.send_message_with_effect(chat, message, markup, None).await
    }

    pub async fn send_message_with_effect(
        &self,
        chat: i64,
        message: &TextMessage,
        markup: Option<tl::enums::ReplyMarkup>,
        effect: Option<i64>,
    ) -> Result<Option<i32>, TgError> {
        let peer = self.resolve_peer(chat).await?;
        let (text, entities) = self.prepare_text(&message.text, message.parse_mode).await?;
        if text.is_empty() {
            return Err(TgError::Invalid(
                "The message cannot be empty unless a file is provided".into(),
            ));
        }
        let random_id: i64 = rand::random();
        let updates = self
            .invoke(tl::functions::messages::SendMessage {
                no_webpage: !message.link_preview,
                silent: message.silent,
                background: message.background,
                clear_draft: message.clear_draft,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer,
                reply_to: message.reply_to.map(reply_to),
                message: text,
                random_id,
                reply_markup: markup,
                entities: Some(entities),
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect,
                allow_paid_stars: None,
                suggested_post: None,
                rich_message: None,
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(sent_message_id(&updates, random_id))
    }

    pub async fn send_rich(&self, chat: i64, message: &RichMessage) -> Result<Option<i32>, TgError> {
        let peer = self.resolve_peer(chat).await?;
        let random_id = (rand::random::<u64>() >> 1) as i64;
        let updates = self
            .invoke(tl::functions::messages::SendMessage {
                no_webpage: false,
                silent: false,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer,
                reply_to: message.reply_to.map(reply_to),
                message: String::new(),
                random_id,
                reply_markup: message.buttons.as_ref().map(InlineKeyboard::to_reply_markup),
                entities: None,
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
                rich_message: Some(tl::enums::InputRichMessage::Markdown(
                    tl::types::InputRichMessageMarkdown {
                        rtl: message.rtl,
                        noautolink: message.noautolink,
                        markdown: message.markdown.clone(),
                        files: None,
                    },
                )),
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(sent_message_id(&updates, random_id))
    }

    pub async fn send_file(&self, chat: i64, message: &FileMessage) -> Result<Option<i32>, TgError> {
        let markup = message.buttons.as_ref().map(InlineKeyboard::to_reply_markup);
        self.send_file_with(chat, message, markup).await
    }

    pub async fn send_file_with(
        &self,
        chat: i64,
        message: &FileMessage,
        markup: Option<tl::enums::ReplyMarkup>,
    ) -> Result<Option<i32>, TgError> {
        let peer = self.resolve_peer(chat).await?;
        let (caption, entities) = self.prepare_text(&message.caption, message.parse_mode).await?;
        let media = self.file_to_media(&message.file, message.force_document).await?;
        let random_id: i64 = rand::random();
        let updates = self
            .invoke(tl::functions::messages::SendMedia {
                silent: message.silent,
                background: message.background,
                clear_draft: message.clear_draft,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer,
                reply_to: message.reply_to.map(reply_to),
                media,
                message: caption,
                random_id,
                reply_markup: markup,
                entities: Some(entities),
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(sent_message_id(&updates, random_id))
    }

    pub async fn send_media_message(
        &self,
        chat: i64,
        media: tl::enums::InputMedia,
        caption: &str,
        parse_mode: ParseMode,
    ) -> Result<Option<i32>, TgError> {
        let peer = self.resolve_peer(chat).await?;
        let (message, entities) = self.prepare_text(caption, parse_mode).await?;
        let random_id: i64 = rand::random();
        let updates = self
            .invoke(tl::functions::messages::SendMedia {
                silent: false,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer,
                reply_to: None,
                media,
                message,
                random_id,
                reply_markup: None,
                entities: Some(entities),
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(sent_message_id(&updates, random_id))
    }

    pub async fn edit_message(
        &self,
        chat: i64,
        message_id: i32,
        message: &TextMessage,
    ) -> Result<(), TgError> {
        let peer = self.resolve_peer(chat).await?;
        let (text, entities) = self.prepare_text(&message.text, message.parse_mode).await?;
        let updates = self
            .invoke(tl::functions::messages::EditMessage {
                no_webpage: !message.link_preview,
                invert_media: false,
                peer,
                id: message_id,
                message: Some(text),
                media: None,
                reply_markup: message.buttons.as_ref().map(InlineKeyboard::to_reply_markup),
                entities: Some(entities),
                schedule_date: None,
                schedule_repeat_period: None,
                quick_reply_shortcut_id: None,
                rich_message: None,
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(())
    }

    pub async fn delete_messages(&self, chat: i64, ids: &[i32], revoke: bool) -> Result<(), TgError> {
        let peer = self.resolve_peer(chat).await?;
        for chunk in ids.chunks(100) {
            match &peer {
                tl::enums::InputPeer::Channel(c) => {
                    self.invoke(tl::functions::channels::DeleteMessages {
                        channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                            channel_id: c.channel_id,
                            access_hash: c.access_hash,
                        }),
                        id: chunk.to_vec(),
                    })
                    .await?;
                }
                _ => {
                    self.invoke(tl::functions::messages::DeleteMessages {
                        revoke,
                        id: chunk.to_vec(),
                    })
                    .await?;
                }
            }
        }
        Ok(())
    }

    async fn edit_parts(&self, edit: &EditMessage) -> Result<EditParts, TgError> {
        let (text, entities) = match &edit.text {
            Some(text) => {
                let (text, entities) = self.prepare_text(text, edit.parse_mode).await?;
                (Some(text), entities)
            }
            None => (None, Vec::new()),
        };
        let media = match &edit.file {
            Some(file) => Some(self.file_to_media(file, edit.force_document).await?),
            None => None,
        };
        Ok((text, entities, media))
    }

    pub async fn edit_message_with(
        &self,
        chat: i64,
        message_id: i32,
        edit: &EditMessage,
    ) -> Result<(), TgError> {
        let peer = self.resolve_peer(chat).await?;
        let (text, entities, media) = self.edit_parts(edit).await?;
        let updates = self
            .invoke(tl::functions::messages::EditMessage {
                no_webpage: !edit.link_preview,
                invert_media: false,
                peer,
                id: message_id,
                message: text,
                media,
                reply_markup: edit.markup.clone(),
                entities: Some(entities),
                schedule_date: None,
                schedule_repeat_period: None,
                quick_reply_shortcut_id: None,
                rich_message: None,
            })
            .await?;
        self.cache_from_updates(&updates);
        Ok(())
    }

    pub async fn answer_callback_query(
        &self,
        query_id: i64,
        message: Option<&str>,
        alert: bool,
        url: Option<&str>,
        cache_time: i32,
    ) -> Result<bool, TgError> {
        self.invoke(tl::functions::messages::SetBotCallbackAnswer {
            alert,
            query_id,
            message: message.map(str::to_string),
            url: url.map(str::to_string),
            cache_time,
        })
        .await
    }

    pub async fn get_messages(
        &self,
        chat: i64,
        ids: &[i32],
    ) -> Result<Vec<Option<tl::enums::Message>>, TgError> {
        let peer = if chat < -MARKED_CHANNEL_OFFSET {
            Some(self.resolve_peer(chat).await?)
        } else {
            None
        };
        let id: Vec<tl::enums::InputMessage> = ids
            .iter()
            .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
            .collect();
        let result = match &peer {
            Some(tl::enums::InputPeer::Channel(c)) => {
                self.invoke(tl::functions::channels::GetMessages {
                    channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                        channel_id: c.channel_id,
                        access_hash: c.access_hash,
                    }),
                    id,
                })
                .await?
            }
            _ => self.invoke(tl::functions::messages::GetMessages { id }).await?,
        };
        let (messages, users, chats) = match result {
            tl::enums::messages::Messages::Messages(m) => (m.messages, m.users, m.chats),
            tl::enums::messages::Messages::Slice(m) => (m.messages, m.users, m.chats),
            tl::enums::messages::Messages::ChannelMessages(m) => (m.messages, m.users, m.chats),
            tl::enums::messages::Messages::NotModified(_) => (Vec::new(), Vec::new(), Vec::new()),
        };
        self.cache_users(&users);
        self.cache_chats(&chats);
        Ok(ids
            .iter()
            .map(|&wanted| {
                messages
                    .iter()
                    .find(|m| !matches!(m, tl::enums::Message::Empty(_)) && m.id() == wanted)
                    .cloned()
            })
            .collect())
    }

    pub async fn download_media(&self, media: &tl::enums::MessageMedia) -> Result<Vec<u8>, TgError> {
        let media = grammers_client::media::Media::from_raw(media.clone())
            .ok_or_else(|| TgError::Invalid("media not downloadable".into()))?;
        let mut download = self.0.client.iter_download(&media);
        let mut bytes = Vec::new();
        while let Some(chunk) = download.next().await? {
            bytes.extend(chunk);
        }
        Ok(bytes)
    }

    async fn file_to_media(
        &self,
        file: &FileSource,
        force_document: bool,
    ) -> Result<tl::enums::InputMedia, TgError> {
        let name = file.name();
        let is_image = media::is_image(&name);
        let as_image = is_image && !force_document;
        if let FileSource::Url(url) = file {
            return Ok(if as_image {
                tl::enums::InputMedia::PhotoExternal(tl::types::InputMediaPhotoExternal {
                    spoiler: false,
                    url: url.clone(),
                    ttl_seconds: None,
                })
            } else {
                tl::enums::InputMedia::DocumentExternal(tl::types::InputMediaDocumentExternal {
                    spoiler: false,
                    url: url.clone(),
                    ttl_seconds: None,
                    video_cover: None,
                    video_timestamp: None,
                })
            });
        }
        let uploaded = self.upload_file(file).await?;
        if as_image {
            return Ok(tl::enums::InputMedia::UploadedPhoto(
                tl::types::InputMediaUploadedPhoto {
                    spoiler: false,
                    live_photo: false,
                    file: uploaded,
                    stickers: None,
                    ttl_seconds: None,
                    video: None,
                },
            ));
        }
        let (attributes, mime_type) = media::document_attributes(&name, force_document);
        Ok(tl::enums::InputMedia::UploadedDocument(
            tl::types::InputMediaUploadedDocument {
                nosound_video: false,
                force_file: force_document && !is_image,
                spoiler: false,
                file: uploaded,
                thumb: None,
                mime_type,
                attributes,
                stickers: None,
                video_cover: None,
                video_timestamp: None,
                ttl_seconds: None,
            },
        ))
    }

    pub async fn upload_file(&self, file: &FileSource) -> Result<tl::enums::InputFile, TgError> {
        let (data, size, base_name) = match file {
            FileSource::Path(path) => {
                let size = tokio::fs::metadata(path).await?.len();
                let base = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (UploadData::Path(path.clone()), size, base)
            }
            FileSource::Bytes { name, data } => (
                UploadData::Bytes(Arc::clone(data)),
                data.len() as u64,
                name.clone().unwrap_or_default(),
            ),
            FileSource::Url(_) => {
                return Err(TgError::Invalid("cannot upload a URL".into()));
            }
        };
        let part_size = media::part_size(size);
        let part_count = size.div_ceil(part_size as u64) as i32;
        let is_big = size > BIG_FILE_THRESHOLD;
        let file_id: i64 = rand::random();
        let file_name = if base_name.is_empty() {
            file_id.to_string()
        } else {
            base_name
        };

        let data = match (&data, is_big) {
            (UploadData::Path(path), false) => UploadData::Bytes(Arc::new(tokio::fs::read(path).await?)),
            _ => data,
        };
        let md5 = match (&data, is_big) {
            (UploadData::Bytes(bytes), false) => Some(format!("{:x}", md5::compute(bytes.as_slice()))),
            _ => None,
        };

        let workers = self
            .0
            .options
            .upload_workers
            .max(1)
            .min(part_count.max(1) as usize);
        let mut set = JoinSet::new();
        for worker in 0..workers {
            let client = self.clone();
            let data = data.clone();
            set.spawn(async move {
                let mut part = worker as i32;
                while part < part_count {
                    let bytes = data.read_part(part, part_size, size).await?;
                    let ok = if is_big {
                        client
                            .invoke(tl::functions::upload::SaveBigFilePart {
                                file_id,
                                file_part: part,
                                file_total_parts: part_count,
                                bytes,
                            })
                            .await?
                    } else {
                        client
                            .invoke(tl::functions::upload::SaveFilePart {
                                file_id,
                                file_part: part,
                                bytes,
                            })
                            .await?
                    };
                    if !ok {
                        return Err(TgError::Invalid(format!("failed to upload file part {part}")));
                    }
                    part += workers as i32;
                }
                Ok::<(), TgError>(())
            });
        }
        while let Some(result) = set.join_next().await {
            result.map_err(|e| TgError::Invalid(format!("upload worker failed: {e}")))??;
        }

        Ok(if is_big {
            tl::enums::InputFile::Big(tl::types::InputFileBig {
                id: file_id,
                parts: part_count,
                name: file_name,
            })
        } else {
            tl::enums::InputFile::File(tl::types::InputFile {
                id: file_id,
                parts: part_count,
                name: file_name,
                md5_checksum: md5.unwrap_or_default(),
            })
        })
    }
}

#[derive(Clone)]
enum UploadData {
    Path(PathBuf),
    Bytes(Arc<Vec<u8>>),
}

impl UploadData {
    async fn read_part(&self, part: i32, part_size: usize, size: u64) -> Result<Vec<u8>, TgError> {
        let start = part as u64 * part_size as u64;
        let len = (size - start).min(part_size as u64) as usize;
        match self {
            Self::Bytes(bytes) => Ok(bytes[start as usize..start as usize + len].to_vec()),
            Self::Path(path) => {
                let mut file = tokio::fs::File::open(path).await?;
                file.seek(std::io::SeekFrom::Start(start)).await?;
                let mut buffer = vec![0u8; len];
                file.read_exact(&mut buffer).await?;
                Ok(buffer)
            }
        }
    }
}

fn input_user(user_id: i64, access_hash: i64) -> tl::enums::InputUser {
    tl::enums::InputUser::User(tl::types::InputUser { user_id, access_hash })
}

fn reply_to(message_id: i32) -> tl::enums::InputReplyTo {
    tl::enums::InputReplyTo::Message(tl::types::InputReplyToMessage {
        reply_to_msg_id: message_id,
        top_msg_id: None,
        reply_to_peer_id: None,
        quote_text: None,
        quote_entities: None,
        quote_offset: None,
        monoforum_peer_id: None,
        todo_item_id: None,
        poll_option: None,
    })
}

fn sent_message_id(updates: &tl::enums::Updates, random_id: i64) -> Option<i32> {
    let list: &[tl::enums::Update] = match updates {
        tl::enums::Updates::UpdateShortSentMessage(u) => return Some(u.id),
        tl::enums::Updates::UpdateShort(u) => std::slice::from_ref(&u.update),
        tl::enums::Updates::Updates(u) => &u.updates,
        tl::enums::Updates::Combined(u) => &u.updates,
        _ => return None,
    };
    list.iter()
        .find_map(|u| match u {
            tl::enums::Update::MessageId(m) if m.random_id == random_id => Some(m.id),
            _ => None,
        })
        .or_else(|| {
            list.iter().find_map(|u| match u {
                tl::enums::Update::NewMessage(m) => Some(m.message.id()),
                tl::enums::Update::NewChannelMessage(m) => Some(m.message.id()),
                _ => None,
            })
        })
}

mod media {
    use super::tl;

    pub fn is_image(name: &str) -> bool {
        let ext = extension(name).to_ascii_lowercase();
        ext.starts_with(".png") || ext.starts_with(".jpg") || ext.starts_with(".jpeg")
    }

    pub fn extension(name: &str) -> &str {
        let base_start = name.rfind(['/', '\\']).map_or(0, |p| p + 1);
        let base = &name[base_start..];
        let trimmed = base.trim_start_matches('.');
        let lead = base.len() - trimmed.len();
        match trimmed.rfind('.') {
            Some(p) => &base[lead + p..],
            None => "",
        }
    }

    fn basename(name: &str) -> &str {
        name.rfind(['/', '\\']).map_or(name, |p| &name[p + 1..])
    }

    fn guess_mime(name: &str) -> Option<String> {
        let ext = extension(name);
        if ext.is_empty() {
            return None;
        }
        mime_guess::from_ext(&ext[1..])
            .first()
            .map(|m| m.essence_str().to_string())
    }

    pub fn document_attributes(
        name: &str,
        force_document: bool,
    ) -> (Vec<tl::enums::DocumentAttribute>, String) {
        let mime_type = guess_mime(name);
        let mut attributes = vec![tl::enums::DocumentAttribute::Filename(
            tl::types::DocumentAttributeFilename {
                file_name: basename(name).to_string(),
            },
        )];
        let is_video = guess_mime(name).is_some_and(|m| m.starts_with("video/"));
        if !force_document && is_video {
            attributes.push(tl::enums::DocumentAttribute::Video(
                tl::types::DocumentAttributeVideo {
                    round_message: false,
                    supports_streaming: false,
                    nosound: false,
                    duration: 0.0,
                    w: 1,
                    h: 1,
                    preload_prefix_size: None,
                    video_start_ts: None,
                    video_codec: None,
                },
            ));
        }
        (
            attributes,
            mime_type.unwrap_or_else(|| "application/octet-stream".into()),
        )
    }

    pub fn part_size(file_size: u64) -> usize {
        let kb = if file_size <= 104_857_600 {
            128
        } else if file_size <= 786_432_000 {
            256
        } else {
            512
        };
        kb * 1024
    }
}

type EditParts = (
    Option<String>,
    Vec<tl::enums::MessageEntity>,
    Option<tl::enums::InputMedia>,
);
